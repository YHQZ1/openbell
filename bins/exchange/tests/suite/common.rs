use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Process, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use openbell_engine::{Account, Command, Engine, Event, RULES_VERSION};
use openbell_exchange::{Day, parse_time};
use openbell_protocol::door;
use openbell_protocol::itch::{self, Side, Symbol};
use openbell_protocol::ouch::{
    CancelOrder, ClOrdId, EnterOrder, Inbound, Outbound, ReplaceOrder, TimeInForce,
};
use openbell_protocol::soup::{ClientPacket, RejectCode, ServerPacket};
use openbell_sequencer::{Header, Log};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

pub(crate) const BINARY: &str = env!("CARGO_BIN_EXE_openbell-exchange");
pub(crate) const PATIENCE: Duration = Duration::from_secs(20);
pub(crate) const USERS: [(&str, &str); 3] = [
    ("asha", "fake-asha"),
    ("ben", "fake-ben"),
    ("cara", "fake-cara"),
];
pub(crate) const FEED: (&str, &str) = ("feed", "fake-feed");
const NANOS_IN_A_DAY: u64 = 86_400_000_000_000;
pub(crate) const DOLLARS: u64 = 1_000_000;
pub(crate) const SHARES: u64 = 10_000;

pub(crate) fn symbol(name: &str) -> Symbol {
    let mut symbol = [b' '; 8];
    symbol[..name.len()].copy_from_slice(name.as_bytes());
    Symbol(symbol)
}

pub(crate) fn config_text(extra: &str) -> String {
    let accounts: Vec<String> = USERS
        .iter()
        .zip(1..)
        .map(|((username, password), id)| {
            format!(
                r#"{{"id":{id},"username":"{username}","password":"{password}",
                "dollars":{DOLLARS},"shares":{{"AAPL":{SHARES},"MSFT":{SHARES}}}}}"#
            )
        })
        .collect();
    format!(
        r#"{{"stocks":["AAPL","MSFT"],"accounts":[{}],
        "feed":{{"username":"{}","password":"{}"}}{extra}}}"#,
        accounts.join(","),
        FEED.0,
        FEED.1
    )
}

pub(crate) struct Home {
    pub(crate) folder: TempDir,
    pub(crate) day: Day,
}

impl Home {
    pub(crate) fn new() -> Self {
        Self::with_config("")
    }

    pub(crate) fn with_config(extra: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = Self {
            folder,
            day: Day::parse("20270104").unwrap(),
        };
        std::fs::create_dir(home.logs()).unwrap();
        std::fs::write(home.config(), config_text(extra)).unwrap();
        home
    }

    pub(crate) fn config(&self) -> PathBuf {
        self.folder.path().join("config.json")
    }

    pub(crate) fn logs(&self) -> PathBuf {
        self.folder.path().join("logs")
    }

    pub(crate) fn log(&self) -> PathBuf {
        self.logs().join(format!("{}.log", self.day))
    }

    pub(crate) fn at(&self, time: &str) -> u64 {
        parse_time(&format!("{}T{time}", self.day)).unwrap()
    }

    pub(crate) fn arguments(&self) -> Vec<String> {
        let path = |path: PathBuf| path.to_str().unwrap().to_owned();
        [
            "--config",
            &path(self.config()),
            "--logs",
            &path(self.logs()),
            "--now",
            &format!("{}T120000", self.day),
            "--port",
            "0",
            "--feed-port",
            "0",
            "--door-port",
            "0",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    pub(crate) fn start(&self) -> Exchange {
        let mut process = Process::new(BINARY);
        process.args(self.arguments()).arg("--fingerprints");
        Exchange::spawn(process).ready()
    }
}

pub(crate) type States = BTreeMap<(u32, u64), String>;

pub(crate) struct Exchange {
    pub(crate) process: Child,
    pub(crate) states: Arc<Mutex<States>>,
    lines: Receiver<(Instant, String)>,
    reader: Option<JoinHandle<()>>,
    pub(crate) orders: SocketAddr,
    pub(crate) feed: SocketAddr,
    pub(crate) door: SocketAddr,
    pub(crate) status: SocketAddr,
    pub(crate) session: String,
    pub(crate) replayed: u64,
    pub(crate) state: String,
}

impl Drop for Exchange {
    fn drop(&mut self) {
        self.kill();
    }
}

impl Exchange {
    pub(crate) fn spawn(mut process: Process) -> Self {
        let mut process = process.stdout(Stdio::piped()).spawn().unwrap();
        let out = BufReader::new(process.stdout.take().unwrap());
        let states = Arc::new(Mutex::new(BTreeMap::new()));
        let (send, lines) = channel();
        let seen = Arc::clone(&states);
        let reader = thread::spawn(move || {
            let mut out = out;
            let mut line = String::new();
            let mut day = 0;
            while out.read_line(&mut line).unwrap_or(0) > 0 && line.ends_with('\n') {
                let text = line.trim_end();
                if let Some((number, state)) = text
                    .strip_prefix("message ")
                    .and_then(|rest| rest.split_once(" state "))
                {
                    seen.lock()
                        .unwrap()
                        .insert((day, number.parse().unwrap()), state.to_owned());
                } else if let Some(number) = text.strip_prefix("day ") {
                    day = number.parse().unwrap();
                } else if send.send((Instant::now(), text.to_owned())).is_err() {
                    break;
                }
                line.clear();
            }
        });
        let nowhere = SocketAddr::from(([127, 0, 0, 1], 0));
        Self {
            process,
            states,
            lines,
            reader: Some(reader),
            orders: nowhere,
            feed: nowhere,
            door: nowhere,
            status: nowhere,
            session: String::new(),
            replayed: 0,
            state: String::new(),
        }
    }

    pub(crate) fn ready(mut self) -> Self {
        loop {
            let (_, line) = self.lines.recv_timeout(PATIENCE).expect("no start-up line");
            if let Some(rest) = line.strip_prefix("replayed ") {
                let (count, state) = rest.split_once(" messages, state ").unwrap();
                self.replayed = count.parse().unwrap();
                state.clone_into(&mut self.state);
            } else if let Some(address) = line.strip_prefix("orders on ") {
                self.orders = address.parse().unwrap();
            } else if let Some(address) = line.strip_prefix("feed on ") {
                self.feed = address.parse().unwrap();
            } else if let Some(address) = line.strip_prefix("door on ") {
                self.door = address.parse().unwrap();
            } else if let Some(address) = line.strip_prefix("status on ") {
                self.status = address.parse().unwrap();
            } else if let Some(session) = line.strip_prefix("session ") {
                session.clone_into(&mut self.session);
                return self;
            }
        }
    }

    pub(crate) fn kill(&mut self) {
        let _gone = self.process.kill();
        let _status = self.process.wait();
        if let Some(reader) = self.reader.take() {
            let _read_to_the_end = reader.join();
        }
    }

    pub(crate) fn exit_status(&mut self) -> ExitStatus {
        let started = Instant::now();
        loop {
            if let Some(status) = self.process.try_wait().unwrap() {
                return status;
            }
            assert!(started.elapsed() < PATIENCE, "it did not stop");
            thread::sleep(Duration::from_millis(10));
        }
    }

    pub(crate) fn says(&self, text: &str) {
        loop {
            let (_, line) = self
                .lines
                .recv_timeout(PATIENCE)
                .expect("it did not say so");
            if line.contains(text) {
                return;
            }
        }
    }

    pub(crate) fn said_anything(&self) -> bool {
        self.lines.recv_timeout(PATIENCE).is_ok()
    }

    pub(crate) fn notices(&self) -> Vec<(Instant, String)> {
        self.lines.try_iter().collect()
    }

    pub(crate) fn running(&mut self) -> bool {
        self.process.try_wait().unwrap().is_none()
    }

    pub(crate) fn states(&self) -> States {
        self.states.lock().unwrap().clone()
    }
}

#[derive(Debug)]
pub(crate) struct Client {
    pub(crate) socket: TcpStream,
    pub(crate) session: Vec<u8>,
    pub(crate) sequence: u64,
}

pub(crate) fn connect(address: SocketAddr) -> TcpStream {
    let socket = TcpStream::connect(address).unwrap();
    socket.set_read_timeout(Some(PATIENCE)).unwrap();
    socket.set_write_timeout(Some(PATIENCE)).unwrap();
    socket
}

pub(crate) fn read_packet(mut socket: &TcpStream) -> io::Result<Vec<u8>> {
    let mut length = [0; 2];
    socket.read_exact(&mut length)?;
    let mut packet = vec![0; usize::from(u16::from_be_bytes(length))];
    socket.read_exact(&mut packet)?;
    Ok(packet)
}

pub(crate) fn encode(packet: &ClientPacket<'_>) -> Vec<u8> {
    let mut bytes = Vec::new();
    packet.encode(&mut bytes).unwrap();
    bytes
}

pub(crate) fn login(
    address: SocketAddr,
    (username, password): (&str, &str),
    session: &[u8],
    sequence: u64,
) -> Result<Client, RejectCode> {
    let mut socket = connect(address);
    socket
        .write_all(&encode(&ClientPacket::LoginRequest {
            username: username.as_bytes(),
            password: password.as_bytes(),
            session,
            sequence,
        }))
        .unwrap();
    let packet = read_packet(&socket).unwrap();
    match ServerPacket::decode(&packet).unwrap() {
        ServerPacket::LoginAccepted { session, sequence } => Ok(Client {
            session: session.to_vec(),
            sequence,
            socket,
        }),
        ServerPacket::LoginRejected(code) => Err(code),
        other => panic!("{other:?} in answer to a login"),
    }
}

impl Client {
    pub(crate) fn join(address: SocketAddr, who: (&str, &str), from: u64) -> Self {
        login(address, who, b"", from).unwrap()
    }

    pub(crate) fn send(&self, order: &Inbound) {
        let mut message = Vec::new();
        order.encode(&mut message);
        self.send_bytes(&message);
    }

    pub(crate) fn send_bytes(&self, message: &[u8]) {
        (&self.socket)
            .write_all(&encode(&ClientPacket::UnsequencedData(message)))
            .unwrap();
    }

    pub(crate) fn next_message(&self) -> io::Result<Vec<u8>> {
        next_message(&self.socket)
    }

    pub(crate) fn messages(&self, count: usize) -> Vec<Vec<u8>> {
        (0..count).map(|_| self.next_message().unwrap()).collect()
    }

    pub(crate) fn replies(&self, count: usize) -> Vec<Outbound> {
        decode_replies(&self.messages(count))
    }

    pub(crate) fn feed(&self, count: usize) -> Vec<itch::Message> {
        self.messages(count)
            .iter()
            .map(|message| itch::parse(message).unwrap())
            .collect()
    }

    pub(crate) fn hears_nothing_for(&self, time: Duration) {
        let started = Instant::now();
        self.socket.set_read_timeout(Some(time)).unwrap();
        while started.elapsed() < time {
            match read_packet(&self.socket) {
                Ok(packet) => assert_eq!(
                    ServerPacket::decode(&packet).unwrap(),
                    ServerPacket::Heartbeat
                ),
                Err(error) => {
                    assert!(
                        matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ),
                        "{error}"
                    );
                    break;
                }
            }
        }
        self.socket.set_read_timeout(Some(PATIENCE)).unwrap();
    }
}

pub(crate) fn next_message(socket: &TcpStream) -> io::Result<Vec<u8>> {
    let started = Instant::now();
    while started.elapsed() < PATIENCE {
        let packet = read_packet(socket)?;
        match ServerPacket::decode(&packet).unwrap() {
            ServerPacket::SequencedData(message) => return Ok(message.to_vec()),
            ServerPacket::Heartbeat => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

pub(crate) fn is_closed(socket: &TcpStream) -> bool {
    let started = Instant::now();
    while started.elapsed() < PATIENCE {
        match read_packet(socket) {
            Ok(_) => {}
            Err(error) => {
                return !matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                );
            }
        }
    }
    false
}

pub(crate) fn decode_replies(messages: &[Vec<u8>]) -> Vec<Outbound> {
    messages
        .iter()
        .map(|message| Outbound::decode(message).unwrap())
        .collect()
}

pub(crate) fn enter(
    user_ref: u32,
    side: Side,
    quantity: u32,
    name: &str,
    price: u64,
    time_in_force: TimeInForce,
) -> Inbound {
    Inbound::Enter(EnterOrder {
        user_ref,
        side,
        quantity,
        symbol: symbol(name),
        price,
        time_in_force,
        cl_ord_id: client_order_id(user_ref),
    })
}

pub(crate) fn replace(orig_user_ref: u32, user_ref: u32, quantity: u32, price: u64) -> Inbound {
    Inbound::Replace(ReplaceOrder {
        orig_user_ref,
        user_ref,
        quantity,
        price,
        time_in_force: TimeInForce::Day,
        cl_ord_id: client_order_id(user_ref),
    })
}

pub(crate) fn cancel(user_ref: u32, quantity: u32) -> Inbound {
    Inbound::Cancel(CancelOrder { user_ref, quantity })
}

pub(crate) fn client_order_id(user_ref: u32) -> ClOrdId {
    ClOrdId(format!("{user_ref:<14}").as_bytes().try_into().unwrap())
}

pub(crate) struct Rebuilt {
    pub(crate) engine: Engine,
    pub(crate) opening: usize,
    pub(crate) commands: Vec<Command>,
    pub(crate) times: Vec<u64>,
    pub(crate) feed: Vec<Vec<u8>>,
    pub(crate) replies: BTreeMap<Account, usize>,
}

pub(crate) fn rebuild(log: &Path, day: Day) -> Rebuilt {
    let header = Header {
        trading_day: day.number(),
        rules_version: RULES_VERSION,
    };
    let log = Log::open(log, header).unwrap();
    let mut rebuilt = Rebuilt {
        engine: Engine::default(),
        opening: 0,
        commands: Vec::new(),
        times: Vec::new(),
        feed: Vec::new(),
        replies: BTreeMap::new(),
    };
    let mut opening = log.opening();
    let mut entries = log.entries();
    let mut events = Vec::new();
    loop {
        let (time, bytes) = if let Some(entry) = opening.next_entry().unwrap() {
            rebuilt.opening += 1;
            (entry.time, entry.bytes)
        } else if let Some(stored) = entries.next_entry().unwrap() {
            (stored.time, stored.bytes)
        } else {
            break;
        };
        if bytes.is_empty() {
            continue;
        }
        let time = time % NANOS_IN_A_DAY;
        let command = Command::decode(bytes).unwrap();
        rebuilt.commands.push(command);
        rebuilt.times.push(time);
        rebuilt.engine.apply(time, &command, &mut events);
        for event in events.drain(..) {
            match event {
                Event::Feed(message) => {
                    let mut bytes = Vec::new();
                    message.encode(&mut bytes).unwrap();
                    rebuilt.feed.push(bytes);
                }
                Event::Reply(reply) => *rebuilt.replies.entry(reply.account).or_default() += 1,
                Event::Refused { command, reason } => panic!("{command:?} refused: {reason:?}"),
            }
        }
    }
    rebuilt
}

pub(crate) fn assert_same_books(engine: &Engine, feed: &[Vec<u8>]) {
    let mut market = openbell_replay::Market::default();
    for message in feed {
        market.apply(&itch::parse(message).unwrap());
    }
    assert!(market.stats().refused.is_empty(), "{:?}", market.stats());
    assert_eq!(market.stats().out_of_turn.count, 0);
    assert_eq!(market.stats().crossed.count, 0);
    assert_eq!(market.stats().locked.count, 0);
    for locate in 1..=2 {
        for side in [Side::Buy, Side::Sell] {
            let own: Vec<_> = engine.book(locate).unwrap().orders(side).collect();
            let from_feed: Vec<_> = market
                .book(locate)
                .map(|book| book.orders(side).collect())
                .unwrap_or_default();
            assert_eq!(own, from_feed, "stock {locate} {side:?}");
        }
    }
}

pub(crate) fn assert_nothing_made_or_lost(engine: &Engine) {
    let holdings = |locate| {
        (1..=3)
            .map(|id| engine.shares(Account(id), locate).total)
            .sum::<u64>()
    };
    let cash: u64 = (1..=3)
        .map(|id| engine.cash(Account(id)).unwrap().total)
        .sum();
    assert_eq!(cash, 3 * DOLLARS * 10_000);
    assert_eq!(holdings(1), 3 * SHARES);
    assert_eq!(holdings(2), 3 * SHARES);
}

pub(crate) const WEB: (&str, &str) = ("web", "fake-web");
pub(crate) const DOOR: &str = r#","door":{"username":"web","password":"fake-web"}"#;

pub(crate) fn hash(key: &str) -> [u8; 32] {
    Sha256::digest(key.to_ascii_uppercase()).into()
}

impl Client {
    pub(crate) fn ask(&self, request: &door::Request<'_>) {
        let mut message = Vec::new();
        request.encode(&mut message);
        self.send_bytes(&message);
    }

    pub(crate) fn join_person(&self, account: u32, cash: u64) {
        self.ask(&door::Request::Join { account, cash });
    }

    pub(crate) fn give_key(&self, account: u32, key: &str) {
        self.ask(&door::Request::Key {
            account,
            hash: hash(key),
        });
    }

    pub(crate) fn order_for(&self, account: u32, order: &Inbound) {
        let mut message = Vec::new();
        order.encode(&mut message);
        self.ask(&door::Request::Order {
            account,
            message: &message,
        });
    }

    pub(crate) fn told(&self) -> Told {
        told(&self.next_message().unwrap())
    }

    pub(crate) fn has_been_ended(&self) {
        loop {
            let packet = read_packet(&self.socket).unwrap();
            match ServerPacket::decode(&packet).unwrap() {
                ServerPacket::EndOfSession => return,
                ServerPacket::Heartbeat | ServerPacket::SequencedData(_) => {}
                other => panic!("unexpected {other:?}"),
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Told {
    Joined(u32, u64),
    Holds(u32, Symbol, u64),
    JoinRefused(u32),
    Order(u32, Outbound),
}

pub(crate) fn told(message: &[u8]) -> Told {
    match door::Reply::decode(message).unwrap() {
        door::Reply::Joined { account, cash } => Told::Joined(account, cash),
        door::Reply::Holds {
            account,
            symbol,
            shares,
        } => Told::Holds(account, symbol, shares),
        door::Reply::JoinRefused { account } => Told::JoinRefused(account),
        door::Reply::Order { account, message } => {
            Told::Order(account, Outbound::decode(message).unwrap())
        }
    }
}
