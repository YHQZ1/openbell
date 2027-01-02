use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use openbell_bots::{ExchangeConfig, Options, Outcome, Plan, Portfolio, Team, load, run, symbol};
use openbell_client::{Connection, Heard, Login, Machines};
use openbell_protocol::door::Reply;
use openbell_protocol::ouch::Outbound;
use openbell_web::portfolio::Account;
use serde_json::{Value, json};
use tempfile::TempDir;
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

use crate::harness::{PATIENCE, Person, World, click};
use crate::real::{build, program};

const WATCHED: [&str; 2] = ["QUILLFOX", "NIMBOWL"];
const CLICK_PRICE: u64 = 460_000;
const BETWEEN_CLICKS: Duration = Duration::from_millis(220);

struct Cluster {
    folder: TempDir,
    ports: u16,
    noon: u32,
    started: Instant,
    processes: [Option<Child>; 3],
    frozen: Option<usize>,
    config: ExchangeConfig,
}

impl Drop for Cluster {
    fn drop(&mut self) {
        for machine in 0..3 {
            self.kill(machine);
        }
    }
}

fn own_ports() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let group = u16::try_from(std::process::id() % 299).unwrap();
    20_000 + group * 40 + NEXT.fetch_add(20, Ordering::SeqCst)
}

impl Cluster {
    fn start(seconds_into_the_day: u32) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let market = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bots/market.json");
        let plan: Plan = load(&market).unwrap();
        let config = ExchangeConfig::for_plan(&plan).unwrap();
        config
            .write_new(&folder.path().join("exchange.json"))
            .unwrap();
        let mut cluster = Self {
            folder,
            ports: own_ports(),
            noon: seconds_into_the_day,
            started: Instant::now(),
            processes: [None, None, None],
            frozen: None,
            config,
        };
        for machine in 0..3 {
            cluster.come_back(machine);
        }
        cluster
    }

    fn address(&self, machine: usize, port: u16) -> SocketAddr {
        let machine = u16::try_from(machine).unwrap();
        SocketAddr::from(([127, 0, 0, 1], self.ports + machine * 4 + port))
    }

    fn addresses(&self, port: u16) -> String {
        let all: Vec<String> = (0..3)
            .map(|machine| self.address(machine, port).to_string())
            .collect();
        all.join(",")
    }

    fn status_port(&self, machine: usize) -> u16 {
        self.ports + 12 + u16::try_from(machine).unwrap()
    }

    fn status_addresses(&self) -> String {
        let all: Vec<String> = (0..3)
            .map(|machine| format!("127.0.0.1:{}", self.status_port(machine)))
            .collect();
        all.join(",")
    }

    fn orders(&self) -> Machines {
        self.addresses(0).parse().unwrap()
    }

    fn time(&self) -> String {
        let passed = u32::try_from(self.started.elapsed().as_secs()).unwrap();
        let seconds = self.noon + passed;
        let (day, seconds) = (4 + seconds / 86_400, seconds % 86_400);
        format!(
            "202701{day:02}T{:02}{:02}{:02}",
            seconds / 3_600,
            seconds / 60 % 60,
            seconds % 60
        )
    }

    fn come_back(&mut self, machine: usize) {
        let name = ["A", "B", "C"][machine];
        let logs = self.folder.path().join(name);
        std::fs::create_dir_all(&logs).unwrap();
        let port = |port| self.address(machine, port).port().to_string();
        let mut process = Command::new(program())
            .arg("--config")
            .arg(self.folder.path().join("exchange.json"))
            .arg("--logs")
            .arg(logs)
            .args(["--now", &self.time()])
            .args(["--port", &port(0)])
            .args(["--feed-port", &port(1)])
            .args(["--door-port", &port(2)])
            .args(["--machine", name, "--machines", &self.addresses(3)])
            .args(["--status-port", &self.status_port(machine).to_string()])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        self.processes[machine] = Some(process);
        let (ready, started) = std::sync::mpsc::channel();
        thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if line.starts_with("session ") {
                    let _gone = ready.send(());
                }
            }
        });
        started.recv_timeout(PATIENCE).expect("the exchange starts");
    }

    fn kill(&mut self, machine: usize) {
        if let Some(mut process) = self.processes[machine].take() {
            process.kill().unwrap();
            process.wait().unwrap();
        }
    }

    fn signal(&self, machine: usize, signal: &str) {
        let process = self.processes[machine].as_ref().expect("a running machine");
        let sent = Command::new("kill")
            .args([signal, &process.id().to_string()])
            .status()
            .unwrap();
        assert!(sent.success());
    }

    fn freeze(&mut self, machine: usize) {
        self.signal(machine, "-STOP");
        self.frozen = Some(machine);
    }

    fn thaw(&mut self) {
        if let Some(machine) = self.frozen.take() {
            self.signal(machine, "-CONT");
        }
    }

    fn leader(&self) -> usize {
        let started = Instant::now();
        loop {
            for machine in 0..3 {
                let login = &self.config.feed;
                if self.processes[machine].is_some()
                    && self.frozen != Some(machine)
                    && Connection::log_in(self.address(machine, 1), login, b"", u64::MAX).is_ok()
                {
                    return machine;
                }
            }
            assert!(started.elapsed() < PATIENCE, "no leader");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn whole_stream(&self, port: u16, login: &Login) -> Vec<Vec<u8>> {
        let address = self.address(self.leader(), port);
        let started = Instant::now();
        let connect = |from| loop {
            match Connection::log_in(address, login, b"", from) {
                Ok(connection) => return connection,
                Err(error) => assert!(started.elapsed() < PATIENCE, "{error}"),
            }
            thread::sleep(Duration::from_millis(20));
        };
        let end = connect(u64::MAX).sequence;
        let mut connection = connect(1);
        let mut messages = Vec::new();
        while (messages.len() as u64) < end - 1 {
            if let Heard::Message(message) = connection.packets.listen().unwrap() {
                messages.push(message);
            }
        }
        messages
    }
}

struct Bots {
    stop: Arc<AtomicBool>,
    running: JoinHandle<Outcome>,
}

impl Bots {
    fn start(cluster: &Cluster) -> Self {
        let market = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bots/market.json");
        let plan: Plan = load(&market).unwrap();
        let team = Team::new(&plan, &cluster.config).unwrap();
        let options = Options {
            orders: cluster.orders(),
            feed: cluster.addresses(1).parse().unwrap(),
            report_every: None,
            run_for: None,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let running =
            thread::spawn(move || run(team, &options, &stopped, &mut Vec::new()).unwrap());
        Self { stop, running }
    }

    fn finish(self) -> Outcome {
        self.stop.store(true, Ordering::SeqCst);
        self.running.join().unwrap()
    }
}

fn bots_agree_with_the_exchange(cluster: &Cluster, outcome: &Outcome) {
    assert!(outcome.health.replies > 500, "{}", outcome.health);
    assert!(outcome.health.logins > 8, "{}", outcome.health);
    for (name, believed) in &outcome.portfolios {
        let account = cluster
            .config
            .accounts
            .iter()
            .find(|account| account.username == *name)
            .unwrap();
        let shares = account
            .shares
            .iter()
            .map(|(stock, &shares)| (symbol(stock).unwrap(), shares))
            .collect();
        let mut told = Portfolio::new(account.dollars * 10_000, shares);
        let login = Login {
            username: account.username.clone(),
            password: account.password.clone(),
        };
        for reply in cluster.whole_stream(0, &login) {
            told.hear(&Outbound::decode(&reply).unwrap()).unwrap();
        }
        assert_eq!(believed, &told, "{name}");
    }
}

type Tape = Vec<(u64, u64, u64, u64)>;

#[derive(Default)]
struct Seen {
    tape: Tape,
    book: Value,
    live: bool,
    lost: Vec<Instant>,
    back: Vec<Instant>,
}

fn trades(message: &Value) -> Tape {
    let field = |trade: &Value, name: &str| trade[name].as_u64().unwrap();
    let mut tape: Tape = message["trades"]
        .as_array()
        .unwrap()
        .iter()
        .map(|trade| {
            (
                field(trade, "id"),
                field(trade, "time"),
                field(trade, "price"),
                field(trade, "shares"),
            )
        })
        .collect();
    tape.reverse();
    tape
}

fn market_data() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| build("openbell-marketdata"))
}

struct Service {
    process: Child,
    address: String,
}

impl Drop for Service {
    fn drop(&mut self) {
        let _gone = self.process.kill();
        let _status = self.process.wait();
    }
}

impl Service {
    fn start(cluster: &Cluster) -> Self {
        let mut process = Command::new(market_data())
            .arg("--live")
            .arg("--config")
            .arg(cluster.folder.path().join("exchange.json"))
            .args(["--feed", &cluster.addresses(1), "--port", "0"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(process.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let address = line
            .trim()
            .strip_prefix("listening on ws://")
            .and_then(|rest| rest.strip_suffix("/ws"))
            .expect("an address")
            .to_owned();
        Self { process, address }
    }

    fn watch(&self, stock: &'static str) -> Viewer {
        let mut request = format!("ws://{}/ws", self.address)
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("origin", "http://localhost:5173".parse().unwrap());
        let stream = TcpStream::connect(&self.address).unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        let (mut socket, _) = tungstenite::client(request, stream).unwrap();
        select(&mut socket, stock);
        let seen: Arc<Mutex<Seen>> = Arc::default();
        let shared = Arc::clone(&seen);
        thread::spawn(move || follow_viewer(socket, stock, &shared));
        Viewer { seen }
    }
}

fn select(socket: &mut WebSocket<TcpStream>, stock: &str) {
    let command = json!({"v": 1, "type": "select", "symbol": stock});
    let _sent = socket.send(Message::text(command.to_string()));
}

fn follow_viewer(mut socket: WebSocket<TcpStream>, stock: &str, seen: &Mutex<Seen>) {
    while let Ok(message) = socket.read() {
        let Message::Text(text) = message else {
            continue;
        };
        let value: Value = serde_json::from_str(&text).unwrap();
        let mut seen = seen.lock().unwrap();
        match value["type"].as_str().unwrap() {
            "instruments" => select(&mut socket, stock),
            "feed" => {
                assert_ne!(value["state"], "broken", "{value}");
                let live = value["state"] == "live";
                if value["state"] == "lost" {
                    seen.lost.push(Instant::now());
                }
                if live && !seen.lost.is_empty() {
                    seen.back.push(Instant::now());
                }
                seen.live = live;
            }
            "stock" => seen.tape = trades(&value),
            "update" => {
                assert_eq!(value["faults"], 0, "{value}");
                let newer = trades(&value);
                seen.tape.extend(newer);
                if value["symbol"] == stock {
                    seen.book = json!([value["bids"], value["asks"], value["last"]]);
                }
            }
            "hello" => {}
            other => assert_eq!(other, "error", "{value}"),
        }
    }
}

struct Viewer {
    seen: Arc<Mutex<Seen>>,
}

impl Viewer {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap()
    }
}

fn viewers_agree_with_the_exchange(
    service: &Service,
    viewers: &[(&'static str, Viewer)],
    same_day_throughout: bool,
) {
    let fresh: Vec<Viewer> = viewers
        .iter()
        .map(|(stock, _)| service.watch(stock))
        .collect();
    let started = Instant::now();
    for ((stock, old), new) in viewers.iter().zip(&fresh) {
        loop {
            let (old, new) = (old.seen(), new.seen());
            let mut whole = old.tape.clone();
            let mut told = new.tape.clone();
            assert!(
                whole.is_sorted_by(|first, second| first.0 < second.0),
                "{stock}: a trade twice or out of order"
            );
            if !same_day_throughout {
                whole.iter_mut().for_each(|trade| trade.0 = 0);
                told.iter_mut().for_each(|trade| trade.0 = 0);
            }
            if new.live && !told.is_empty() && whole.ends_with(&told) && old.book == new.book {
                break;
            }
            assert!(
                started.elapsed() < PATIENCE,
                "{stock}: {} trades and {}, against {} and {}",
                whole.len(),
                old.book,
                told.len(),
                new.book
            );
            drop((old, new));
            thread::sleep(Duration::from_millis(50));
        }
    }
}

#[derive(Default)]
struct Clicked {
    accepted: Vec<(String, String, u64)>,
    cut_off_by_midnight: u64,
    answered_at: Vec<Instant>,
}

async fn click_until(mut asha: Person, stop: Arc<AtomicBool>, done: Arc<Mutex<Clicked>>) -> Person {
    let mut number = 0;
    while !stop.load(Ordering::SeqCst) {
        number += 1;
        let body = asha.limit(number, "QUILLFOX", "buy", 1, CLICK_PRICE);
        let started = Instant::now();
        loop {
            let (status, answer) = asha.order(&body).await;
            if status == 200 {
                assert_eq!(answer["status"], "accepted", "{answer}");
                let filled = answer["order"]["filled"].as_u64().unwrap();
                let mut done = done.lock().unwrap();
                done.accepted
                    .push((asha.day.clone(), click(number), filled));
                done.answered_at.push(Instant::now());
                break;
            }
            if status == 409 && answer["error"] == "old_day" {
                done.lock().unwrap().cut_off_by_midnight += 1;
                asha.ready().await;
                break;
            }
            assert!(
                matches!(status, 202 | 409 | 503),
                "{status} {answer} for {body}"
            );
            assert!(started.elapsed() < PATIENCE, "no answer: {answer}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(BETWEEN_CLICKS).await;
    }
    asha
}

fn longest_wait_after(answers: &[Instant], kill: Instant) -> Duration {
    let first_after = answers
        .iter()
        .find(|&&answer| answer > kill + Duration::from_millis(30))
        .expect("clicks were answered after the kill");
    first_after.duration_since(kill)
}

async fn the_person_agrees_with_the_exchange(
    world: &mut World,
    cluster: &Cluster,
    asha: &mut Person,
    done: &Clicked,
) {
    asha.ready().await;
    let portfolio = asha
        .until_portfolio("nothing on its way", |p| p["exchange"] == "ready")
        .await;
    world.stop_service();
    tokio::time::sleep(Duration::from_millis(200)).await;

    let door = cluster.config.door.clone().unwrap();
    let mut told: BTreeMap<u32, Account> = BTreeMap::new();
    let mut accepted: BTreeMap<String, u64> = BTreeMap::new();
    for message in cluster.whole_stream(2, &door) {
        match Reply::decode(&message).unwrap() {
            Reply::Joined { account, cash } => {
                told.insert(account, Account::new(cash, true));
            }
            Reply::Holds {
                account,
                symbol,
                shares,
            } => told.get_mut(&account).unwrap().hold(symbol, shares),
            Reply::JoinRefused { .. } => {}
            Reply::Order { account, message } => {
                let reply = Outbound::decode(message).unwrap();
                if let Outbound::Accepted { order, .. } = reply {
                    let id = String::from_utf8_lossy(&order.cl_ord_id.0).into_owned();
                    *accepted.entry(id).or_default() += 1;
                }
                told.get_mut(&account).unwrap().hear(&reply).unwrap();
            }
        }
    }
    assert!(accepted.values().all(|&times| times == 1), "{accepted:?}");
    let today = asha.day.clone();
    for (day, id, _) in &done.accepted {
        if *day == today {
            assert_eq!(accepted.get(id), Some(&1), "{id} was confirmed");
        }
    }
    let mine = &told[&asha.account];
    assert_eq!(portfolio["browser"]["cash"], mine.cash(), "cash");
    assert_eq!(
        portfolio["browser"]["cash_set_aside"],
        mine.cash_set_aside()
    );
    assert_eq!(
        portfolio["browser"]["orders"].as_array().unwrap().len(),
        mine.waiting().count()
    );
    assert_eq!(
        portfolio["browser"]["trades"].as_array().unwrap().len(),
        mine.trades().count()
    );

    let held: u64 = mine.holdings().map(|(_, shares)| shares).sum();
    let still_waiting_yesterday = done
        .accepted
        .iter()
        .filter(|(day, _, filled)| *day != today && *filled == 0)
        .count() as u64;
    let confirmed_filled = done
        .accepted
        .iter()
        .filter(|(.., filled)| *filled > 0)
        .count() as u64;
    let sent = done.accepted.len() as u64 + done.cut_off_by_midnight;
    assert!(
        (confirmed_filled..=sent).contains(&held),
        "{held} shares from {sent} clicks, {confirmed_filled} confirmed filled, \
         {still_waiting_yesterday} waiting at midnight"
    );
}

#[derive(Clone, Copy, PartialEq)]
enum Blow {
    Kill,
    Freeze,
}

const MILLIS_IN_A_DAY: u64 = 86_400_000;

type Scene = (
    Cluster,
    World,
    Bots,
    Service,
    Vec<(&'static str, Viewer)>,
    Person,
);

async fn set_up(starting_at: u32) -> Scene {
    market_data();
    program();
    let cluster = Cluster::start(starting_at);
    let world = World::with(|settings| {
        settings["door"] = json!({
            "address": cluster.addresses(2),
            "username": cluster.config.door.as_ref().unwrap().username,
            "password": cluster.config.door.as_ref().unwrap().password,
        });
        settings["feed"] = json!({
            "address": cluster.addresses(1),
            "username": cluster.config.feed.username,
            "password": cluster.config.feed.password,
        });
    })
    .await;
    cluster.leader();
    let bots = Bots::start(&cluster);
    let service = Service::start(&cluster);
    let viewers: Vec<(&'static str, Viewer)> = WATCHED
        .iter()
        .map(|&stock| (stock, service.watch(stock)))
        .collect();
    let asha = world.person(1, "asha").await;
    (cluster, world, bots, service, viewers, asha)
}

async fn trade_through(blow: Blow, starting_at: u32, kills: &[u64], lasting: u64) {
    let within = match blow {
        Blow::Kill => Duration::from_secs(2),
        Blow::Freeze => Duration::from_secs(6),
    };
    let over_midnight = u64::from(starting_at) * 1_000 + lasting > MILLIS_IN_A_DAY;
    let mut earlier = 0;
    let (mut cluster, mut world, bots, service, viewers, asha) = loop {
        let scene = set_up(starting_at - earlier).await;
        let ready_by = Duration::from_millis(kills[0] + u64::from(earlier) * 1_000 - 1_000);
        if !over_midnight || scene.0.started.elapsed() < ready_by {
            break scene;
        }
        scene.2.finish();
        earlier += 10;
    };
    let earlier = Duration::from_secs(earlier.into());
    let first_day = asha.day.clone();

    let began = if over_midnight {
        cluster.started + earlier
    } else {
        Instant::now()
    };
    let stop = Arc::new(AtomicBool::new(false));
    let done: Arc<Mutex<Clicked>> = Arc::default();
    let killing = async {
        let mut killed = Vec::new();
        let mut down = None;
        for &at in kills {
            let at = Duration::from_millis(at);
            tokio::time::sleep(at.saturating_sub(began.elapsed())).await;
            if let Some(machine) = down.take() {
                cluster.come_back(machine);
            }
            let leader = cluster.leader();
            killed.push(Instant::now());
            match blow {
                Blow::Kill => {
                    cluster.kill(leader);
                    down = Some(leader);
                }
                Blow::Freeze => cluster.freeze(leader),
            }
        }
        let until = Duration::from_millis(lasting);
        tokio::time::sleep(until.saturating_sub(began.elapsed())).await;
        match blow {
            Blow::Kill => cluster.come_back(down.unwrap()),
            Blow::Freeze => cluster.thaw(),
        }
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        stop.store(true, Ordering::SeqCst);
        killed
    };
    let clicking = click_until(asha, Arc::clone(&stop), Arc::clone(&done));
    let (mut asha, killed) = tokio::join!(clicking, killing);
    let outcome = bots.finish();

    let done = std::mem::take(&mut *done.lock().unwrap());
    let click_pauses: Vec<Duration> = killed
        .iter()
        .map(|&kill| longest_wait_after(&done.answered_at, kill))
        .collect();
    let viewer_pauses: Vec<Duration> = {
        let seen = viewers[0].1.seen();
        seen.lost
            .iter()
            .zip(&seen.back)
            .map(|(lost, back)| back.duration_since(*lost))
            .collect()
    };
    println!(
        "{} clicks, {} cut off by midnight, kill to next answered click {click_pauses:?}, \
         viewer lost to live {viewer_pauses:?}, {}",
        done.accepted.len(),
        done.cut_off_by_midnight,
        outcome.health.to_string().lines().next().unwrap()
    );
    if over_midnight {
        assert!(
            done.accepted.iter().any(|(day, ..)| *day != first_day),
            "no click was answered in the new day"
        );
    } else {
        assert!(done.accepted.len() > 10);
    }
    if blow == Blow::Kill {
        assert!(!viewer_pauses.is_empty(), "the viewer never noticed");
    } else {
        assert!(
            outcome.health.resent > 0,
            "no order was waiting on the old leader"
        );
    }
    assert!(
        click_pauses.iter().all(|&pause| pause < within),
        "{click_pauses:?}"
    );

    bots_agree_with_the_exchange(&cluster, &outcome);
    viewers_agree_with_the_exchange(&service, &viewers, asha.day == first_day);
    the_person_agrees_with_the_exchange(&mut world, &cluster, &mut asha, &done).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_lost_or_done_twice_while_leaders_are_killed() {
    trade_through(Blow::Kill, 43_200, &[2_000, 6_000], 9_000).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_leader_killed_at_midnight_leaves_every_client_in_the_new_day() {
    trade_through(Blow::Kill, 86_391, &[8_800], 14_000).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_frozen_leader_is_left_after_a_few_seconds_of_silence() {
    trade_through(Blow::Freeze, 43_200, &[2_000], 10_000).await;
}

async fn watched_until(world: &World, what: &str, done: impl Fn(&Value) -> bool) -> Value {
    let started = Instant::now();
    loop {
        let (status, seen) = Person::new(&world.url, &world.origin())
            .get("/api/machines")
            .await;
        assert_eq!(status, 200, "{seen}");
        let leaders = states(&seen).filter(|state| *state == "leader").count();
        assert!(leaders <= 1, "two leaders shown: {seen}");
        if done(&seen) {
            return seen;
        }
        assert!(started.elapsed() < PATIENCE, "never {what}: {seen}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn states(seen: &Value) -> impl Iterator<Item = &str> {
    seen["machines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|machine| machine["state"].as_str())
}

fn shown_leading(seen: &Value) -> Option<usize> {
    (seen["trading"] == true)
        .then(|| states(seen).position(|state| state == "leader"))
        .flatten()
}

fn all_level(seen: &Value) -> bool {
    shown_leading(seen).is_some()
        && seen["machines"]
            .as_array()
            .unwrap()
            .iter()
            .all(|machine| machine["behind"] == 0)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_and_then_a_frozen_leader_are_seen_to_be_taken_over_from() {
    program();
    let mut cluster = Cluster::start(43_200);
    let world = World::with(|settings| {
        settings["status"] = json!(cluster.status_addresses());
    })
    .await;
    let names = ["A", "B", "C"];

    let before = watched_until(&world, "all level", all_level).await;
    let first = shown_leading(&before).unwrap();

    cluster.kill(first);
    let after = watched_until(&world, "a takeover from the killed leader", |seen| {
        shown_leading(seen).is_some_and(|leader| leader != first)
            && states(seen).nth(first) == Some("silent")
    })
    .await;
    let second = shown_leading(&after).unwrap();
    assert_eq!(after["takeover"]["from"], names[first]);
    assert_eq!(after["takeover"]["to"], names[second]);
    assert!(after["takeover"]["took_ms"].as_u64().unwrap() > 0);

    cluster.come_back(first);
    watched_until(&world, "the killed machine is level again", all_level).await;
    cluster.freeze(second);
    let frozen = watched_until(&world, "a takeover from the frozen leader", |seen| {
        shown_leading(seen).is_some_and(|leader| leader != second)
            && states(seen).nth(second) == Some("silent")
    })
    .await;
    let third = shown_leading(&frozen).unwrap();
    assert_eq!(frozen["takeover"]["from"], names[second]);

    cluster.thaw();
    let thawed = watched_until(&world, "the thawed machine follows", |seen| {
        states(seen).nth(second) == Some("follower") && all_level(seen)
    })
    .await;
    assert_eq!(shown_leading(&thawed), Some(third));
    assert_eq!(thawed["takeover"], frozen["takeover"]);
}
