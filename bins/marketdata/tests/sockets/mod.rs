use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

const PATIENCE: Duration = Duration::from_secs(30);

pub(crate) struct Service {
    process: Child,
    pub(crate) url: String,
}

impl Drop for Service {
    fn drop(&mut self) {
        let _gone = self.process.kill();
        let _status = self.process.wait();
    }
}

pub(crate) fn service(arguments: &[&str]) -> Service {
    let process = Command::new(env!("CARGO_BIN_EXE_openbell-marketdata"))
        .args(arguments)
        .args(["--port", "0"])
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

pub(crate) type Socket = WebSocket<TcpStream>;

pub(crate) fn connect_from(service: &Service, origin: Option<&str>) -> Result<Socket, String> {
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
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    tungstenite::client(request, stream)
        .map(|(socket, _)| socket)
        .map_err(|error| error.to_string())
}

pub(crate) fn connect(service: &Service) -> Socket {
    connect_from(service, Some("http://localhost:5173")).unwrap()
}

pub(crate) fn send(socket: &mut Socket, command: Value) {
    socket.send(Message::text(command.to_string())).unwrap();
}

pub(crate) fn receive(socket: &mut Socket) -> Value {
    loop {
        if let Message::Text(text) = socket.read().unwrap() {
            let value: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(value["v"], 1);
            return value;
        }
    }
}

pub(crate) fn until(socket: &mut Socket, mut wanted: impl FnMut(&Value) -> bool) -> Value {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        let value = receive(socket);
        if wanted(&value) {
            return value;
        }
    }
    panic!("the message never came");
}

pub(crate) fn update(socket: &mut Socket, mut wanted: impl FnMut(&Value) -> bool) -> Value {
    until(socket, |value| value["type"] == "update" && wanted(value))
}
