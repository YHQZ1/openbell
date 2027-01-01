mod programs;
mod sockets;

use std::fs::File;
use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use openbell_client::{Connection, Heard, Login, send as send_packet};
use openbell_engine::{Engine, Event, RULES_VERSION};
use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::ouch::{ClOrdId, EnterOrder, Inbound, Outbound, TimeInForce};
use openbell_protocol::soup::ClientPacket;
use openbell_replay::Market;
use openbell_sequencer::{Header, Log};
use programs::{Running, build, free_port, start_exchange};
use serde_json::{Value, json};
use sockets::{Service, Socket, connect, receive, send, service, until, update};
use tempfile::TempDir;

const BUYER: usize = 0;
const SELLER: usize = 1;

fn password() -> String {
    let mut random = [0; 10];
    File::open("/dev/urandom")
        .unwrap()
        .read_exact(&mut random)
        .unwrap();
    random
        .iter()
        .map(|byte| char::from(b'a' + byte % 26))
        .collect()
}

fn exchange_program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| build("openbell-exchange"))
}

struct Home {
    folder: TempDir,
    logins: [Login; 2],
    feed: Login,
    ports: [u16; 2],
}

struct Exchange {
    process: Running,
    orders: SocketAddr,
}

impl Home {
    fn new() -> Self {
        let login = |username: &str| Login {
            username: username.into(),
            password: password(),
        };
        let home = Self {
            folder: tempfile::tempdir().unwrap(),
            logins: [login("asha"), login("ben")],
            feed: login("feed"),
            ports: [free_port(), free_port()],
        };
        home.write_config("exchange.json", &home.feed.password);
        home
    }

    fn write_config(&self, name: &str, feed_password: &str) {
        let accounts: Vec<Value> = self
            .logins
            .iter()
            .zip(1..)
            .map(|(login, id)| {
                json!({"id": id, "username": login.username, "password": login.password,
                       "dollars": 10_000_000, "shares": {"AAPL": 1_000_000}})
            })
            .collect();
        let config = json!({"stocks": ["AAPL"], "accounts": accounts,
            "feed": {"username": self.feed.username, "password": feed_password},
            "idle_timeout_ms": 3_000});
        std::fs::write(self.path(name), config.to_string()).unwrap();
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn log(&self) -> PathBuf {
        self.path(&format!("{DAY}.log"))
    }

    fn start(&self, now: &str) -> Exchange {
        let [orders, feed] = self.ports.map(|port| port.to_string());
        let mut command = Command::new(exchange_program());
        command
            .arg("--config")
            .arg(self.path("exchange.json"))
            .arg("--logs")
            .arg(self.folder.path())
            .args(["--now", now, "--port", &orders, "--feed-port", &feed]);
        Exchange {
            process: start_exchange(command),
            orders: ([127, 0, 0, 1], self.ports[0]).into(),
        }
    }

    fn service(&self, config: &str) -> Service {
        let feed = format!("127.0.0.1:{}", self.ports[1]);
        let config = self.path(config);
        service(&[
            "--live",
            "--config",
            config.to_str().unwrap(),
            "--feed",
            &feed,
        ])
    }

    fn trader(&self, exchange: &Exchange, who: usize) -> Trader {
        let mut connection =
            Connection::log_in(exchange.orders, &self.logins[who], b"", 1).unwrap();
        let mut last = 0;
        let quiet = loop {
            match connection.packets.listen().unwrap() {
                Heard::Message(bytes) => {
                    if let Outbound::Accepted { order, .. } = Outbound::decode(&bytes).unwrap() {
                        last = order.user_ref;
                    }
                }
                Heard::Heartbeat => break last,
            }
        };
        Trader {
            connection,
            side: if who == BUYER { Side::Buy } else { Side::Sell },
            number: quiet,
        }
    }

    fn truth(&self, day: u32) -> Truth {
        let header = Header {
            trading_day: day,
            rules_version: RULES_VERSION,
        };
        let log = Log::open(&self.path(&format!("{day}.log")), header).unwrap();
        let mut opening = log.opening();
        let mut entries = log.entries();
        let mut engine = Engine::default();
        let mut events = Vec::new();
        let mut market = Market::default();
        let mut locate = 0;
        let mut trades = Vec::new();
        loop {
            let (time, bytes) = if let Some(entry) = opening.next_entry().unwrap() {
                (entry.time, entry.bytes)
            } else if let Some(stored) = entries.next_entry().unwrap() {
                (stored.time, stored.bytes)
            } else {
                break;
            };
            let command = openbell_engine::Command::decode(bytes).unwrap();
            engine.apply(time, &command, &mut events);
            for event in events.drain(..) {
                if let Event::Feed(message) = event {
                    locate = locate.max(message.locate);
                    if let Some(trade) = market.apply(&message) {
                        trades.push(json!([trade.price.0, trade.shares]));
                    }
                }
            }
        }
        let book = market.book(locate).unwrap();
        let side = |side| {
            let levels = book.depth(side).take(32);
            levels
                .map(|level| json!([level.price.0, level.shares]))
                .collect()
        };
        trades.reverse();
        trades.truncate(50);
        Truth {
            bids: side(Side::Buy),
            asks: side(Side::Sell),
            trades,
        }
    }
}

struct Truth {
    bids: Vec<Value>,
    asks: Vec<Value>,
    trades: Vec<Value>,
}

struct Trader {
    connection: Connection,
    side: Side,
    number: u32,
}

impl Trader {
    fn order(&mut self, shares: u32, price: u64) {
        self.number += 1;
        let mut message = Vec::new();
        Inbound::Enter(EnterOrder {
            user_ref: self.number,
            side: self.side,
            quantity: shares,
            symbol: Symbol(*b"AAPL    "),
            price,
            time_in_force: TimeInForce::Day,
            cl_ord_id: ClOrdId([b' '; 14]),
        })
        .encode(&mut message);
        send_packet(
            &self.connection.socket,
            &ClientPacket::UnsequencedData(&message),
        )
        .unwrap();
    }

    fn accepted(&mut self) {
        loop {
            let Heard::Message(bytes) = self.connection.packets.listen().unwrap() else {
                continue;
            };
            if let Outbound::Accepted { order, .. } = Outbound::decode(&bytes).unwrap()
                && order.user_ref == self.number
            {
                return;
            }
        }
    }
}

fn trade_once(home: &Home, exchange: &Exchange, rounds: u32) {
    let mut seller = home.trader(exchange, SELLER);
    let mut buyer = home.trader(exchange, BUYER);
    for round in 0..rounds {
        let price = 1_000_000 + u64::from(round % 7) * 100;
        seller.order(30, price);
        seller.accepted();
        buyer.order(10 + round % 5, price);
        buyer.accepted();
        buyer.order(5, 900_000 - u64::from(round % 40) * 100);
        buyer.accepted();
    }
}

fn feed(socket: &mut Socket, state: &str) -> Value {
    until(socket, |value| {
        value["type"] == "feed" && value["state"] == state
    })
}

fn listed(socket: &mut Socket) {
    until(socket, |value| value["type"] == "instruments");
}

fn watch(socket: &mut Socket) -> Value {
    send(socket, json!({"v": 1, "type": "select", "symbol": "AAPL"}));
    until(socket, |value| value["type"] == "stock")
}

fn late_joiner(service: &Service) -> (Vec<Value>, Value) {
    let mut socket = connect(service);
    listed(&mut socket);
    let stock = watch(&mut socket);
    let shown = update(&mut socket, |update| update["symbol"] == "AAPL");
    let trades = stock["trades"].as_array().unwrap();
    let trades = trades
        .iter()
        .map(|trade| json!([trade["price"], trade["shares"]]))
        .collect();
    (trades, shown)
}

fn assert_shows(service: &Service, truth: &Truth) {
    let started = Instant::now();
    loop {
        let (trades, shown) = late_joiner(service);
        let book = (&shown["bids"], &shown["asks"]);
        let expected = (&json!(truth.bids), &json!(truth.asks));
        if book == expected && trades == truth.trades {
            assert_eq!(shown["faults"], 0);
            assert_eq!(shown["last"], truth.trades[0][0]);
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the screen has {shown} and {trades:?}, the log has {:?} {:?} {:?}",
            truth.bids,
            truth.asks,
            truth.trades
        );
        thread::sleep(Duration::from_millis(50));
    }
}

const DAY: &str = "20270104";
const DAY_NUMBER: u32 = 20_270_104;
const NOON: &str = "20270104T120000";

#[test]
fn a_viewer_watches_the_exchange_trade_and_a_late_one_sees_the_same() {
    let home = Home::new();
    let service = home.service("exchange.json");
    let mut early = connect(&service);
    assert_eq!(receive(&mut early)["date"], Value::Null);
    assert_eq!(receive(&mut early)["state"], "connecting");

    let mut exchange = home.start(NOON);
    assert_eq!(feed(&mut early, "live")["date"], "2027-01-04");
    listed(&mut early);
    watch(&mut early);
    trade_once(&home, &exchange, 70);
    let mut seen = 0;
    update(&mut early, |update| {
        seen += update["trades"].as_array().unwrap().len();
        seen >= 70
    });
    update(&mut early, |update| {
        !update["samples"].as_array().unwrap().is_empty()
    });

    let (live_trades, _) = late_joiner(&service);
    exchange.process.kill();
    let truth = home.truth(DAY_NUMBER);
    assert_eq!(live_trades, truth.trades);
    assert_shows(&service, &truth);
}

#[test]
fn a_killed_exchange_is_followed_again_and_ends_with_the_same_books() {
    let home = Home::new();
    let mut exchange = home.start(NOON);
    let service = home.service("exchange.json");
    let mut viewer = connect(&service);
    listed(&mut viewer);
    watch(&mut viewer);
    trade_once(&home, &exchange, 20);
    update(&mut viewer, |update| update["last"] != Value::Null);

    exchange.process.kill();
    feed(&mut viewer, "lost");
    thread::sleep(Duration::from_millis(500));
    let mut exchange = home.start(NOON);
    feed(&mut viewer, "live");
    trade_once(&home, &exchange, 20);
    thread::sleep(Duration::from_millis(300));

    let (live_trades, live_shown) = late_joiner(&service);
    exchange.process.kill();
    let truth = home.truth(DAY_NUMBER);
    assert!((40..50).contains(&truth.trades.len()));
    assert_eq!(live_trades, truth.trades);
    assert_eq!(live_shown["bids"], json!(truth.bids));
    assert_shows(&service, &truth);
}

#[test]
fn a_quiet_exchange_does_not_hang_up_on_the_service() {
    let home = Home::new();
    let exchange = home.start(NOON);
    let service = home.service("exchange.json");
    let mut viewer = connect(&service);
    listed(&mut viewer);
    watch(&mut viewer);
    let quiet = Instant::now();
    while quiet.elapsed() < Duration::from_secs(5) {
        let heard = receive(&mut viewer);
        assert_ne!(heard["type"], "feed", "{heard}");
    }
    trade_once(&home, &exchange, 1);
    update(&mut viewer, |update| update["last"] != Value::Null);
}

fn assert_nothing_is_shown(service: &Service, viewer: &mut Socket, why: &str) {
    let told = feed(viewer, "broken");
    let reason = told["reason"].as_str().unwrap();
    assert!(reason.contains(why), "{reason}");
    assert!(
        reason.contains("Restart the market data service"),
        "{reason}"
    );
    let mut late = connect(service);
    assert_eq!(receive(&mut late)["type"], "hello");
    assert_eq!(receive(&mut late)["state"], "broken");
    send(
        &mut late,
        json!({"v": 1, "type": "select", "symbol": "AAPL"}),
    );
    assert_eq!(receive(&mut late)["code"], "unknown-symbol");
}

#[test]
fn a_lost_log_is_said_and_no_book_is_shown() {
    let home = Home::new();
    let mut exchange = home.start(NOON);
    let service = home.service("exchange.json");
    let mut viewer = connect(&service);
    listed(&mut viewer);
    watch(&mut viewer);
    trade_once(&home, &exchange, 5);
    update(&mut viewer, |update| update["last"] != Value::Null);

    exchange.process.kill();
    std::fs::remove_file(home.log()).unwrap();
    let _exchange = home.start(NOON);
    assert_nothing_is_shown(&service, &mut viewer, "lost messages");
}

#[test]
fn an_earlier_trading_day_is_said_and_no_book_is_shown() {
    let home = Home::new();
    let mut exchange = home.start(NOON);
    let service = home.service("exchange.json");
    let mut viewer = connect(&service);
    listed(&mut viewer);

    exchange.process.kill();
    std::fs::remove_file(home.log()).unwrap();
    let _exchange = home.start("20270103T120000");
    assert_nothing_is_shown(&service, &mut viewer, "earlier trading day");
}

#[test]
fn the_market_carries_on_into_the_next_day_with_empty_books() {
    let home = Home::new();
    let mut exchange = home.start("20270104T235950");
    let service = home.service("exchange.json");
    let mut viewer = connect(&service);
    listed(&mut viewer);
    watch(&mut viewer);
    trade_once(&home, &exchange, 5);
    update(&mut viewer, |update| update["last"] != Value::Null);

    let told = until(&mut viewer, |value| {
        value["type"] == "feed" && value["date"] == "2027-01-05" && value["state"] == "live"
    });
    assert_eq!(told["reason"], Value::Null);
    let stock = until(&mut viewer, |value| value["type"] == "stock");
    assert_eq!(stock["symbol"], "AAPL");
    assert_eq!(stock["trades"], json!([]));
    let empty = update(&mut viewer, |update| update["seeking"] == false);
    assert_eq!(empty["bids"], json!([]), "{empty}");
    assert_eq!(empty["asks"], json!([]), "{empty}");
    assert_eq!(empty["last"], Value::Null);
    assert_eq!(empty["faults"], 0);

    trade_once(&home, &exchange, 3);
    update(&mut viewer, |update| {
        update["last"] != Value::Null && !update["samples"].as_array().unwrap().is_empty()
    });
    thread::sleep(Duration::from_millis(300));
    let (live_trades, _) = late_joiner(&service);
    exchange.process.kill();
    let truth = home.truth(DAY_NUMBER + 1);
    assert!((3..6).contains(&truth.trades.len()));
    assert_eq!(live_trades, truth.trades);
    assert_shows(&service, &truth);
}

#[test]
fn a_wrong_feed_password_is_said_without_showing_either_password() {
    let home = Home::new();
    let wrong = password();
    home.write_config("wrong.json", &wrong);
    let _exchange = home.start(NOON);
    let service = home.service("wrong.json");
    let mut viewer = connect(&service);
    let told = feed(&mut viewer, "broken");
    let told = told.to_string();
    assert!(told.contains("wrong username or password"), "{told}");
    assert!(!told.contains(&wrong) && !told.contains(&home.feed.password));
}

#[test]
fn a_viewer_who_stops_reading_holds_nobody_up_and_catches_up_later() {
    let home = Home::new();
    let mut exchange = home.start(NOON);
    let service = home.service("exchange.json");
    let mut slow = connect(&service);
    listed(&mut slow);
    trade_once(&home, &exchange, 60);
    let mut quick = connect(&service);
    listed(&mut quick);
    watch(&mut quick);

    let flooding = Instant::now();
    while flooding.elapsed() < Duration::from_secs(4) {
        send(
            &mut slow,
            json!({"v": 1, "type": "select", "symbol": "AAPL"}),
        );
        thread::sleep(Duration::from_millis(5));
    }

    let mut seller = home.trader(&exchange, SELLER);
    let sent = Instant::now();
    seller.order(12_345, 2_000_000);
    let shows_it = |update: &Value| {
        let asks = update["asks"].as_array().unwrap();
        asks.contains(&json!([2_000_000, 12_345]))
    };
    update(&mut quick, shows_it);
    assert!(
        sent.elapsed() < Duration::from_secs(1),
        "{:?}",
        sent.elapsed()
    );

    update(&mut slow, shows_it);
    exchange.process.kill();
    assert_shows(&service, &home.truth(DAY_NUMBER));
}
