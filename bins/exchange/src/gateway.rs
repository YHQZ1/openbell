use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use openbell_engine::{Account, Command};
use openbell_protocol::soup::{ClientPacket, PacketReader, RejectCode, ServerPacket};

use crate::config::Config;
use crate::market::Streams;
use crate::stream::{Stream, Taken};
use crate::translate;

const MOST_LOGGING_IN: usize = 32;
const MOST_PER_ACCOUNT: usize = 4;
const MOST_FEED_READERS: usize = 16;
const LONGEST_PACKET: u16 = 1_024;
const READ_AT_ONCE: usize = 4_096;
const HEARTBEAT: Duration = Duration::from_secs(1);
const AFTER_A_FAILED_ACCEPT: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
pub(crate) enum Port {
    Orders,
    Feed,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Who {
    Account(Account),
    Feed,
}

impl Who {
    fn most_connections(self) -> usize {
        match self {
            Self::Account(_) => MOST_PER_ACCOUNT,
            Self::Feed => MOST_FEED_READERS,
        }
    }
}

pub(crate) struct Gateway {
    config: Config,
    session: String,
    streams: Arc<Streams>,
    commands: SyncSender<Command>,
    logging_in: Mutex<VecDeque<(u64, TcpStream)>>,
    connected: Mutex<BTreeMap<Who, usize>>,
    connections: AtomicU64,
}

struct Place<'a> {
    gateway: &'a Gateway,
    who: Who,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        if let Some(count) = lock(&self.gateway.connected).get_mut(&self.who) {
            *count -= 1;
        }
    }
}

struct Packets {
    socket: TcpStream,
    reader: PacketReader,
    buffer: [u8; READ_AT_ONCE],
    packet: [u8; LONGEST_PACKET as usize],
    start: usize,
    end: usize,
}

impl Packets {
    fn next(&mut self, deadline: Instant) -> Option<&[u8]> {
        loop {
            let mut input = &self.buffer[self.start..self.end];
            let packet = self.reader.read(&mut input).ok()?;
            let length = packet.map(<[u8]>::len);
            self.start = self.end - input.len();
            if let Some(length) = length {
                self.packet[..length].copy_from_slice(packet?);
                return Some(&self.packet[..length]);
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            self.socket
                .set_read_timeout(Some(left.max(Duration::from_millis(1))))
                .ok()?;
            match self.socket.read(&mut self.buffer) {
                Ok(0) => return None,
                Ok(read) => (self.start, self.end) = (0, read),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
    }
}

impl Gateway {
    pub(crate) fn new(
        config: Config,
        session: String,
        streams: Arc<Streams>,
        commands: SyncSender<Command>,
    ) -> Self {
        Self {
            config,
            session,
            streams,
            commands,
            logging_in: Mutex::default(),
            connected: Mutex::default(),
            connections: AtomicU64::new(0),
        }
    }

    pub(crate) fn accept(self: Arc<Self>, listener: &TcpListener, port: Port) {
        for socket in listener.incoming() {
            let Ok(socket) = socket else {
                thread::sleep(AFTER_A_FAILED_ACCEPT);
                continue;
            };
            let Ok(number) = self.wait_for_login(&socket) else {
                continue;
            };
            let gateway = Arc::clone(&self);
            let spawned = thread::Builder::new().spawn(move || {
                gateway.serve(socket, port, number);
                gateway.stop_waiting(number);
            });
            if spawned.is_err() {
                self.stop_waiting(number);
            }
        }
    }

    fn wait_for_login(&self, socket: &TcpStream) -> io::Result<u64> {
        let number = self.connections.fetch_add(1, Ordering::SeqCst);
        let clone = socket.try_clone()?;
        let mut logging_in = lock(&self.logging_in);
        if logging_in.len() >= MOST_LOGGING_IN
            && let Some((_, oldest)) = logging_in.pop_front()
        {
            let _closed = oldest.shutdown(Shutdown::Both);
        }
        logging_in.push_back((number, clone));
        Ok(number)
    }

    fn stop_waiting(&self, number: u64) {
        lock(&self.logging_in).retain(|&(other, _)| other != number);
    }

    fn serve(&self, socket: TcpStream, port: Port, number: u64) {
        let Ok(reading) = socket.try_clone() else {
            return;
        };
        let configured = socket
            .set_nodelay(true)
            .and_then(|()| socket.set_write_timeout(Some(self.config.idle_timeout)));
        if configured.is_err() {
            return;
        }
        let mut packets = Packets {
            socket: reading,
            reader: PacketReader::new(LONGEST_PACKET),
            buffer: [0; READ_AT_ONCE],
            packet: [0; LONGEST_PACKET as usize],
            start: 0,
            end: 0,
        };
        let Some((who, from)) = self.log_in(&mut packets, &socket, port) else {
            let _closed = socket.shutdown(Shutdown::Both);
            return;
        };
        self.stop_waiting(number);
        let Some(_place) = self.take_place(who) else {
            reject(&socket, RejectCode::SessionNotAvailable);
            return;
        };
        let stream = match who {
            Who::Account(account) => &self.streams.replies[&account],
            Who::Feed => &self.streams.feed,
        };
        let next = stream.next_number();
        let from = match from {
            0 => (next - 1).max(1),
            wanted => wanted.min(next),
        };
        let accepted = ServerPacket::LoginAccepted {
            session: self.session.as_bytes(),
            sequence: from,
        };
        if send(&socket, &accepted).is_err() {
            return;
        }
        let gone = AtomicBool::new(false);
        thread::scope(|scope| {
            let writer =
                thread::Builder::new().spawn_scoped(scope, || write(&socket, stream, from, &gone));
            if writer.is_ok() {
                self.read(&mut packets, who);
            }
            gone.store(true, Ordering::SeqCst);
            let _closed = socket.shutdown(Shutdown::Both);
            stream.announce();
        });
    }

    fn log_in(&self, packets: &mut Packets, socket: &TcpStream, port: Port) -> Option<(Who, u64)> {
        let deadline = Instant::now() + self.config.login_timeout;
        loop {
            match ClientPacket::decode(packets.next(deadline)?).ok()? {
                ClientPacket::Debug(_) => {}
                ClientPacket::LoginRequest {
                    username,
                    password,
                    session,
                    sequence,
                } => {
                    let who = match port {
                        Port::Orders => self
                            .config
                            .accounts
                            .iter()
                            .find(|(_, known)| known.matches(username, password))
                            .map(|&(account, _)| Who::Account(account)),
                        Port::Feed => self
                            .config
                            .feed
                            .matches(username, password)
                            .then_some(Who::Feed),
                    };
                    let Some(who) = who else {
                        reject(socket, RejectCode::NotAuthorized);
                        return None;
                    };
                    if !session.is_empty() && session != self.session.as_bytes() {
                        reject(socket, RejectCode::SessionNotAvailable);
                        return None;
                    }
                    return Some((who, sequence));
                }
                _ => return None,
            }
        }
    }

    fn take_place(&self, who: Who) -> Option<Place<'_>> {
        let mut connected = lock(&self.connected);
        let count = connected.entry(who).or_default();
        if *count >= who.most_connections() {
            return None;
        }
        *count += 1;
        Some(Place { gateway: self, who })
    }

    fn read(&self, packets: &mut Packets, who: Who) {
        loop {
            let deadline = Instant::now() + self.config.idle_timeout;
            let Some(packet) = packets.next(deadline) else {
                return;
            };
            match (ClientPacket::decode(packet), who) {
                (Ok(ClientPacket::Debug(_) | ClientPacket::Heartbeat), _) => {}
                (Ok(ClientPacket::UnsequencedData(message)), Who::Account(account)) => {
                    match translate::command(account, message) {
                        Ok(Some(command)) => {
                            if self.commands.send(command).is_err() {
                                return;
                            }
                        }
                        Ok(None) => {}
                        Err(_) => return,
                    }
                }
                _ => return,
            }
        }
    }
}

fn write(socket: &TcpStream, stream: &Stream, mut next: u64, gone: &AtomicBool) {
    let mut bytes = Vec::new();
    let mut heartbeat = Vec::new();
    ServerPacket::Heartbeat
        .encode(&mut heartbeat)
        .expect("a heartbeat always fits");
    loop {
        let sent = match stream.take(next, gone, HEARTBEAT, &mut bytes) {
            Taken::Messages(count) => {
                next += count;
                (&*socket).write_all(&bytes)
            }
            Taken::Nothing => (&*socket).write_all(&heartbeat),
            Taken::Stop => break,
        };
        if sent.is_err() {
            break;
        }
    }
    let _closed = socket.shutdown(Shutdown::Both);
}

fn send(mut socket: &TcpStream, packet: &ServerPacket<'_>) -> io::Result<()> {
    let mut bytes = Vec::new();
    packet.encode(&mut bytes).map_err(io::Error::other)?;
    socket.write_all(&bytes)
}

fn reject(socket: &TcpStream, code: RejectCode) {
    let _sent = send(socket, &ServerPacket::LoginRejected(code));
    let _closed = socket.shutdown(Shutdown::Both);
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
