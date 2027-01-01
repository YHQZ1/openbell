use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use flate2::bufread::MultiGzDecoder;
use openbell_protocol::frame::FrameReader;
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

use crate::viewer::{Start, Viewer};
use crate::wire::{Command, ErrorCode, Outgoing, Rejected, encode, parse_command};

pub const MAX_VIEWERS: usize = 4;

const TICK: Duration = Duration::from_micros(16_667);
const LARGEST_COMMAND: usize = 4_096;
const WAITING_COMMANDS: usize = 64;

pub struct Settings {
    pub path: PathBuf,
    pub start: Start,
    pub date: Option<String>,
    pub viewers: usize,
}

struct Shared {
    settings: Settings,
    free: Arc<Semaphore>,
}

type Incoming = Result<Command, Rejected>;

pub async fn serve(listener: TcpListener, settings: Settings) -> io::Result<()> {
    let free = Arc::new(Semaphore::new(settings.viewers));
    let shared = Arc::new(Shared { settings, free });
    let router = Router::new().route("/ws", get(upgrade)).with_state(shared);
    axum::serve(listener, router).await
}

#[must_use]
pub fn local_origin(origin: &str) -> bool {
    let Some(address) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    let (host, port) = address
        .split_once(':')
        .map_or((address, None), |(host, port)| (host, Some(port)));
    matches!(host, "localhost" | "127.0.0.1") && port.is_none_or(|port| port.parse::<u16>().is_ok())
}

async fn upgrade(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    socket: WebSocketUpgrade,
) -> Response {
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    if !origin.is_some_and(local_origin) {
        return StatusCode::FORBIDDEN.into_response();
    }
    socket
        .max_message_size(LARGEST_COMMAND)
        .on_upgrade(move |socket| async move {
            match shared.free.clone().try_acquire_owned() {
                Ok(place) => watch(socket, &shared.settings, place).await,
                Err(_) => turn_away(socket).await,
            }
        })
}

async fn turn_away(mut socket: WebSocket) {
    let busy = encode(&Outgoing::Error {
        code: ErrorCode::Busy,
        message: "too many viewers are connected",
    });
    if socket.send(Message::Text(busy.into())).await.is_ok() {
        let _closed = socket.send(Message::Close(None)).await;
    }
}

async fn watch(mut socket: WebSocket, settings: &Settings, place: OwnedSemaphorePermit) {
    let (commands, incoming) = sync_channel(WAITING_COMMANDS);
    let (outgoing, mut messages) = mpsc::channel(1);
    let path = settings.path.clone();
    let start = settings.start;
    let date = settings.date.clone();
    thread::spawn(move || {
        replay(
            Viewer::new(move || open(&path), start, date),
            &incoming,
            &outgoing,
        );
        drop(place);
    });

    loop {
        tokio::select! {
            message = messages.recv() => {
                let Some(text) = message else { break };
                if socket.send(Message::Text(String::into(text))).await.is_err() {
                    break;
                }
            }
            received = socket.recv() => {
                let command = match received {
                    Some(Ok(Message::Text(text))) => parse_command(&text),
                    Some(Ok(Message::Binary(_))) => Err(Rejected("send text, not binary")),
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                };
                if !pass_on(&commands, command) {
                    break;
                }
            }
        }
    }
}

fn pass_on(commands: &SyncSender<Incoming>, command: Incoming) -> bool {
    commands.try_send(command).is_ok()
}

fn open(path: &Path) -> io::Result<impl Read + use<>> {
    let gz = MultiGzDecoder::new(BufReader::with_capacity(1 << 20, File::open(path)?));
    Ok(BufReader::with_capacity(1 << 20, gz))
}

pub fn check(path: &Path) -> io::Result<()> {
    FrameReader::new(open(path)?).next_frame()?;
    Ok(())
}

fn replay<O, R>(
    mut viewer: Viewer<O, R>,
    commands: &Receiver<Incoming>,
    outgoing: &mpsc::Sender<String>,
) where
    O: FnMut() -> io::Result<R>,
    R: Read,
{
    let mut ticked = Instant::now();
    let mut sent = ticked;
    while !outgoing.is_closed() {
        let wait = if viewer.seeking() {
            Duration::ZERO
        } else {
            TICK.saturating_sub(ticked.elapsed())
        };
        match commands.recv_timeout(wait) {
            Ok(command) => {
                viewer.handle(command);
                if !viewer.seeking() && ticked.elapsed() < TICK {
                    continue;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let now = Instant::now();
        viewer.tick(now - ticked);
        ticked = now;
        if sent.elapsed() >= TICK
            && let Ok(room) = outgoing.try_reserve()
            && let Some(message) = viewer.next_message()
        {
            room.send(encode(&message));
            sent = Instant::now();
        }
    }
}
