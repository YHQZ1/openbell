mod programs;

use std::collections::HashMap;
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use openbell_client::{Connection, Heard, Login, send};
use openbell_marketdata::{Live, feed_login, serve_live};
use openbell_protocol::itch::{self, Side, Symbol};
use openbell_protocol::ouch::{CancelOrder, ClOrdId, EnterOrder, Inbound, TimeInForce};
use openbell_protocol::soup::ClientPacket;
use openbell_replay::Market;
use programs::{Running, build, free_port, start_exchange};
use serde_json::{Value, json};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

const DEFAULT_COUNTS: &str = "1,16,64,256,512,1024,2048";
const MEASURED: usize = 16;
const VIEWERS_PER_THREAD: usize = 8;
const WARM_UP: Duration = Duration::from_secs(3);
const MEASURE_FOR: Duration = Duration::from_secs(10);
const BETWEEN_CHANGES: Duration = Duration::from_millis(2);
const SYMBOLS: [&str; 5] = ["BRASSOWL", "NIMBOWL", "QUILLFOX", "TIDEMINT", "VELTRAQ"];

type Trade = (String, u64, u32, u32);
type Arrivals = Arc<Mutex<HashMap<Trade, Instant>>>;

#[derive(Default)]
struct Seen {
    trades: Vec<(Trade, Instant)>,
    updates: u64,
}

fn watch_feed(address: SocketAddr, config: &Path, arrivals: &Arrivals) {
    let login = feed_login(config).unwrap();
    let mut connection = Connection::log_in(address, &login, b"", 1).unwrap();
    let arrivals = Arc::clone(arrivals);
    thread::spawn(move || {
        let mut market = Market::default();
        let mut beat = Instant::now();
        while let Ok(heard) = connection.packets.listen() {
            if let Heard::Message(bytes) = heard {
                let message = itch::parse(&bytes).unwrap();
                if let Some(trade) = market.apply(&message) {
                    let symbol = market.symbol(message.locate).unwrap().to_string();
                    let key = (
                        symbol,
                        message.timestamp / 1_000_000,
                        trade.price.0,
                        trade.shares,
                    );
                    arrivals.lock().unwrap().insert(key, Instant::now());
                }
            }
            if beat.elapsed() > Duration::from_secs(1) {
                beat = Instant::now();
                send(&connection.socket, &ClientPacket::Heartbeat).unwrap();
            }
        }
    });
}

fn add_account(config: &Path) -> Login {
    let mut text: Value = serde_json::from_str(&std::fs::read_to_string(config).unwrap()).unwrap();
    let login = Login {
        username: "busy".into(),
        password: text["accounts"][0]["password"].as_str().unwrap().into(),
    };
    let account = json!({"id": 100, "username": login.username, "password": login.password,
        "dollars": 1_000_000, "shares": {}});
    text["accounts"].as_array_mut().unwrap().push(account);
    std::fs::write(config, text.to_string()).unwrap();
    login
}

fn keep_changing(orders: SocketAddr, login: &Login) {
    let mut connection = Connection::log_in(orders, login, b"", 1).unwrap();
    let socket = connection.socket.try_clone().unwrap();
    thread::spawn(move || while connection.packets.listen().is_ok() {});
    thread::spawn(move || {
        for number in 1.. {
            let symbol = format!("{:<8}", SYMBOLS[number as usize % SYMBOLS.len()]);
            let enter = Inbound::Enter(EnterOrder {
                user_ref: number,
                side: Side::Buy,
                quantity: 1,
                symbol: Symbol(symbol.as_bytes().try_into().unwrap()),
                price: 100,
                time_in_force: TimeInForce::Day,
                cl_ord_id: ClOrdId([b' '; 14]),
            });
            let cancel = Inbound::Cancel(CancelOrder {
                user_ref: number,
                quantity: 0,
            });
            for request in [enter, cancel] {
                let mut message = Vec::new();
                request.encode(&mut message);
                if send(&socket, &ClientPacket::UnsequencedData(&message)).is_err() {
                    return;
                }
                thread::sleep(BETWEEN_CHANGES);
            }
        }
    });
}

fn viewer(port: u16, symbol: &str) -> WebSocket<TcpStream> {
    let mut request = format!("ws://127.0.0.1:{port}/ws")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("origin", "http://localhost".parse().unwrap());
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let (mut socket, _) = tungstenite::client(request, stream).unwrap();
    loop {
        let heard = socket.read().unwrap();
        if heard.to_text().unwrap().contains(r#""type":"instruments""#) {
            break;
        }
    }
    let select = json!({"v": 1, "type": "select", "symbol": symbol});
    socket.send(Message::text(select.to_string())).unwrap();
    socket
}

fn record(text: &str, seen: &mut Seen) {
    let now = Instant::now();
    let value: Value = serde_json::from_str(text).unwrap();
    if value["type"] != "update" {
        return;
    }
    seen.updates += 1;
    let Some(symbol) = value["symbol"].as_str() else {
        return;
    };
    for trade in value["trades"].as_array().unwrap() {
        let number = |field: &str| trade[field].as_u64().unwrap();
        let key = (
            symbol.to_owned(),
            number("time"),
            u32::try_from(number("price")).unwrap(),
            u32::try_from(number("shares")).unwrap(),
        );
        seen.trades.push((key, now));
    }
}

fn percentile(sorted: &[Duration], of_a_thousand: usize) -> Duration {
    sorted[(sorted.len() - 1) * of_a_thousand / 1_000]
}

fn measure(count: usize, port: u16, arrivals: &Arrivals) -> String {
    let stop = Arc::new(AtomicBool::new(false));
    let measuring = Arc::new(AtomicBool::new(false));
    let messages = Arc::new(AtomicU64::new(0));
    let every = (count / MEASURED).max(1);
    let (timed, others): (Vec<usize>, Vec<usize>) =
        (0..count).partition(|number| number % every == 0);
    let groups = timed.chunks(1).map(|group| (group, true)).chain(
        others
            .chunks(VIEWERS_PER_THREAD)
            .map(|group| (group, false)),
    );
    let viewers: Vec<_> = groups
        .map(|(group, timed)| {
            let mut sockets: Vec<_> = group
                .iter()
                .map(|number| viewer(port, SYMBOLS[number % SYMBOLS.len()]))
                .collect();
            let (stop, measuring) = (Arc::clone(&stop), Arc::clone(&measuring));
            let messages = Arc::clone(&messages);
            thread::Builder::new()
                .stack_size(128 * 1024)
                .spawn(move || {
                    let mut seen = Seen::default();
                    while !stop.load(Ordering::Relaxed) {
                        for socket in &mut sockets {
                            let heard = socket.read().unwrap();
                            if measuring.load(Ordering::Relaxed) {
                                messages.fetch_add(1, Ordering::Relaxed);
                                if timed && let Message::Text(text) = heard {
                                    record(&text, &mut seen);
                                }
                            }
                        }
                    }
                    (seen, timed)
                })
                .unwrap()
        })
        .collect();
    thread::sleep(WARM_UP);
    measuring.store(true, Ordering::Relaxed);
    thread::sleep(MEASURE_FOR);
    measuring.store(false, Ordering::Relaxed);
    stop.store(true, Ordering::Relaxed);

    let mut delays = Vec::new();
    let (mut updates, mut sampled_viewers) = (0, 0);
    for viewer in viewers {
        let (seen, sampled) = viewer.join().unwrap();
        if sampled {
            sampled_viewers += 1;
            updates += seen.updates;
        }
        let arrivals = arrivals.lock().unwrap();
        for (trade, at) in seen.trades {
            if let Some(published) = arrivals.get(&trade) {
                delays.push(at.saturating_duration_since(*published));
            }
        }
    }
    delays.sort_unstable();
    let seconds = MEASURE_FOR.as_secs();
    format!(
        "| {count} | {} | {} | {:.1} | {:.1} | {:.1} | {} |",
        updates / sampled_viewers / seconds,
        messages.load(Ordering::Relaxed) / seconds,
        percentile(&delays, 500).as_secs_f64() * 1e3,
        percentile(&delays, 990).as_secs_f64() * 1e3,
        percentile(&delays, 1_000).as_secs_f64() * 1e3,
        delays.len(),
    )
}

#[test]
#[ignore = "a measurement, run by hand: see docs/benchmarks.md"]
fn how_long_a_change_takes_and_how_many_viewers_can_watch() {
    let counts = std::env::var("OPENBELL_VIEWERS").unwrap_or_else(|_| DEFAULT_COUNTS.into());
    let exchange_program = build("openbell-exchange");
    let bots_program = build("openbell-bots");
    let folder = tempfile::tempdir().unwrap();
    let market = concat!(env!("CARGO_MANIFEST_DIR"), "/../bots/market.json");
    let config = folder.path().join("exchange.json");
    let ports = [free_port(), free_port()].map(|port| port.to_string());
    let prepared = Command::new(&bots_program)
        .args(["prepare", "--market", market, "--config"])
        .arg(&config)
        .status()
        .unwrap();
    assert!(prepared.success());
    let busy = std::env::var_os("OPENBELL_BUSY").map(|_| add_account(&config));
    let mut exchange = Command::new(exchange_program);
    exchange
        .arg("--config")
        .arg(&config)
        .arg("--logs")
        .arg(folder.path())
        .args([
            "--port",
            &ports[0],
            "--feed-port",
            &ports[1],
            "--door-port",
            "0",
        ]);
    let _exchange = start_exchange(exchange);
    let _bots = Running(
        Command::new(bots_program)
            .args(["run", "--market", market, "--report", "0", "--config"])
            .arg(&config)
            .args(["--orders", &format!("127.0.0.1:{}", ports[0])])
            .args(["--feed", &format!("127.0.0.1:{}", ports[1])])
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );

    if let Some(login) = &busy {
        keep_changing(format!("127.0.0.1:{}", ports[0]).parse().unwrap(), login);
    }

    let feed: SocketAddr = format!("127.0.0.1:{}", ports[1]).parse().unwrap();
    let arrivals = Arrivals::default();
    watch_feed(feed, &config, &arrivals);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let live = Live::follow(feed, feed_login(&config).unwrap());
    runtime.spawn(serve_live(listener, live, 100_000));

    let mut out = std::io::stdout();
    writeln!(
        out,
        "| viewers | updates/s each | messages/s in all | median ms | p99 ms | worst ms | trades timed |"
    )
    .unwrap();
    for count in counts.split(',') {
        let row = measure(count.parse().unwrap(), port, &arrivals);
        writeln!(out, "{row}").unwrap();
        out.flush().unwrap();
        thread::sleep(Duration::from_secs(1));
    }
}
