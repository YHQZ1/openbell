use std::fs;
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use openbell_bots::load::{STOCKS, accounts, due_after, order};
use openbell_bots::{ExchangeConfig, Rng, symbol};
use openbell_client::{Connection, Heard, Login, send};
use openbell_protocol::itch::Symbol;
use openbell_protocol::ouch::Outbound;
use openbell_protocol::soup::ClientPacket;

use crate::cluster::{A_WHILE, Machines};
use crate::common::{PATIENCE, rebuild};
use crate::crash::{Random, setting};

const KILLS: u64 = 4;
const KILLS_PER_CLUSTER: u64 = 8;
const FOLLOWER_EVERY: u64 = 4;
const USUAL_CLIENTS: u64 = 4;
const USUAL_RATE: u64 = 2_000;
const ANSWERED_SENT_AGAIN: u32 = 3;
const ORDERS_BEFORE_A_KILL: u32 = 50;
const SLOWEST_ALLOWED: Duration = Duration::from_secs(2);
const CATCH_UP_WITHIN: Duration = Duration::from_secs(30);
const WINDOW_BEFORE: Duration = Duration::from_millis(400);
const WINDOW_AFTER: Duration = Duration::from_millis(1_000);

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Account {
    accepted: u32,
    sent: u32,
    heard: Vec<Vec<u8>>,
    verified: u64,
    above: Option<u32>,
    logged_in: Option<Instant>,
    confirmed_again: Option<Instant>,
    latest: Option<Instant>,
    widest: Duration,
}

impl Account {
    fn next_message(&self) -> u64 {
        self.verified + self.heard.len() as u64 + 1
    }

    fn hear(&mut self, message: Vec<u8>) {
        let at = Instant::now();
        match Outbound::decode(&message).unwrap() {
            Outbound::Accepted { order, .. } => {
                assert_eq!(
                    order.user_ref,
                    self.accepted + 1,
                    "a confirmed order was lost or happened twice"
                );
                self.accepted = order.user_ref;
                if let Some(latest) = self.latest {
                    self.widest = self.widest.max(at.duration_since(latest));
                }
                self.latest = Some(at);
                if self.above.is_some_and(|above| order.user_ref > above) {
                    self.above = None;
                    self.confirmed_again = Some(at);
                }
            }
            rejected @ Outbound::Rejected { .. } => panic!("{rejected:?}"),
            _ => {}
        }
        self.heard.push(message);
    }
}

#[derive(Clone)]
struct Load {
    config: Arc<ExchangeConfig>,
    orders: Arc<Mutex<[SocketAddr; 3]>>,
    rate: u64,
    stop: Arc<AtomicBool>,
}

impl Load {
    fn login(&self, client: usize) -> Login {
        let account = &self.config.accounts[client];
        Login {
            username: account.username.clone(),
            password: account.password.clone(),
        }
    }

    fn connect(&self, client: usize, from: u64) -> Connection {
        let started = Instant::now();
        loop {
            let addresses = *lock(&self.orders);
            for address in addresses {
                if let Ok(connection) = Connection::log_in(address, &self.login(client), b"", from)
                {
                    assert_eq!(connection.sequence, from, "the leader has fewer messages");
                    return connection;
                }
            }
            assert!(started.elapsed() < PATIENCE, "no leader took a client");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn trade(&self, client: usize, account: &Arc<Mutex<Account>>, start: Instant) {
        let first = lock(account).sent + 1;
        while !self.over(account) {
            let from = lock(account).next_message();
            let mut connection = self.connect(client, from);
            lock(account).logged_in = Some(Instant::now());
            let gone = Arc::new(AtomicBool::new(false));
            let writer = self.write(
                client,
                connection.socket.try_clone().unwrap(),
                account,
                &gone,
                (start, first),
            );
            while !self.over(account) {
                match connection.packets.listen() {
                    Ok(Heard::Message(message)) => lock(account).hear(message),
                    Ok(Heard::Heartbeat) => {}
                    Err(_) => break,
                }
            }
            gone.store(true, Ordering::SeqCst);
            let _closed = connection.socket.shutdown(Shutdown::Both);
            writer.join().unwrap();
        }
    }

    fn over(&self, account: &Mutex<Account>) -> bool {
        let account = lock(account);
        self.stop.load(Ordering::SeqCst) && account.accepted == account.sent
    }

    fn write(
        &self,
        client: usize,
        socket: TcpStream,
        account: &Arc<Mutex<Account>>,
        gone: &Arc<AtomicBool>,
        (start, first): (Instant, u32),
    ) -> JoinHandle<()> {
        let load = self.clone();
        let account = Arc::clone(account);
        let gone = Arc::clone(gone);
        thread::spawn(move || {
            let stocks: Vec<Symbol> = STOCKS.map(|name| symbol(name).unwrap()).to_vec();
            let clients = u32::try_from(load.config.accounts.len()).unwrap();
            let client = u32::try_from(client).unwrap();
            let answered = lock(&account).accepted;
            let mut request = answered.saturating_sub(ANSWERED_SENT_AGAIN).max(first - 1) + 1;
            let mut message = Vec::new();
            while !gone.load(Ordering::SeqCst) {
                if request > lock(&account).sent {
                    if load.stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let place = u64::from(request - first);
                    let due = start + due_after(client, place, clients, load.rate);
                    if let Some(early) = due.checked_duration_since(Instant::now()) {
                        thread::sleep(early);
                    }
                    lock(&account).sent = request;
                }
                let seed = u64::from(client) << 32 | u64::from(request);
                message.clear();
                order(&mut Rng::new(seed), &stocks, request).encode(&mut message);
                if send(&socket, &ClientPacket::UnsequencedData(&message)).is_err() {
                    break;
                }
                request += 1;
            }
        })
    }
}

struct Trading {
    machines: Machines,
    load: Load,
    accounts: Vec<Arc<Mutex<Account>>>,
    traders: Vec<JoinHandle<()>>,
}

impl Trading {
    fn start(clients: u32, rate: u64) -> Self {
        let config = accounts(clients).unwrap();
        let mut machines = Machines::new();
        machines.printing_fingerprints = false;
        for home in &machines.homes {
            fs::remove_file(home.config()).unwrap();
            config.write_new(&home.config()).unwrap();
        }
        for index in 0..3 {
            machines.start(index);
        }
        let nowhere = SocketAddr::from(([127, 0, 0, 1], 0));
        let load = Load {
            config: Arc::new(config),
            orders: Arc::new(Mutex::new([nowhere; 3])),
            rate,
            stop: Arc::default(),
        };
        let trading = Self {
            machines,
            load,
            accounts: (0..clients).map(|_| Arc::default()).collect(),
            traders: Vec::new(),
        };
        trading.note_addresses();
        trading
    }

    fn note_addresses(&self) {
        let mut addresses = lock(&self.load.orders);
        for (slot, machine) in addresses.iter_mut().zip(&self.machines.running) {
            if let Some(machine) = machine {
                *slot = machine.orders;
            }
        }
    }

    fn go(&mut self) {
        self.load.stop.store(false, Ordering::SeqCst);
        let start = Instant::now() + A_WHILE;
        self.traders = self
            .accounts
            .iter()
            .enumerate()
            .map(|(client, account)| {
                let load = self.load.clone();
                let account = Arc::clone(account);
                thread::spawn(move || load.trade(client, &account, start))
            })
            .collect();
    }

    fn leader(&self) -> usize {
        let started = Instant::now();
        loop {
            for (index, machine) in self.machines.running.iter().enumerate() {
                let found = machine.as_ref().is_some_and(|machine| {
                    Connection::log_in(machine.feed, &self.load.config.feed, b"", u64::MAX).is_ok()
                });
                if found {
                    return index;
                }
            }
            assert!(
                started.elapsed() < PATIENCE,
                "no leader; the machines said {:?}",
                self.machines
                    .running
                    .iter()
                    .map(|machine| machine.as_ref().map(|machine| machine.notices()))
                    .collect::<Vec<_>>()
            );
            thread::sleep(A_WHILE);
        }
    }

    fn widest(&self) -> Duration {
        self.accounts
            .iter()
            .map(|account| lock(account).widest)
            .max()
            .unwrap()
    }

    fn trade_on(&self) {
        let wanted: Vec<u32> = self
            .accounts
            .iter()
            .map(|account| lock(account).accepted + ORDERS_BEFORE_A_KILL)
            .collect();
        let started = Instant::now();
        while self
            .accounts
            .iter()
            .zip(&wanted)
            .any(|(account, &wanted)| lock(account).accepted < wanted)
        {
            assert!(started.elapsed() < PATIENCE, "trading stopped");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn watch_gaps(&self) {
        for account in &self.accounts {
            let mut account = lock(account);
            account.widest = Duration::ZERO;
            account.latest = Some(Instant::now());
        }
    }

    fn kill_leader(&mut self) -> Takeover {
        let leader = self.leader();
        for machine in self.machines.running.iter().flatten() {
            machine.notices();
        }
        self.machines.kill(leader);
        let killed = Instant::now();
        for account in &self.accounts {
            let mut account = lock(account);
            account.logged_in = None;
            account.confirmed_again = None;
            account.above = Some(account.sent);
        }
        let took = loop {
            let all: Option<Vec<Instant>> = self
                .accounts
                .iter()
                .map(|account| lock(account).confirmed_again)
                .collect();
            if let Some(all) = all {
                break all.into_iter().max().unwrap().duration_since(killed);
            }
            assert!(killed.elapsed() < PATIENCE, "trading did not resume");
            thread::sleep(Duration::from_millis(1));
        };
        let logged_in = self
            .accounts
            .iter()
            .filter_map(|account| lock(account).logged_in)
            .max()
            .unwrap()
            .duration_since(killed);
        let mut said = Vec::new();
        for (name, machine) in ["A", "B", "C"].iter().zip(&self.machines.running) {
            for (at, line) in machine.iter().flat_map(|machine| machine.notices()) {
                let after = at.saturating_duration_since(killed);
                said.push(format!("{name} at {after:.0?}: {line}"));
            }
        }
        Takeover {
            machine: leader,
            logged_in,
            took,
            said,
        }
    }

    fn bring_back(&mut self, index: usize) -> Duration {
        let started = Instant::now();
        self.machines.start(index);
        self.note_addresses();
        loop {
            let leader = self.leader();
            let [first, second] = self.machines.followers(leader);
            let other = if first == index { second } else { first };
            let length = |index: usize| {
                fs::metadata(self.machines.homes[index].log()).map_or(0, |file| file.len())
            };
            let wanted = length(other);
            thread::sleep(A_WHILE);
            if length(index) >= wanted {
                return started.elapsed();
            }
            assert!(
                started.elapsed() < CATCH_UP_WITHIN,
                "machine {index} did not catch up under load: {} of {} bytes",
                length(index),
                length(other)
            );
        }
    }

    fn settle(&mut self) {
        self.load.stop.store(true, Ordering::SeqCst);
        let started = Instant::now();
        for trader in self.traders.drain(..) {
            while !trader.is_finished() {
                assert!(started.elapsed() < PATIENCE, "an order was never confirmed");
                thread::sleep(A_WHILE);
            }
            trader.join().unwrap();
        }
    }

    fn check(&mut self) {
        let leader = self.leader();
        let address = self.machines.machine(leader).orders;
        for (client, account) in self.accounts.iter().enumerate() {
            let mut account = lock(account);
            let end = Connection::log_in(address, &self.load.login(client), b"", u64::MAX)
                .unwrap()
                .sequence;
            let from = account.verified + 1;
            let mut connection =
                Connection::log_in(address, &self.load.login(client), b"", from).unwrap();
            let mut heard = std::mem::take(&mut account.heard).into_iter();
            for number in from..end {
                let again = loop {
                    if let Heard::Message(message) = connection.packets.listen().unwrap() {
                        break message;
                    }
                };
                match heard.next() {
                    Some(first) => assert_eq!(again, first, "client {client}, message {number}"),
                    None => assert!(
                        !matches!(Outbound::decode(&again), Ok(Outbound::Accepted { .. })),
                        "client {client} was never told of message {number}"
                    ),
                }
            }
            assert_eq!(
                heard.next(),
                None,
                "client {client} heard more than there is"
            );
            account.verified = end - 1;
        }
        for (index, machine) in self.machines.running.iter_mut().enumerate() {
            assert!(
                machine.as_mut().is_some_and(|machine| machine.running()),
                "machine {index} stopped"
            );
        }
    }

    fn finish(mut self) {
        let started = Instant::now();
        let paths: Vec<_> = self.machines.homes.iter().map(|home| home.log()).collect();
        loop {
            let lengths: Vec<u64> = paths
                .iter()
                .map(|path| fs::metadata(path).map_or(0, |file| file.len()))
                .collect();
            if lengths.iter().all(|&length| length == lengths[0]) {
                break;
            }
            assert!(started.elapsed() < PATIENCE, "the logs differ: {lengths:?}");
            thread::sleep(A_WHILE);
        }
        for index in 0..3 {
            self.machines.kill(index);
        }
        let copies: Vec<(u64, usize)> = self
            .machines
            .homes
            .iter()
            .map(|home| {
                let rebuilt = rebuild(&home.log(), home.day);
                (rebuilt.engine.fingerprint(), rebuilt.commands.len())
            })
            .collect();
        assert_eq!(copies[0], copies[1], "machines A and B differ");
        assert_eq!(copies[0], copies[2], "machines A and C differ");
        let orders: u64 = self
            .accounts
            .iter()
            .map(|account| u64::from(lock(account).sent))
            .sum();
        println!(
            "cluster: {orders} orders, fingerprint {:016x} after {} commands on all three",
            copies[0].0, copies[0].1
        );
    }
}

struct Takeover {
    machine: usize,
    logged_in: Duration,
    took: Duration,
    said: Vec<String>,
}

fn report(what: &str, mut times: Vec<Duration>) -> Option<Duration> {
    times.sort_unstable();
    let at = |hundredths: usize| times[(times.len() * hundredths).div_ceil(100).max(1) - 1];
    let slowest = *times.last()?;
    println!(
        "{what}: {} times, fastest {:?}, median {:?}, 99 in 100 under {:?}, slowest {slowest:?}",
        times.len(),
        times[0],
        at(50),
        at(99),
    );
    Some(at(99))
}

#[test]
fn leaders_killed_under_load_lose_nothing_and_are_replaced_quickly() {
    let kills = setting("OPENBELL_CLUSTER_KILLS").unwrap_or(KILLS);
    let clients =
        u32::try_from(setting("OPENBELL_CLUSTER_CLIENTS").unwrap_or(USUAL_CLIENTS)).unwrap();
    let rate = setting("OPENBELL_CLUSTER_RATE").unwrap_or(USUAL_RATE);
    let seed = setting("OPENBELL_CRASH_SEED").unwrap_or_else(|| {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        since.as_nanos() as u64 | 1
    });
    println!("OPENBELL_CRASH_SEED={seed}, {clients} clients, {rate} orders a second");
    let mut random = Random(seed);
    let mut takeovers = Vec::new();
    let mut logins = Vec::new();
    let mut pauses = Vec::new();
    let mut usual = Vec::new();
    let mut catch_ups = Vec::new();

    while (takeovers.len() as u64) < kills {
        let mut trading = Trading::start(clients, rate);
        for round in 1.. {
            if round > KILLS_PER_CLUSTER || takeovers.len() as u64 >= kills {
                break;
            }
            let done = takeovers.len();
            trading.go();
            trading.trade_on();
            thread::sleep(Duration::from_millis(100 + random.below(600)));
            trading.watch_gaps();
            thread::sleep(WINDOW_BEFORE);
            let before = trading.widest();
            thread::sleep(Duration::from_micros(random.below(100_000)));

            if round % FOLLOWER_EVERY == 0 {
                let leader = trading.leader();
                let follower = trading.machines.followers(leader)[random.below(2) as usize];
                trading.watch_gaps();
                trading.machines.kill(follower);
                thread::sleep(WINDOW_AFTER);
                trading.trade_on();
                let pause = trading.widest();
                let caught_up = trading.bring_back(follower);
                println!(
                    "round follower {} {} {}",
                    pause.as_micros(),
                    before.as_micros(),
                    caught_up.as_micros()
                );
                pauses.push(pause);
                usual.push(before);
                catch_ups.push(caught_up);
            } else {
                let takeover = trading.kill_leader();
                let caught_up = trading.bring_back(takeover.machine);
                println!(
                    "round leader {} {} {}",
                    takeover.took.as_micros(),
                    takeover.logged_in.as_micros(),
                    caught_up.as_micros()
                );
                if takeover.took >= SLOWEST_ALLOWED / 2 {
                    println!(
                        "slow takeover {done}: {:?}, every client logged in again after {:?}",
                        takeover.took, takeover.logged_in
                    );
                    for line in &takeover.said {
                        println!("  {line}");
                    }
                }
                takeovers.push(takeover.took);
                logins.push(takeover.logged_in);
                catch_ups.push(caught_up);
            }
            trading.settle();
            trading.check();
        }
        trading.finish();
    }

    report("catching up", catch_ups);
    report("every client logged in again", logins);
    report("widest gap with a follower dead", pauses);
    report("widest gap with all three", usual);
    let slow = report("takeovers", takeovers).unwrap();
    assert!(slow < SLOWEST_ALLOWED, "{slow:?}");
}
