use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use openbell_engine::{Account, Command};
use openbell_protocol::door;
use openbell_protocol::soup::{ClientPacket, PacketReader, RejectCode, ServerPacket};

use crate::clock::Day;
use crate::config::{Config, LAST_DOOR_ACCOUNT, door_account};
use crate::keys::{Admitted, Keys, Refusal};
use crate::stream::{Stream, Taken};
use crate::today::{Current, To, Today};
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
    Door,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Who {
    Account(Account),
    Feed,
    Door,
}

impl Who {
    fn most_connections(self) -> usize {
        match self {
            Self::Account(_) => MOST_PER_ACCOUNT,
            Self::Feed => MOST_FEED_READERS,
            Self::Door => 1,
        }
    }

    fn stream(self) -> To {
        match self {
            Self::Account(account) => To::Account(account),
            Self::Feed => To::Feed,
            Self::Door => To::Door,
        }
    }
}

struct Login<'a> {
    who: Who,
    from: u64,
    bot: Option<Admitted<'a>>,
}

pub(crate) type Take = Box<dyn Fn(Day, Command) -> bool + Send + Sync>;

#[derive(Default)]
struct Doors {
    open: bool,
    sockets: BTreeMap<u64, TcpStream>,
}

pub(crate) struct Gateway {
    config: Config,
    current: Arc<Current>,
    keys: Keys,
    take: Take,
    doors: Mutex<Doors>,
    logging_in: Mutex<VecDeque<(u64, TcpStream)>>,
    connected: Mutex<BTreeMap<(Who, Day), usize>>,
    connections: AtomicU64,
}

struct Place<'a> {
    gateway: &'a Gateway,
    which: (Who, Day),
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut connected = lock(&self.gateway.connected);
        if let Some(count) = connected.get_mut(&self.which) {
            *count -= 1;
            if *count == 0 {
                connected.remove(&self.which);
            }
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
    pub(crate) fn new(config: Config, current: Arc<Current>, take: Take) -> Self {
        Self {
            config,
            current,
            keys: Keys::default(),
            take,
            doors: Mutex::default(),
            logging_in: Mutex::default(),
            connected: Mutex::default(),
            connections: AtomicU64::new(0),
        }
    }

    pub(crate) fn open(&self) {
        lock(&self.doors).open = true;
    }

    #[cfg(test)]
    pub(crate) fn is_open(&self) -> bool {
        lock(&self.doors).open
    }

    pub(crate) fn close(&self) {
        let mut doors = lock(&self.doors);
        doors.open = false;
        for socket in doors.sockets.values() {
            let _closed = socket.shutdown(Shutdown::Both);
        }
    }

    pub(crate) fn accept(self: Arc<Self>, listener: &TcpListener, port: Port) {
        for socket in listener.incoming() {
            let Ok(socket) = socket else {
                thread::sleep(AFTER_A_FAILED_ACCEPT);
                continue;
            };
            let Some(number) = self.let_in(&socket) else {
                continue;
            };
            if self.wait_for_login(&socket, number).is_err() {
                self.gone(number);
                continue;
            }
            let gateway = Arc::clone(&self);
            let spawned = thread::Builder::new().spawn(move || {
                gateway.serve(socket, port, number);
                gateway.stop_waiting(number);
                gateway.gone(number);
            });
            if spawned.is_err() {
                self.stop_waiting(number);
                self.gone(number);
            }
        }
    }

    fn let_in(&self, socket: &TcpStream) -> Option<u64> {
        let number = self.connections.fetch_add(1, Ordering::SeqCst);
        let mut doors = lock(&self.doors);
        if !doors.open {
            return None;
        }
        doors.sockets.insert(number, socket.try_clone().ok()?);
        Some(number)
    }

    fn gone(&self, number: u64) {
        lock(&self.doors).sockets.remove(&number);
    }

    fn wait_for_login(&self, socket: &TcpStream, number: u64) -> io::Result<()> {
        let clone = socket.try_clone()?;
        let mut logging_in = lock(&self.logging_in);
        if logging_in.len() >= MOST_LOGGING_IN
            && let Some((_, oldest)) = logging_in.pop_front()
        {
            let _closed = oldest.shutdown(Shutdown::Both);
        }
        logging_in.push_back((number, clone));
        Ok(())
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
        let today = self.current.get();
        let Some(login) = self.log_in(&mut packets, &socket, port, &today, number) else {
            let _closed = socket.shutdown(Shutdown::Both);
            return;
        };
        self.stop_waiting(number);
        let who = login.who;
        let Some(_place) = self.take_place((who, today.day)) else {
            reject(&socket, RejectCode::SessionNotAvailable);
            return;
        };
        let stream = today.stream(who.stream());
        let next = stream.next_number();
        let from = match login.from {
            0 => (next - 1).max(1),
            wanted => wanted.min(next),
        };
        let accepted = ServerPacket::LoginAccepted {
            session: today.session.as_bytes(),
            sequence: from,
        };
        if send(&socket, &accepted).is_err() {
            return;
        }
        if who == Who::Door {
            self.keys.service_connected(number);
        }
        let gone = AtomicBool::new(false);
        thread::scope(|scope| {
            let writer =
                thread::Builder::new().spawn_scoped(scope, || write(&socket, &stream, from, &gone));
            if writer.is_ok() {
                self.read(&mut packets, &login, today.day, &stream, number);
            }
            gone.store(true, Ordering::SeqCst);
            let _closed = socket.shutdown(Shutdown::Both);
            stream.announce();
        });
        if who == Who::Door {
            self.keys.service_gone(number);
        }
    }

    fn log_in(
        &self,
        packets: &mut Packets,
        socket: &TcpStream,
        port: Port,
        today: &Today,
        number: u64,
    ) -> Option<Login<'_>> {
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
                    let mut bot = None;
                    let who = match port {
                        Port::Orders => {
                            let configured = self
                                .config
                                .accounts
                                .iter()
                                .find(|(_, known)| known.matches(username, password))
                                .map(|&(account, _)| account);
                            let account = match configured {
                                Some(account) => Some(account),
                                None => match self.door_login(username, password, socket, number) {
                                    Ok(admitted) => {
                                        bot = admitted;
                                        bot.as_ref().map(|bot| bot.account)
                                    }
                                    Err(Refusal::TooSoon) => return None,
                                    Err(Refusal::WrongKey) => None,
                                },
                            };
                            account.map(Who::Account)
                        }
                        Port::Feed => self
                            .config
                            .feed
                            .matches(username, password)
                            .then_some(Who::Feed),
                        Port::Door => self
                            .config
                            .door
                            .as_ref()
                            .is_some_and(|door| door.matches(username, password))
                            .then_some(Who::Door),
                    };
                    let Some(who) = who else {
                        reject(socket, RejectCode::NotAuthorized);
                        return None;
                    };
                    if !session.is_empty() && session != today.session.as_bytes() {
                        reject(socket, RejectCode::SessionNotAvailable);
                        return None;
                    }
                    return Some(Login {
                        who,
                        from: sequence,
                        bot,
                    });
                }
                _ => return None,
            }
        }
    }

    fn door_login(
        &self,
        username: &[u8],
        password: &[u8],
        socket: &TcpStream,
        number: u64,
    ) -> Result<Option<Admitted<'_>>, Refusal> {
        door_account(username)
            .filter(|_| self.config.door.is_some())
            .map(|account| self.keys.admit(account, password, number, socket))
            .transpose()
    }

    fn take_place(&self, which: (Who, Day)) -> Option<Place<'_>> {
        let mut connected = lock(&self.connected);
        let count = connected.entry(which).or_default();
        if *count >= which.0.most_connections() {
            return None;
        }
        *count += 1;
        Some(Place {
            gateway: self,
            which,
        })
    }

    fn read(
        &self,
        packets: &mut Packets,
        login: &Login<'_>,
        day: Day,
        stream: &Stream,
        number: u64,
    ) {
        let mut deadline = Instant::now() + self.config.idle_timeout;
        loop {
            let Some(packet) = packets.next(deadline) else {
                return;
            };
            if !stream.is_ended() {
                deadline = Instant::now() + self.config.idle_timeout;
            }
            if login.bot.as_ref().is_some_and(Admitted::revoked) {
                return;
            }
            let going = match (ClientPacket::decode(packet), login.who) {
                (Ok(ClientPacket::Debug(_) | ClientPacket::Heartbeat), _) => true,
                (Ok(ClientPacket::UnsequencedData(message)), Who::Account(account)) => {
                    self.order(day, account, message)
                }
                (Ok(ClientPacket::UnsequencedData(message)), Who::Door) => {
                    self.request(day, number, message)
                }
                _ => false,
            };
            if !going {
                return;
            }
        }
    }

    fn order(&self, day: Day, account: Account, message: &[u8]) -> bool {
        match translate::command(account, message) {
            Ok(Some(command)) => (self.take)(day, command),
            Ok(None) => true,
            Err(_) => false,
        }
    }

    fn request(&self, day: Day, number: u64, message: &[u8]) -> bool {
        let allowed = |account| {
            (door::FIRST_ACCOUNT..=LAST_DOOR_ACCOUNT)
                .contains(&account)
                .then_some(Account(account))
        };
        match door::Request::decode(message) {
            Ok(door::Request::Join { account, cash }) => allowed(account).is_some_and(|account| {
                let command = Command::Join {
                    account,
                    amount: cash,
                };
                (self.take)(day, command)
            }),
            Ok(door::Request::Order { account, message }) => {
                allowed(account).is_some_and(|account| self.order(day, account, message))
            }
            Ok(door::Request::Key { account, hash }) => allowed(account)
                .map(|account| self.keys.key(number, account, hash))
                .is_some(),
            Ok(door::Request::KeyOff { account }) => allowed(account)
                .map(|account| self.keys.key_off(account))
                .is_some(),
            Ok(door::Request::KeysReady) => {
                self.keys.complete(number);
                true
            }
            Err(_) => false,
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
            Taken::End => {
                if send(socket, &ServerPacket::EndOfSession).is_ok() {
                    let _closed = socket.shutdown(Shutdown::Write);
                    return;
                }
                break;
            }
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
