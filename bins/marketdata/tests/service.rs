mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::{FOUR, MILLI, SECOND, add, directory, execute, execute_at, framed, hidden};
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

const OPEN: u64 = FOUR / MILLI;

struct Service {
    process: Child,
    url: String,
}

impl Drop for Service {
    fn drop(&mut self) {
        let _gone = self.process.kill();
        let _status = self.process.wait();
    }
}

fn recording(name: &str, messages: &[Vec<u8>]) -> PathBuf {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&framed(messages)).unwrap();
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, gz.finish().unwrap()).unwrap();
    path
}

fn start(path: &Path, more: &[&str]) -> Service {
    let process = Command::new(env!("CARGO_BIN_EXE_openbell-marketdata"))
        .arg(path)
        .args(["--port", "0"])
        .args(more)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut service = Service {
        process,
        url: String::new(),
    };
    let mut line = String::new();
    BufReader::new(service.process.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    line.trim()
        .strip_prefix("listening on ")
        .unwrap_or_else(|| panic!("no address in {line:?}"))
        .clone_into(&mut service.url);
    assert!(
        service.url.starts_with("ws://127.0.0.1:"),
        "{}",
        service.url
    );
    service
}

type Socket = WebSocket<TcpStream>;

fn connect_from(service: &Service, origin: Option<&str>) -> Result<Socket, String> {
    let mut request = service.url.as_str().into_client_request().unwrap();
    if let Some(origin) = origin {
        request
            .headers_mut()
            .insert("origin", origin.parse().unwrap());
    }
    let address = service
        .url
        .trim_start_matches("ws://")
        .trim_end_matches("/ws");
    let stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    tungstenite::client(request, stream)
        .map(|(socket, _)| socket)
        .map_err(|error| error.to_string())
}

fn connect(service: &Service) -> Socket {
    connect_from(service, Some("http://localhost:5173")).unwrap()
}

fn send(socket: &mut Socket, command: Value) {
    socket.send(Message::text(command.to_string())).unwrap();
}

fn receive(socket: &mut Socket) -> Value {
    loop {
        if let Message::Text(text) = socket.read().unwrap() {
            let value: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(value["v"], 1);
            return value;
        }
    }
}

fn until(socket: &mut Socket, mut wanted: impl FnMut(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let value = receive(socket);
        if wanted(&value) {
            return value;
        }
    }
    panic!("the message never came");
}

fn update(socket: &mut Socket, mut wanted: impl FnMut(&Value) -> bool) -> Value {
    until(socket, |value| value["type"] == "update" && wanted(value))
}

fn time(update: &Value) -> u64 {
    update["time"].as_u64().unwrap()
}

fn silent_for(socket: &mut Socket, quiet: Duration) -> bool {
    socket.get_ref().set_read_timeout(Some(quiet)).unwrap();
    let silent = socket.read().is_err();
    socket
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    silent
}

fn day() -> Vec<Vec<u8>> {
    vec![
        directory(1, SECOND, "AAPL"),
        add(1, FOUR, 1, b'B', 100, 1_999_900),
        add(1, FOUR, 2, b'S', 300, 2_000_100),
        execute(1, FOUR + 2 * SECOND, 1, 40),
        execute_at(1, FOUR + 40 * SECOND, 2, 5, 2_000_050, b'Y'),
        hidden(1, FOUR + 50 * SECOND, 7, 2_000_000),
        add(1, FOUR + 60 * SECOND, 3, b'B', 10, 1_999_800),
    ]
}

#[test]
fn plays_a_recording_with_pause_speed_restart_and_an_end() {
    let service = start(&recording("07302019-day.gz", &day()), &[]);
    let mut socket = connect(&service);

    assert_eq!(
        receive(&mut socket),
        json!({"v": 1, "type": "hello", "date": "2019-07-30"})
    );
    assert_eq!(
        until(&mut socket, |v| v["type"] == "instruments")["symbols"],
        json!(["AAPL"])
    );

    send(
        &mut socket,
        json!({"v": 1, "type": "select", "symbol": "AAPL"}),
    );
    let stock = until(&mut socket, |v| v["type"] == "stock");
    assert_eq!(stock["symbol"], "AAPL");
    let first = update(&mut socket, |v| v["symbol"] == "AAPL");
    assert_eq!(first["bids"], json!([[1_999_900, 100]]));
    assert_eq!(first["asks"], json!([[2_000_100, 300]]));

    let traded = update(&mut socket, |v| !v["trades"].as_array().unwrap().is_empty());
    assert_eq!(traded["trades"][0]["price"], 1_999_900);
    assert_eq!(traded["trades"][0]["shares"], 40);
    assert_eq!(traded["trades"][0]["taker"], "sell");
    assert_eq!(traded["bids"], json!([[1_999_900, 60]]));
    assert!(time(&traded) >= OPEN + 2_000);

    send(
        &mut socket,
        json!({"v": 1, "type": "pause", "paused": true}),
    );
    let paused = update(&mut socket, |v| v["paused"] == true);
    assert!(silent_for(&mut socket, Duration::from_millis(200)));

    send(
        &mut socket,
        json!({"v": 1, "type": "pause", "paused": false}),
    );
    let began = Instant::now();
    let slow = update(&mut socket, |v| time(v) >= time(&paused) + 200);
    assert!(began.elapsed() >= Duration::from_millis(150));
    assert_eq!(slow["speed"], 1);

    send(&mut socket, json!({"v": 1, "type": "speed", "speed": 100}));
    let fast = update(&mut socket, |v| v["speed"] == 100);
    let began = Instant::now();
    update(&mut socket, |v| time(v) >= time(&fast) + 10_000);
    assert!(began.elapsed() < Duration::from_secs(5));

    let mut later = Vec::new();
    let ended = update(&mut socket, |v| {
        later.extend(v["trades"].as_array().unwrap().clone());
        !v["ended"].is_null()
    });
    assert_eq!(later.len(), 2, "{later:?}");
    assert_eq!(later[0]["taker"], "buy");
    assert_eq!(later[1]["taker"], Value::Null);
    assert_eq!(ended["ended"], "complete");
    assert_eq!(time(&ended), OPEN + 60_000);

    send(&mut socket, json!({"v": 1, "type": "restart"}));
    let again = update(&mut socket, |v| {
        v["ended"].is_null() && v["seeking"] == false
    });
    assert!(time(&again) < OPEN + 10_000);
    assert_eq!(again["symbol"], "AAPL");

    send(&mut socket, json!({"v": 1, "type": "sell"}));
    assert_eq!(
        until(&mut socket, |v| v["type"] == "error")["code"],
        "bad-message"
    );
    socket.send(Message::binary(vec![1, 2, 3])).unwrap();
    assert_eq!(
        until(&mut socket, |v| v["type"] == "error")["code"],
        "bad-message"
    );
}

#[test]
fn sends_no_more_than_about_sixty_updates_a_second() {
    let mut messages = vec![directory(1, SECOND, "AAPL")];
    messages.push(add(1, FOUR, 1, b'B', 100, 500));
    messages.push(add(1, FOUR + 600 * SECOND, 2, b'B', 100, 500));
    let service = start(&recording("steady.gz", &messages), &[]);
    let mut socket = connect(&service);
    update(&mut socket, |v| v["seeking"] == false);

    let began = Instant::now();
    let mut received = 0;
    while began.elapsed() < Duration::from_millis(500) {
        send(&mut socket, json!({"v": 1, "type": "speed", "speed": 1}));
        send(&mut socket, json!({"v": 1, "type": "speed", "speed": 1}));
        receive(&mut socket);
        received += 1;
    }
    assert!((10..=36).contains(&received), "{received}");
}

#[test]
fn starts_at_the_time_asked_for() {
    let service = start(&recording("from.gz", &day()), &["--from", "04:00:30"]);
    let mut socket = connect(&service);
    let first = update(&mut socket, |v| v["seeking"] == false);
    assert!((OPEN + 30_000..OPEN + 31_000).contains(&time(&first)));
}

#[test]
fn says_when_the_file_is_cut_off() {
    let path = recording("cut.gz", &day());
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.truncate(bytes.len() - 6);
    std::fs::write(&path, bytes).unwrap();
    let service = start(&path, &["--from", "23:00"]);
    let mut socket = connect(&service);

    assert_eq!(
        update(&mut socket, |v| !v["ended"].is_null())["ended"],
        "cut-off"
    );
}

#[test]
fn refuses_other_origins_and_more_than_four_viewers() {
    let service = start(&recording("guarded.gz", &day()), &[]);

    for origin in [None, Some("http://example.com"), Some("null")] {
        let refused = connect_from(&service, origin).unwrap_err();
        assert!(refused.contains("403"), "{refused}");
    }

    let mut viewers: Vec<Socket> = (0..4).map(|_| connect(&service)).collect();
    for viewer in &mut viewers {
        assert_eq!(receive(viewer)["type"], "hello");
    }
    let mut fifth = connect(&service);
    assert_eq!(receive(&mut fifth)["code"], "busy");

    drop(viewers.pop());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if receive(&mut connect(&service))["type"] == "hello" {
            break;
        }
        assert!(Instant::now() < deadline, "the place was never freed");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_message_that_is_far_too_long_closes_only_that_connection() {
    let service = start(&recording("long.gz", &day()), &[]);
    let mut greedy = connect(&service);
    greedy.send(Message::text("x".repeat(100_000))).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while greedy.read().is_ok() {
        assert!(Instant::now() < deadline, "the connection stayed open");
    }

    assert_eq!(receive(&mut connect(&service))["type"], "hello");
}

#[test]
fn fails_cleanly_without_a_readable_recording() {
    let not_gzip = Path::new(env!("CARGO_TARGET_TMPDIR")).join("plain.gz");
    std::fs::write(&not_gzip, b"plain text").unwrap();
    for (arguments, code, shown) in [
        (vec!["no-such-file.gz"], 1, "no-such-file.gz"),
        (vec![not_gzip.to_str().unwrap()], 1, "plain.gz"),
        (vec![], 2, "usage"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_openbell-marketdata"))
            .args(&arguments)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{arguments:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(shown),
            "{arguments:?}"
        );
    }
}
