use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use openbell_client::Machines;
use openbell_protocol::soup::{ClientPacket, PacketReader, ServerPacket};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{Mutex, Notify, mpsc};
use tokio::time::{Instant, MissedTickBehavior, sleep, timeout};

use crate::config::LinkConfig;
use crate::say;

const THE_END: u64 = u64::MAX;
const HEARTBEAT: Duration = Duration::from_secs(1);
const SILENCE: Duration = Duration::from_secs(5);
const PATIENCE: Duration = Duration::from_secs(5);
const BEFORE_TRYING_AGAIN: Duration = Duration::from_millis(200);
const BEFORE_ASKING_AGAIN: Duration = Duration::from_millis(20);
const TRIES_AFTER_ASKING_THE_END: u32 = 50;
const A_MACHINE_CAN_BE_BEHIND_FOR: Duration = Duration::from_secs(5);
const READ_AT_ONCE: usize = 16 * 1024;

pub(crate) enum Heard {
    Joined {
        wire: Wire,
        session: String,
        behind: u64,
        resumed: bool,
    },
    Message(Vec<u8>),
    Lost,
}

#[derive(Clone)]
pub(crate) struct Wire {
    socket: Arc<Mutex<OwnedWriteHalf>>,
    closed: Arc<Notify>,
    distrusted: Arc<AtomicBool>,
}

impl Wire {
    pub(crate) async fn send(&self, message: &[u8]) -> io::Result<()> {
        self.packet(&ClientPacket::UnsequencedData(message)).await
    }

    pub(crate) fn start_over(&self) {
        self.distrusted.store(true, Ordering::SeqCst);
        self.close();
    }

    fn close(&self) {
        self.closed.notify_one();
    }

    #[cfg(test)]
    pub(crate) async fn idle() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        Self {
            socket: Arc::new(Mutex::new(socket.into_split().1)),
            closed: Arc::default(),
            distrusted: Arc::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn is_distrusted(&self) -> bool {
        self.distrusted.load(Ordering::SeqCst)
    }

    async fn packet(&self, packet: &ClientPacket<'_>) -> io::Result<()> {
        let mut bytes = Vec::new();
        packet.encode(&mut bytes).map_err(io::Error::other)?;
        let sent = timeout(PATIENCE, async {
            self.socket.lock().await.write_all(&bytes).await
        })
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
        if sent.is_err() {
            self.close();
        }
        sent
    }
}

struct Packets {
    socket: OwnedReadHalf,
    reader: PacketReader,
    buffer: Box<[u8; READ_AT_ONCE]>,
    start: usize,
    end: usize,
}

impl Packets {
    async fn next(&mut self) -> io::Result<Vec<u8>> {
        loop {
            let mut input = &self.buffer[self.start..self.end];
            let packet = self
                .reader
                .read(&mut input)
                .map_err(io::Error::other)?
                .map(<[u8]>::to_vec);
            self.start = self.end.saturating_sub(input.len());
            if let Some(packet) = packet {
                return Ok(packet);
            }
            let read = self.socket.read(self.buffer.as_mut_slice()).await?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            (self.start, self.end) = (0, read);
        }
    }
}

struct Connection {
    packets: Packets,
    wire: Wire,
    session: String,
    sequence: u64,
}

enum Failed {
    Network,
    Refused,
}

impl From<io::Error> for Failed {
    fn from(_: io::Error) -> Self {
        Self::Network
    }
}

async fn log_in(
    config: &LinkConfig,
    machines: &Machines,
    sequence: u64,
) -> Result<Connection, Failed> {
    timeout(machines.answer_within(PATIENCE), async {
        let socket = TcpStream::connect(machines.address()).await?;
        socket.set_nodelay(true)?;
        let (reading, writing) = socket.into_split();
        let wire = Wire {
            socket: Arc::new(Mutex::new(writing)),
            closed: Arc::default(),
            distrusted: Arc::default(),
        };
        wire.packet(&ClientPacket::LoginRequest {
            username: config.username.as_bytes(),
            password: config.password.as_bytes(),
            session: b"",
            sequence,
        })
        .await?;
        let mut packets = Packets {
            socket: reading,
            reader: PacketReader::new(u16::MAX),
            buffer: Box::new([0; READ_AT_ONCE]),
            start: 0,
            end: 0,
        };
        loop {
            let packet = packets.next().await?;
            match ServerPacket::decode(&packet).map_err(io::Error::other)? {
                ServerPacket::LoginAccepted { session, sequence } => {
                    return Ok(Connection {
                        session: String::from_utf8_lossy(session).into_owned(),
                        sequence,
                        packets,
                        wire,
                    });
                }
                ServerPacket::LoginRejected(_) => return Err(Failed::Refused),
                ServerPacket::Debug(_) | ServerPacket::Heartbeat => {}
                _ => return Err(Failed::Network),
            }
        }
    })
    .await
    .unwrap_or(Err(Failed::Network))
}

struct Held {
    session: String,
    next: u64,
    last: Vec<u8>,
}

impl Held {
    fn can_go_on_in(&self, session: &str, end: u64) -> bool {
        self.session == session && self.next <= end && self.next > 1
    }
}

struct Attached {
    connection: Connection,
    behind: u64,
    resumed: bool,
}

struct Follower {
    config: LinkConfig,
    machines: Machines,
    held: Option<Held>,
    behind_since: Option<Instant>,
}

impl Follower {
    fn only_behind(&mut self, end: u64, session: &str) -> bool {
        let Some(held) = &self.held else {
            return false;
        };
        let behind =
            session < held.session.as_str() || (session == held.session && end < held.next);
        if !behind || !self.machines.several() {
            self.behind_since = None;
            return false;
        }
        let since = *self.behind_since.get_or_insert_with(Instant::now);
        since.elapsed() < A_MACHINE_CAN_BE_BEHIND_FOR
    }

    async fn attach(&mut self) -> Result<Attached, Failed> {
        let probe = log_in(&self.config, &self.machines, THE_END).await?;
        let (session, end) = (probe.session.clone(), probe.sequence);
        drop(probe);
        if self.only_behind(end, &session) {
            return Err(Failed::Network);
        }
        self.held = self
            .held
            .take()
            .filter(|held| held.can_go_on_in(&session, end));
        let next = self.held.as_ref().map_or(1, |held| held.next);
        let from = if self.held.is_some() {
            next.saturating_sub(1)
        } else {
            next
        };
        let mut connection = self.log_in_again(&session, from).await?;
        if let Some(held) = &self.held {
            let again = timeout(PATIENCE, next_message(&mut connection.packets))
                .await
                .unwrap_or(Err(Failed::Network))?;
            if again != held.last {
                self.held = None;
                return Err(Failed::Network);
            }
        }
        Ok(Attached {
            connection,
            behind: end.saturating_sub(next),
            resumed: self.held.is_some(),
        })
    }

    async fn log_in_again(&self, session: &str, from: u64) -> Result<Connection, Failed> {
        let mut tries = 0_u32;
        loop {
            match log_in(&self.config, &self.machines, from).await {
                Ok(connection) if connection.session == session => return Ok(connection),
                Ok(_) => return Err(Failed::Network),
                Err(Failed::Refused) if tries < TRIES_AFTER_ASKING_THE_END => {
                    tries = tries.saturating_add(1);
                    sleep(BEFORE_ASKING_AGAIN).await;
                }
                Err(failed) => return Err(failed),
            }
        }
    }
}

async fn next_message(packets: &mut Packets) -> Result<Vec<u8>, Failed> {
    loop {
        let packet = packets.next().await?;
        match ServerPacket::decode(&packet).map_err(io::Error::other)? {
            ServerPacket::SequencedData(message) => return Ok(message.to_vec()),
            ServerPacket::Heartbeat | ServerPacket::Debug(_) => {}
            _ => return Err(Failed::Network),
        }
    }
}

pub(crate) async fn follow(name: &'static str, config: LinkConfig, heard: mpsc::Sender<Heard>) {
    let mut told = false;
    let mut follower = Follower {
        machines: config.address.clone(),
        config,
        held: None,
        behind_since: None,
    };
    while !heard.is_closed() {
        let pause = match follower.attach().await {
            Ok(attached) => {
                told = false;
                follower.machines.found();
                say(&format!(
                    "{name}: connected, {} messages to read",
                    attached.behind
                ));
                let Ok(silent) = follower.listen(attached, &heard).await else {
                    return;
                };
                say(&format!("{name}: lost, trying again"));
                if silent {
                    follower.machines.try_next(BEFORE_TRYING_AGAIN)
                } else {
                    follower.machines.again_after_losing(BEFORE_TRYING_AGAIN)
                }
            }
            Err(failed) => {
                let pause = follower.machines.try_next(BEFORE_TRYING_AGAIN);
                if !told && !pause.is_zero() {
                    told = true;
                    say(&match failed {
                        Failed::Network => format!("{name}: cannot reach the exchange"),
                        Failed::Refused => format!("{name}: the exchange refused the login"),
                    });
                }
                pause
            }
        };
        sleep(pause).await;
    }
}

struct Nobody;

impl Follower {
    async fn listen(
        &mut self,
        attached: Attached,
        heard: &mpsc::Sender<Heard>,
    ) -> Result<bool, Nobody> {
        let Connection {
            mut packets,
            wire,
            session,
            ..
        } = attached.connection;
        if !attached.resumed {
            self.held = Some(Held {
                session: session.clone(),
                next: 1,
                last: Vec::new(),
            });
        }
        let joined = Heard::Joined {
            wire: wire.clone(),
            session,
            behind: attached.behind,
            resumed: attached.resumed,
        };
        heard.send(joined).await.map_err(|_| Nobody)?;
        let silence = self.machines.silent_after(SILENCE);
        let mut silent = false;
        let mut last = Instant::now();
        let mut pace = tokio::time::interval(HEARTBEAT);
        pace.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                packet = packets.next() => {
                    let Ok(packet) = packet else { break };
                    last = Instant::now();
                    match ServerPacket::decode(&packet) {
                        Ok(ServerPacket::SequencedData(message)) => {
                            if let Some(held) = &mut self.held {
                                held.next = held.next.saturating_add(1);
                                held.last = message.to_vec();
                            }
                            let message = Heard::Message(message.to_vec());
                            heard.send(message).await.map_err(|_| Nobody)?;
                        }
                        Ok(ServerPacket::Heartbeat | ServerPacket::Debug(_)) => {}
                        _ => break,
                    }
                }
                _ = pace.tick() => {
                    if wire.packet(&ClientPacket::Heartbeat).await.is_err() {
                        break;
                    }
                }
                () = sleep(silence.saturating_sub(last.elapsed())) => {
                    silent = true;
                    break;
                }
                () = wire.closed.notified() => break,
            }
        }
        if wire.distrusted.load(Ordering::SeqCst) {
            self.held = None;
        }
        heard.send(Heard::Lost).await.map_err(|_| Nobody)?;
        Ok(silent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: &str = "OB20270105";

    fn held(next: u64) -> Held {
        Held {
            session: TODAY.to_owned(),
            next,
            last: b"last".to_vec(),
        }
    }

    #[test]
    fn it_goes_on_only_in_the_same_session_with_at_least_as_many_messages() {
        assert!(held(5).can_go_on_in(TODAY, 5));
        assert!(held(5).can_go_on_in(TODAY, 9));
        assert!(!held(5).can_go_on_in(TODAY, 4));
        assert!(!held(5).can_go_on_in("OB20270106", 9));
        assert!(!held(1).can_go_on_in(TODAY, 9));
    }

    #[test]
    fn a_machine_may_be_behind_for_five_seconds_each_time() {
        let machines: Machines = "127.0.0.1:1,127.0.0.1:2".parse().unwrap();
        let mut follower = Follower {
            config: LinkConfig {
                address: machines.clone(),
                username: String::new(),
                password: String::new(),
            },
            machines,
            held: Some(held(5)),
            behind_since: None,
        };
        let long_ago = Instant::now().checked_sub(A_MACHINE_CAN_BE_BEHIND_FOR);

        assert!(follower.only_behind(4, TODAY));
        assert!(follower.only_behind(9, "OB20270104"));
        follower.behind_since = long_ago;
        assert!(!follower.only_behind(4, TODAY));
        assert!(!follower.only_behind(5, TODAY));
        assert!(follower.only_behind(4, TODAY));
    }
}
