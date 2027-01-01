use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use openbell_client::{Connection, Heard, Login, send};
use openbell_protocol::itch::Side;
use openbell_protocol::ouch::TimeInForce;
use openbell_protocol::soup::ClientPacket;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::exchange::{DOOR_PASSWORD, DOOR_USER, FEED_PASSWORD, FEED_USER};
use crate::harness::{Person, World, enter, eventually};

const GRAND: u64 = 1_000_000_000;
const PRICE: u64 = 1_000_000;
const ROUNDS: u64 = 5;
const CLICKS: u64 = 6;

fn program() -> &'static PathBuf {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let mut build = Command::new(env!("CARGO"));
        build.args([
            "build",
            "--package",
            "openbell-exchange",
            "--message-format",
            "json",
        ]);
        if !cfg!(debug_assertions) {
            build.arg("--release");
        }
        let output = build.stderr(Stdio::inherit()).output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|line| line["target"]["name"] == "openbell-exchange")
            .find_map(|line| line["executable"].as_str().map(PathBuf::from))
            .expect("cargo names the program it built")
    })
}

fn port_nobody_is_given() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let start = std::process::id() % 1_000 * 20;
    loop {
        let offset = start + u32::from(NEXT.fetch_add(1, Ordering::SeqCst));
        let port = u16::try_from(10_000 + offset % 20_000).unwrap();
        if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            return port;
        }
    }
}

struct RealExchange {
    folder: TempDir,
    orders: SocketAddr,
    feed: SocketAddr,
    door: SocketAddr,
    process: Option<Child>,
}

impl Drop for RealExchange {
    fn drop(&mut self) {
        self.kill();
    }
}

impl RealExchange {
    fn start(now: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let config = json!({
            "stocks": ["AAPL"],
            "accounts": [{
                "id": 1, "username": "maker", "password": "fake-maker",
                "dollars": 1_000_000, "shares": {"AAPL": 100_000},
            }],
            "feed": {"username": FEED_USER, "password": FEED_PASSWORD},
            "door": {"username": DOOR_USER, "password": DOOR_PASSWORD},
        });
        std::fs::write(folder.path().join("config.json"), config.to_string()).unwrap();
        let address = || SocketAddr::from(([127, 0, 0, 1], port_nobody_is_given()));
        let mut exchange = Self {
            folder,
            orders: address(),
            feed: address(),
            door: address(),
            process: None,
        };
        exchange.come_back(now);
        exchange
    }

    fn come_back(&mut self, now: &str) {
        let mut process = Command::new(program())
            .arg("--config")
            .arg(self.folder.path().join("config.json"))
            .arg("--logs")
            .arg(self.folder.path())
            .args(["--now", now])
            .args(["--port", &self.orders.port().to_string()])
            .args(["--feed-port", &self.feed.port().to_string()])
            .args(["--door-port", &self.door.port().to_string()])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        self.process = Some(process);
        assert!(
            output
                .lines()
                .map_while(Result::ok)
                .any(|line| line.starts_with("session ")),
            "the exchange did not start"
        );
    }

    fn kill(&mut self) {
        if let Some(mut process) = self.process.take() {
            process.kill().unwrap();
            process.wait().unwrap();
        }
    }

    fn log_in(&self, username: &str, password: &str) -> Option<Connection> {
        let login = Login {
            username: username.to_owned(),
            password: password.to_owned(),
        };
        Connection::log_in(self.orders, &login, b"", 1).ok()
    }

    fn sell(&self, number: u32, shares: u32, price: u64) {
        let mut maker = self.log_in("maker", "fake-maker").unwrap();
        order(&maker, number, Side::Sell, shares, price);
        while maker.packets.listen().unwrap() == Heard::Heartbeat {}
    }
}

fn order(connection: &Connection, number: u32, side: Side, shares: u32, price: u64) {
    let mut message = Vec::new();
    enter(number, "AAPL", side, shares, price, TimeInForce::Day).encode(&mut message);
    send(&connection.socket, &ClientPacket::UnsequencedData(&message)).unwrap();
}

async fn world(exchange: &RealExchange) -> World {
    World::with(|settings| {
        settings["door"]["address"] = json!(exchange.door);
        settings["feed"]["address"] = json!(exchange.feed);
    })
    .await
}

async fn bought_now(asha: &Person, number: u64, shares: u32) {
    let body = asha.now(number, "AAPL", "buy", shares);
    eventually("there is a price", async || asha.order(&body).await.0 < 300).await;
    assert_eq!(asha.settled(&body).await["status"], "accepted");
}

fn held(account: &Value) -> u64 {
    account["shares"]
        .as_array()
        .unwrap()
        .iter()
        .map(|holding| holding["shares"].as_u64().unwrap())
        .sum()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_and_their_bot_trade_on_the_real_exchange_and_keep_it_past_midnight() {
    let mut exchange = RealExchange::start("20270104T120000");
    let world = world(&exchange).await;
    let mut asha = world.person(1, "asha").await;
    assert_eq!(asha.portfolio().await["browser"]["cash"], GRAND);

    exchange.sell(1, 1_000, PRICE);
    bought_now(&asha, 1, 30).await;
    let waiting = asha.limit(2, "AAPL", "buy", 5, PRICE / 2);
    assert_eq!(asha.order(&waiting).await.0, 202);
    asha.settled(&waiting).await;

    let (status, made) = asha.post("/api/key", &json!({})).await;
    assert_eq!(status, 201, "{made}");
    let (username, key) = (
        made["username"].as_str().unwrap(),
        made["key"].as_str().unwrap(),
    );
    eventually("the bot can log in", async || {
        exchange.log_in(username, key).is_some()
    })
    .await;
    let bot = exchange.log_in(username, key).unwrap();
    order(&bot, 1, Side::Buy, 20, PRICE);
    asha.until_portfolio("the bot's shares", |p| {
        !p["bot"].is_null() && held(&p["bot"]) == 20
    })
    .await;

    let before = asha.portfolio().await;
    assert_eq!(held(&before["browser"]), 30);
    assert_eq!(before["browser"]["cash"], GRAND - 30 * PRICE);
    assert_eq!(before["browser"]["cash_set_aside"], 5 * PRICE / 2);
    assert_eq!(before["bot"]["cash"], GRAND - 20 * PRICE);

    exchange.kill();
    exchange.come_back("20270104T235957.500");
    asha.until_portfolio("the same after a kill", |p| *p == before)
        .await;

    let old_day = asha.day.clone();
    eventually("the new day", async || {
        asha.me().await["day"] != old_day.as_str()
    })
    .await;
    asha.ready().await;
    assert_eq!(asha.day, "OB20270105");
    let after = asha
        .until_portfolio("both accounts", |p| !p["bot"].is_null())
        .await;
    for (whose, shares) in [("browser", 30), ("bot", 20)] {
        assert_eq!(after[whose]["cash"], GRAND - shares * PRICE);
        assert_eq!(held(&after[whose]), shares);
        assert_eq!(after[whose]["cash_set_aside"], 0);
        assert_eq!(after[whose]["orders"], json!([]));
    }
    let (status, answer) = asha.order(&waiting).await;
    assert_eq!((status, &answer["error"]), (409, &json!("old_day")));

    eventually("the key still works", async || {
        exchange.log_in(username, key).is_some()
    })
    .await;
    exchange.sell(1, 1_000, PRICE);
    bought_now(&asha, 3, 10).await;
    asha.until_portfolio("shares from both days", |p| held(&p["browser"]) == 40)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_click_trades_once_while_the_real_exchange_is_killed() {
    let mut exchange = RealExchange::start("20270104T120000");
    let world = world(&exchange).await;
    let asha = world.person(1, "asha").await;
    exchange.sell(1, 1_000, PRICE);

    for round in 0..ROUNDS {
        let clicks: Vec<Value> = (1..=CLICKS)
            .map(|number| asha.limit(round * CLICKS + number, "AAPL", "buy", 1, PRICE))
            .collect();
        let sending: Vec<_> = clicks
            .iter()
            .map(|body| {
                let (asha, body) = (asha.clone(), body.clone());
                tokio::spawn(async move { asha.order(&body).await })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(round * 4)).await;
        exchange.kill();
        for sent in sending {
            sent.await.unwrap();
        }
        exchange.come_back("20270104T120000");
        for body in &clicks {
            assert_eq!(asha.settled(body).await["status"], "accepted");
        }
    }
    let bought = ROUNDS * CLICKS;
    let portfolio = asha
        .until_portfolio("every share", |p| held(&p["browser"]) >= bought)
        .await;
    assert_eq!(held(&portfolio["browser"]), bought);
    assert_eq!(portfolio["browser"]["cash"], GRAND - bought * PRICE);
    let again = asha.limit(1, "AAPL", "buy", 1, PRICE);
    assert_eq!(asha.settled(&again).await["status"], "accepted");
    assert_eq!(held(&asha.portfolio().await["browser"]), bought);
}
