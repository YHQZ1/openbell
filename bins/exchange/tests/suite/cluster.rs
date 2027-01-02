use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::process::{Command as Process, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use openbell_engine::{Account, Command, RULES_VERSION};
use openbell_exchange::{Cluster, Config, Error, Options, Server, clock_from};
use openbell_protocol::itch::Side;
use openbell_protocol::ouch::{Inbound, Outbound, TimeInForce};
use openbell_protocol::soup::{ClientPacket, ServerPacket};
use openbell_raft::Id;
use openbell_sequencer::{Entry, Header, Log};

use crate::common::{
    BINARY, Client, DOLLARS, Exchange, FEED, Home, PATIENCE, SHARES, USERS, config_text, connect,
    decode_replies, encode, enter, is_closed, read_packet, symbol,
};

use crate::crash::{Random, setting};
use crate::failures::Switch;

const NOON: &str = "20270104T120000";
const NAMES: [&str; 3] = ["a", "b", "c"];
pub(crate) const A_WHILE: Duration = Duration::from_millis(20);

pub(crate) struct Machines {
    pub(crate) running: [Option<Exchange>; 3],
    pub(crate) homes: [Home; 3],
    addresses: String,
    pub(crate) now: String,
}

fn own_addresses() -> String {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let first = 20_000 + (std::process::id() % 280) as u16 * 100;
    let port = first + NEXT.fetch_add(3, Ordering::SeqCst);
    format!(
        "127.0.0.1:{port},127.0.0.1:{},127.0.0.1:{}",
        port + 1,
        port + 2
    )
}

impl Machines {
    pub(crate) fn new() -> Self {
        Self {
            running: [None, None, None],
            homes: [Home::new(), Home::new(), Home::new()],
            addresses: own_addresses(),
            now: NOON.to_owned(),
        }
    }

    pub(crate) fn started() -> Self {
        let mut machines = Self::new();
        for index in 0..3 {
            machines.start(index);
        }
        machines
    }

    pub(crate) fn process(&self, index: usize) -> Process {
        let mut arguments = self.homes[index].arguments();
        let now = arguments.iter().position(|word| word == "--now").unwrap();
        arguments[now + 1].clone_from(&self.now);
        let mut process = Process::new(BINARY);
        process
            .args(arguments)
            .args(["--machine", NAMES[index], "--machines", &self.addresses])
            .arg("--fingerprints");
        process
    }

    pub(crate) fn start(&mut self, index: usize) {
        self.running[index] = Some(Exchange::spawn(self.process(index)).ready());
    }

    pub(crate) fn kill(&mut self, index: usize) {
        self.running[index] = None;
    }

    pub(crate) fn machine(&self, index: usize) -> &Exchange {
        self.running[index].as_ref().expect("a running machine")
    }

    pub(crate) fn leader_among(&self, among: &[usize]) -> (usize, Client) {
        let started = Instant::now();
        while started.elapsed() < PATIENCE {
            for &index in among {
                let Some(machine) = &self.running[index] else {
                    continue;
                };
                if let Some(client) = try_login(machine.orders, USERS[0], 1) {
                    return (index, client);
                }
            }
            thread::sleep(A_WHILE);
        }
        panic!("no machine of {among:?} took a client");
    }

    pub(crate) fn leader(&self) -> (usize, Client) {
        self.leader_among(&[0, 1, 2])
    }

    pub(crate) fn followers(&self, leader: usize) -> [usize; 2] {
        match leader {
            0 => [1, 2],
            1 => [0, 2],
            _ => [0, 1],
        }
    }

    pub(crate) fn refuses_clients(&self, index: usize) -> bool {
        try_login(self.machine(index).orders, USERS[0], 1).is_none()
    }

    pub(crate) fn agree(&self, among: &[usize]) {
        let started = Instant::now();
        loop {
            let states: Vec<_> = among
                .iter()
                .map(|&index| self.machine(index).states())
                .collect();
            for other in &states[1..] {
                for (key, state) in other {
                    if let Some(first) = states[0].get(key) {
                        assert_eq!(first, state, "the copies differ at {key:?}");
                    }
                }
            }
            let last = states
                .iter()
                .filter_map(|states| states.keys().last())
                .max();
            if states.iter().all(|states| states.keys().last() == last) {
                return;
            }
            assert!(
                started.elapsed() < PATIENCE,
                "a machine did not catch up: {:?}",
                states
                    .iter()
                    .map(|states| states.keys().last())
                    .collect::<Vec<_>>()
            );
            thread::sleep(A_WHILE);
        }
    }
}

pub(crate) fn try_login(address: SocketAddr, who: (&str, &str), from: u64) -> Option<Client> {
    let mut socket = connect(address);
    let request = ClientPacket::LoginRequest {
        username: who.0.as_bytes(),
        password: who.1.as_bytes(),
        session: b"",
        sequence: from,
    };
    socket.write_all(&encode(&request)).ok()?;
    let packet = read_packet(&socket).ok()?;
    match ServerPacket::decode(&packet).unwrap() {
        ServerPacket::LoginAccepted { session, sequence } => Some(Client {
            session: session.to_vec(),
            sequence,
            socket,
        }),
        other => panic!("{other:?} in answer to a login"),
    }
}

pub(crate) fn order(request: u32) -> Inbound {
    let side = if request % 2 == 0 {
        Side::Buy
    } else {
        Side::Sell
    };
    let price = 2_000_000 + u64::from(request % 7) * 100;
    enter(request, side, 10, "AAPL", price, TimeInForce::Day)
}

#[derive(Default)]
pub(crate) struct Orders {
    pub(crate) asked: u32,
    pub(crate) heard: Vec<Vec<u8>>,
}

impl Orders {
    pub(crate) fn accepted(&self) -> Vec<u32> {
        decode_replies(&self.heard)
            .iter()
            .filter_map(|reply| match reply {
                Outbound::Accepted { order, .. } => Some(order.user_ref),
                _ => None,
            })
            .collect()
    }

    fn take(client: &Client) -> io::Result<Option<Vec<u8>>> {
        let packet = read_packet(&client.socket)?;
        match ServerPacket::decode(&packet).unwrap() {
            ServerPacket::SequencedData(message) => Ok(Some(message.to_vec())),
            ServerPacket::Heartbeat => Ok(None),
            other => panic!("unexpected {other:?}"),
        }
    }

    pub(crate) fn hear_until(&mut self, client: &Client, request: u32) -> bool {
        let started = Instant::now();
        while !self.accepted().contains(&request) {
            match Self::take(client) {
                Ok(message) => self.heard.extend(message),
                Err(_) => return false,
            }
            assert!(started.elapsed() < PATIENCE, "no reply to order {request}");
        }
        true
    }

    pub(crate) fn trade(&mut self, client: &Client, count: u32) {
        for _ in 0..count {
            self.asked += 1;
            client.send(&order(self.asked));
        }
        assert!(self.hear_until(client, self.asked), "the leader left");
    }

    pub(crate) fn send_without_waiting(&mut self, client: &Client, count: u32) {
        for _ in 0..count {
            self.asked += 1;
            let mut message = Vec::new();
            order(self.asked).encode(&mut message);
            let packet = encode(&ClientPacket::UnsequencedData(&message));
            let _lost_with_the_leader = (&client.socket).write_all(&packet);
        }
    }

    pub(crate) fn move_to(&mut self, machines: &Machines, among: &[usize]) -> (usize, Client) {
        loop {
            let (leader, _) = machines.leader_among(among);
            let from = self.heard.len() as u64 + 1;
            let Some(client) = try_login(machines.machine(leader).orders, USERS[0], from) else {
                continue;
            };
            assert_eq!(client.sequence, from, "the new leader has fewer messages");
            return (leader, client);
        }
    }

    pub(crate) fn finish(&mut self, machines: &Machines, among: &[usize]) {
        let (leader, client) = self.move_to(machines, among);
        let confirmed = self.accepted().into_iter().max().unwrap_or(0);
        for request in confirmed + 1..=self.asked {
            client.send(&order(request));
        }
        assert!(self.hear_until(&client, self.asked), "the leader left");
        let again = try_login(machines.machine(leader).orders, USERS[0], 1).unwrap();
        let whole = Self::everything(&again);
        assert_eq!(
            whole[..self.heard.len()],
            self.heard,
            "the leader's stream differs from what was heard"
        );
        self.heard = whole;
        let accepted = self.accepted();
        let once: BTreeSet<u32> = accepted.iter().copied().collect();
        assert_eq!(once.len(), accepted.len(), "an order happened twice");
        assert_eq!(
            once,
            (1..=self.asked).collect(),
            "a confirmed order was lost"
        );
    }

    pub(crate) fn everything(client: &Client) -> Vec<Vec<u8>> {
        let mut all = Vec::new();
        while let Some(message) = Self::take(client).unwrap() {
            all.push(message);
        }
        all
    }
}

#[test]
fn three_machines_are_one_exchange_and_only_the_leader_takes_clients() {
    let machines = Machines::started();
    let (leader, client) = machines.leader();
    for follower in machines.followers(leader) {
        assert!(machines.refuses_clients(follower));
    }
    let mut orders = Orders::default();

    orders.trade(&client, 50);
    orders.finish(&machines, &[leader]);

    machines.agree(&[0, 1, 2]);
    assert_eq!(client.session, b"OB20270104");
}

#[test]
fn killing_the_leader_loses_and_repeats_nothing_and_it_comes_back_as_a_follower() {
    let mut machines = Machines::started();
    let (first, client) = machines.leader();
    let mut orders = Orders::default();
    let feed = try_login(machines.machine(first).feed, FEED, 1).unwrap();
    orders.trade(&client, 30);
    let heard_from_the_feed = feed.messages(30);
    orders.send_without_waiting(&client, 30);

    machines.kill(first);
    let others = machines.followers(first);
    orders.finish(&machines, &others);
    let (next, _) = machines.leader_among(&others);
    let feed = try_login(machines.machine(next).feed, FEED, 1).unwrap();
    assert_eq!(feed.messages(30), heard_from_the_feed);
    machines.start(first);

    machines.agree(&[0, 1, 2]);
    assert!(machines.refuses_clients(first));
}

#[test]
fn trading_goes_on_without_one_follower_which_catches_up_when_it_returns() {
    let mut machines = Machines::started();
    let (leader, client) = machines.leader();
    let [gone, _] = machines.followers(leader);
    let mut orders = Orders::default();
    orders.trade(&client, 10);

    machines.kill(gone);
    orders.trade(&client, 200);
    machines.start(gone);
    orders.trade(&client, 10);

    machines.agree(&[0, 1, 2]);
}

#[test]
fn with_two_machines_dead_trading_stops_until_one_is_back() {
    let mut machines = Machines::started();
    let (leader, client) = machines.leader();
    let [first, second] = machines.followers(leader);
    let mut orders = Orders::default();
    orders.trade(&client, 10);

    machines.kill(first);
    machines.kill(second);
    orders.send_without_waiting(&client, 5);
    assert!(
        is_closed(&client.socket),
        "a leader on its own kept its client"
    );
    assert!(machines.refuses_clients(leader));
    machines.start(first);

    orders.finish(&machines, &[leader, first]);
    machines.agree(&[leader, first]);
}

fn signal(machine: &Exchange, signal: &str) {
    let sent = Process::new("kill")
        .args([signal, &machine.process.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
}

#[test]
fn a_frozen_leader_confirms_nothing_when_it_wakes_and_gives_up_the_lead() {
    let machines = Machines::started();
    let (old, client) = machines.leader();
    let others = machines.followers(old);
    let mut orders = Orders::default();
    orders.trade(&client, 10);

    signal(machines.machine(old), "-STOP");
    orders.send_without_waiting(&client, 5);
    let (new, _) = machines.leader_among(&others);
    signal(machines.machine(old), "-CONT");

    let woke = Instant::now();
    let mut heard_from_the_old = Orders::default();
    while let Ok(packet) = read_packet(&client.socket) {
        if let ServerPacket::SequencedData(message) = ServerPacket::decode(&packet).unwrap() {
            heard_from_the_old.heard.push(message.to_vec());
        }
    }
    assert!(
        woke.elapsed() < Duration::from_secs(5),
        "the old leader kept its client"
    );
    let confirmed_since = heard_from_the_old
        .accepted()
        .into_iter()
        .filter(|&request| request > 10)
        .count();
    assert_eq!(confirmed_since, 0);
    assert_ne!(new, old);
    orders.finish(&machines, &others);
    machines.agree(&[0, 1, 2]);
}

fn trade_without(machines: &mut Machines, harmed: usize, harm: impl FnOnce(&Machines)) {
    let (leader, client) = machines.leader();
    let mut orders = Orders::default();
    orders.trade(&client, 20);
    machines.agree(&[0, 1, 2]);
    wait_for_file(&machines.homes[harmed].log());
    assert_ne!(leader, harmed);
    machines.kill(harmed);
    harm(machines);
    orders.trade(&client, 20);
    machines.start(harmed);
    orders.trade(&client, 20);
    machines.agree(&[0, 1, 2]);
    became_sure(machines, harmed);
    machines.kill(leader);
    let others = machines.followers(leader);
    orders.finish(machines, &others);
}

fn wait_for_file(path: &Path) {
    let started = Instant::now();
    while !path.exists() {
        assert!(
            started.elapsed() < PATIENCE,
            "{} was not made",
            path.display()
        );
        thread::sleep(A_WHILE);
    }
}

fn a_follower(machines: &Machines) -> usize {
    let (leader, _) = machines.leader();
    machines.followers(leader)[0]
}

fn became_sure(machines: &Machines, index: usize) {
    let path = machines.homes[index].logs().join("ballot");
    let started = Instant::now();
    while fs::read(&path)
        .ok()
        .and_then(|ballot| ballot.get(19).copied())
        != Some(0)
    {
        assert!(started.elapsed() < PATIENCE, "it stayed unsure");
        thread::sleep(A_WHILE);
    }
}

#[test]
fn a_follower_whose_folder_is_lost_is_filled_again_and_counts_again() {
    let mut machines = Machines::started();
    let harmed = a_follower(&machines);
    trade_without(&mut machines, harmed, |machines| {
        let logs = machines.homes[harmed].logs();
        fs::remove_dir_all(&logs).unwrap();
        fs::create_dir(&logs).unwrap();
    });
}

#[test]
fn a_follower_whose_log_lost_its_end_counts_again_once_caught_up() {
    let mut machines = Machines::started();
    let harmed = a_follower(&machines);
    trade_without(&mut machines, harmed, |machines| {
        let path = machines.homes[harmed].log();
        let length = fs::metadata(&path).unwrap().len();
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_len(length - 3).unwrap();
    });
}

#[test]
fn a_follower_that_lost_its_ballot_counts_again() {
    let mut machines = Machines::started();
    let harmed = a_follower(&machines);
    trade_without(&mut machines, harmed, |machines| {
        fs::remove_file(machines.homes[harmed].logs().join("ballot")).unwrap();
    });
}

fn newest_day(machines: &Machines, index: usize) -> u32 {
    machines
        .machine(index)
        .states()
        .keys()
        .last()
        .map_or(0, |&(day, _)| day)
}

fn trade_into_the_new_day(machines: &Machines) -> Orders {
    let started = Instant::now();
    loop {
        let (_, client) = machines.leader();
        if client.session == b"OB20270105" {
            let mut orders = Orders::default();
            orders.trade(&client, 20);
            return orders;
        }
        assert!(started.elapsed() < PATIENCE, "midnight did not come");
        thread::sleep(A_WHILE);
    }
}

#[test]
fn at_midnight_all_three_start_the_new_day_with_the_same_books() {
    let mut machines = Machines::new();
    machines.now = "20270104T235958".to_owned();
    for index in 0..3 {
        machines.start(index);
    }
    let (leader, client) = machines.leader();
    assert_eq!(client.session, b"OB20270104");
    let mut before = Orders::default();
    before.trade(&client, 20);

    let mut orders = trade_into_the_new_day(&machines);

    orders.finish(&machines, &[0, 1, 2]);
    machines.agree(&[0, 1, 2]);
    for index in 0..3 {
        assert_eq!(newest_day(&machines, index), 20_270_105, "{index}");
    }
    machines.kill(leader);
    machines.now = "20270105T000100".to_owned();
    machines.start(leader);
    machines.agree(&[0, 1, 2]);
}

#[test]
fn a_leader_that_dies_around_midnight_leaves_one_new_day() {
    for delay in [1_200, 1_900, 2_000, 2_010, 2_030, 2_100] {
        let mut machines = Machines::new();
        machines.now = "20270104T235958".to_owned();
        let began = Instant::now();
        for index in 0..3 {
            machines.start(index);
        }
        let (leader, client) = machines.leader();
        let mut before = Orders::default();
        before.trade(&client, 5);
        thread::sleep(Duration::from_millis(delay).saturating_sub(began.elapsed()));

        machines.kill(leader);
        let others = machines.followers(leader);
        let started = Instant::now();
        let (_, client) = loop {
            let (next, client) = machines.leader_among(&others);
            if client.session == b"OB20270105" {
                break (next, client);
            }
            assert!(started.elapsed() < PATIENCE, "midnight did not come");
            thread::sleep(A_WHILE);
        };
        let mut orders = Orders::default();
        orders.trade(&client, 10);
        orders.finish(&machines, &others);
        machines.now = "20270105T000100".to_owned();
        machines.start(leader);

        orders.trade(&machines.leader().1, 0);
        machines.agree(&[0, 1, 2]);
    }
}

#[test]
fn a_follower_days_behind_catches_up_from_the_older_files() {
    let mut machines = Machines::started();
    let (leader, client) = machines.leader();
    let [behind, other] = machines.followers(leader);
    let mut orders = Orders::default();
    orders.trade(&client, 20);
    machines.agree(&[0, 1, 2]);
    machines.kill(behind);

    for day in ["20270105T120000", "20270106T120000"] {
        machines.kill(leader);
        machines.kill(other);
        machines.now = day.to_owned();
        machines.start(leader);
        machines.start(other);
        let (_, client) = machines.leader_among(&[leader, other]);
        let mut orders = Orders::default();
        let session = format!("OB{}", &day[..8]);
        let started = Instant::now();
        let client = if client.session == session.as_bytes() {
            client
        } else {
            drop(client);
            loop {
                assert!(started.elapsed() < PATIENCE, "the day did not change");
                let (_, client) = machines.leader_among(&[leader, other]);
                if client.session == session.as_bytes() {
                    break client;
                }
                thread::sleep(A_WHILE);
            }
        };
        orders.trade(&client, 20);
    }
    machines.start(behind);

    machines.agree(&[0, 1, 2]);
    assert_eq!(newest_day(&machines, behind), 20_270_106);
    for day in ["19700101", "20270104", "20270105", "20270106"] {
        wait_for_file(&machines.homes[behind].logs().join(format!("{day}.log")));
    }
}

#[test]
fn a_machine_with_another_setup_is_refused_and_says_why() {
    let mut machines = Machines::started();
    let (_, client) = machines.leader();
    let mut orders = Orders::default();
    orders.trade(&client, 10);
    machines.agree(&[0, 1, 2]);
    machines.kill(2);
    let config = config_text("").replace("\"dollars\":1000000", "\"dollars\":7");
    fs::write(machines.homes[2].config(), config).unwrap();
    fs::remove_dir_all(machines.homes[2].logs()).unwrap();
    fs::create_dir(machines.homes[2].logs()).unwrap();

    machines.start(2);

    machines.machine(2).says("refusing");
    let (_, client) = machines.leader_among(&[0, 1]);
    let mut orders = Orders {
        asked: 10,
        ..Orders::default()
    };
    orders.trade(&client, 10);
    assert!(machines.refuses_clients(2));
    assert!(machines.machine(2).states().is_empty());
}

fn refused(process: &mut Process) -> String {
    let mut process = process
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let started = Instant::now();
    while process.try_wait().unwrap().is_none() && started.elapsed() < PATIENCE {
        thread::sleep(A_WHILE);
    }
    let _already_gone = process.kill();
    let output = process.wait_with_output().unwrap();
    assert!(!output.status.success());
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_folder_of_one_machine_of_three_is_not_run_alone() {
    let mut machines = Machines::started();
    machines.leader();
    machines.kill(0);

    let said = refused(Process::new(BINARY).args(machines.homes[0].arguments()));

    assert!(said.contains("one of three machines"), "{said}");
}

#[test]
fn a_folder_from_one_machine_copied_to_three_carries_on() {
    let mut machines = Machines::new();
    let alone = machines.homes[0].start();
    let client = Client::join(alone.orders, USERS[0], 1);
    let mut orders = Orders::default();
    orders.trade(&client, 30);
    drop(client);
    drop(alone);
    for index in 1..3 {
        fs::copy(machines.homes[0].log(), machines.homes[index].log()).unwrap();
    }

    for index in 0..3 {
        machines.start(index);
    }

    orders.finish(&machines, &[0, 1, 2]);
    let (_, client) = machines.leader();
    orders.trade(&client, 10);
    machines.agree(&[0, 1, 2]);
}

const KILLS: u64 = 4;
const KILLS_PER_CLUSTER: u64 = 20;
const SLOWEST_ALLOWED: Duration = Duration::from_secs(2);

fn resume(machines: &Machines, among: &[usize], orders: &mut Orders) -> Client {
    let started = Instant::now();
    orders.asked += 1;
    while started.elapsed() < PATIENCE {
        for &index in among {
            let from = orders.heard.len() as u64 + 1;
            let Some(client) = try_login(machines.machine(index).orders, USERS[0], from) else {
                continue;
            };
            let missing = orders.accepted().into_iter().max().unwrap_or(0) + 1;
            for request in missing..=orders.asked {
                client.send(&order(request));
            }
            if orders.hear_until(&client, orders.asked) {
                return client;
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
    panic!("trading did not resume");
}

#[test]
fn leaders_killed_again_and_again_lose_nothing_and_are_replaced_quickly() {
    let kills = setting("OPENBELL_CLUSTER_KILLS").unwrap_or(KILLS);
    let seed = setting("OPENBELL_CRASH_SEED").unwrap_or_else(|| {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        since.as_nanos() as u64 | 1
    });
    println!("OPENBELL_CRASH_SEED={seed}");
    let mut random = Random(seed);
    let mut takeovers = Vec::new();

    while (takeovers.len() as u64) < kills {
        let mut machines = Machines::started();
        let mut orders = Orders::default();
        orders.trade(&machines.leader().1, 1);
        for _ in 0..KILLS_PER_CLUSTER.min(kills - takeovers.len() as u64) {
            let (leader, client) = orders.move_to(&machines, &[0, 1, 2]);
            let missing = orders.accepted().into_iter().max().unwrap_or(0) + 1;
            for request in missing..=orders.asked {
                client.send(&order(request));
            }
            assert!(orders.hear_until(&client, orders.asked));
            for _ in 0..random.below(20) {
                let batch = 1 + random.below(8) as u32;
                orders.send_without_waiting(&client, batch);
                thread::sleep(Duration::from_micros(random.below(3_000)));
            }

            machines.kill(leader);
            let killed = Instant::now();
            while let Ok(message) = Orders::take(&client) {
                orders.heard.extend(message);
            }
            let others = machines.followers(leader);
            let connected = resume(&machines, &others, &mut orders);
            takeovers.push(killed.elapsed());
            drop(connected);

            orders.finish(&machines, &others);
            machines.start(leader);
            machines.agree(&[0, 1, 2]);
        }
    }

    takeovers.sort_unstable();
    let at = |hundredths: usize| takeovers[(takeovers.len() * hundredths).div_ceil(100) - 1];
    println!(
        "{} takeovers: fastest {:?}, median {:?}, 99 in 100 under {:?}, slowest {:?}",
        takeovers.len(),
        takeovers[0],
        at(50),
        at(99),
        takeovers[takeovers.len() - 1],
    );
    assert!(at(99) < SLOWEST_ALLOWED, "{:?}", at(99));
}

#[test]
fn three_machines_in_one_process_and_a_failing_disk_stops_only_its_own() {
    let homes = [Home::new(), Home::new(), Home::new()];
    let listeners: Vec<TcpListener> = (0..3)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let addresses: Vec<SocketAddr> = listeners
        .iter()
        .map(|listener| listener.local_addr().unwrap())
        .collect();
    let addresses: [SocketAddr; 3] = addresses.try_into().unwrap();
    let disks = [Switch::default(), Switch::default(), Switch::default()];
    let servers: Vec<Server> = listeners
        .into_iter()
        .zip(Id::ALL)
        .zip(homes.iter().zip(&disks))
        .map(|((listener, machine), (home, disk))| {
            let port = || TcpListener::bind("127.0.0.1:0").unwrap();
            let options = Options {
                logs: home.logs(),
                orders: port(),
                feed: port(),
                door: None,
                clock: Box::new(clock_from(home.at("120000"))),
                trace: None,
                cluster: Some(Cluster {
                    machine,
                    listener,
                    addresses,
                    notices: Arc::new(|_: &str| {}),
                }),
            };
            let config = Config::load(&home.config()).unwrap();
            Server::start(disk.clone(), config, options).unwrap()
        })
        .collect();
    let leader = || {
        let started = Instant::now();
        loop {
            for (index, server) in servers.iter().enumerate() {
                if let Some(client) = try_login(server.orders, USERS[0], 1) {
                    return (index, client);
                }
            }
            assert!(started.elapsed() < PATIENCE, "no leader");
            thread::sleep(A_WHILE);
        }
    };
    let (first, client) = leader();
    let mut orders = Orders::default();
    orders.trade(&client, 10);

    disks[first].break_after(Some(0));
    orders.send_without_waiting(&client, 1);

    assert!(is_closed(&client.socket));
    let (next, client) = leader();
    assert_ne!(next, first);
    let mut orders = Orders {
        asked: 11,
        ..Orders::default()
    };
    orders.trade(&client, 10);
    let mut servers = servers;
    let stopped = servers.swap_remove(first).wait();
    assert!(matches!(stopped, Error::Log(_)), "{stopped}");
}

fn yesterday_with_its_new_day_saved(home: &Home) {
    let mut setup = vec![
        Command::AddStock {
            symbol: symbol("AAPL"),
        },
        Command::AddStock {
            symbol: symbol("MSFT"),
        },
    ];
    for account in (1..=3).map(Account) {
        setup.push(Command::OpenAccount { account });
        setup.push(Command::DepositCash {
            account,
            amount: DOLLARS * 10_000,
        });
        for name in ["AAPL", "MSFT"] {
            setup.push(Command::DepositShares {
                account,
                symbol: symbol(name),
                shares: SHARES,
            });
        }
    }
    setup.push(Command::OpenMarket);
    let encoded = |command: &Command| {
        let mut bytes = Vec::new();
        command.encode(&mut bytes);
        bytes
    };
    let setup: Vec<Vec<u8>> = setup.iter().map(encoded).collect();
    let mut new_day = vec![1];
    new_day.extend_from_slice(&20_270_105_u32.to_be_bytes());
    let header = Header {
        trading_day: home.day.number(),
        rules_version: RULES_VERSION,
    };
    let mut log = Log::create(&home.log(), header).unwrap();
    for batch in [setup, vec![encoded(&Command::CloseMarket), new_day]] {
        let entries: Vec<Entry<'_>> = batch
            .iter()
            .map(|bytes| Entry {
                time: home.at("120000"),
                bytes,
            })
            .collect();
        log.append(1, &entries).unwrap();
    }
}

#[test]
fn a_restart_between_the_new_day_being_committed_and_its_file_ends_in_the_new_day() {
    let mut machines = Machines::new();
    for home in &machines.homes {
        yesterday_with_its_new_day_saved(home);
    }
    machines.now = "20270105T000100".to_owned();

    for index in 0..3 {
        machines.start(index);
    }

    let mut orders = trade_into_the_new_day(&machines);
    orders.finish(&machines, &[0, 1, 2]);
    machines.agree(&[0, 1, 2]);
    for home in &machines.homes {
        wait_for_file(&home.logs().join("20270105.log"));
    }
}

#[test]
fn a_machine_that_lost_a_folder_one_machine_began_says_to_copy_it_and_never_drifts() {
    let mut machines = Machines::new();
    let alone = machines.homes[0].start();
    let client = Client::join(alone.orders, USERS[0], 1);
    let mut orders = Orders::default();
    orders.trade(&client, 10);
    drop(client);
    drop(alone);
    for index in 1..3 {
        fs::copy(machines.homes[0].log(), machines.homes[index].log()).unwrap();
    }
    for index in 0..3 {
        machines.start(index);
    }
    orders.finish(&machines, &[0, 1, 2]);
    machines.agree(&[0, 1, 2]);
    let harmed = a_follower(&machines);
    machines.kill(harmed);
    let logs = machines.homes[harmed].logs();
    fs::remove_dir_all(&logs).unwrap();
    fs::create_dir(&logs).unwrap();

    let output = refused(&mut machines.process(harmed));

    assert!(
        output.contains("copy a healthy machine's folder"),
        "{output}"
    );
    for entry in fs::read_dir(machines.homes[harmed].logs()).unwrap() {
        let name = entry.unwrap().file_name();
        assert!(
            name != "20270104.log",
            "it began the day without its opening"
        );
    }
}
