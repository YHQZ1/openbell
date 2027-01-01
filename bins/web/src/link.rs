use std::io;
use std::sync::Arc;
use std::time::Duration;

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
const READ_AT_ONCE: usize = 16 * 1024;

pub(crate) enum Heard {
    Joined {
        wire: Wire,
        session: String,
        behind: u64,
    },
    Message(Vec<u8>),
    Lost,
}

#[derive(Clone)]
pub(crate) struct Wire {
    socket: Arc<Mutex<OwnedWriteHalf>>,
    closed: Arc<Notify>,
}

impl Wire {
    pub(crate) async fn send(&self, message: &[u8]) -> io::Result<()> {
        self.packet(&ClientPacket::UnsequencedData(message)).await
    }

    pub(crate) fn close(&self) {
        self.closed.notify_one();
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

async fn log_in(config: &LinkConfig, sequence: u64) -> Result<Connection, Failed> {
    timeout(PATIENCE, async {
        let socket = TcpStream::connect(config.address).await?;
        socket.set_nodelay(true)?;
        let (reading, writing) = socket.into_split();
        let wire = Wire {
            socket: Arc::new(Mutex::new(writing)),
            closed: Arc::default(),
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

async fn from_the_start(config: &LinkConfig) -> Result<(Connection, u64), Failed> {
    let probe = log_in(config, THE_END).await?;
    let (session, behind) = (probe.session.clone(), probe.sequence.saturating_sub(1));
    drop(probe);
    let mut tries = 0_u32;
    loop {
        match log_in(config, 1).await {
            Ok(connection) if connection.session == session => return Ok((connection, behind)),
            Ok(_) => return Err(Failed::Network),
            Err(Failed::Refused) if tries < TRIES_AFTER_ASKING_THE_END => {
                tries = tries.saturating_add(1);
                sleep(BEFORE_ASKING_AGAIN).await;
            }
            Err(failed) => return Err(failed),
        }
    }
}

pub(crate) async fn follow(name: &'static str, config: LinkConfig, heard: mpsc::Sender<Heard>) {
    let mut told = false;
    while !heard.is_closed() {
        match from_the_start(&config).await {
            Ok((connection, behind)) => {
                told = false;
                say(&format!("{name}: connected, {behind} messages to read"));
                if listen(connection, behind, &heard).await.is_err() {
                    return;
                }
                say(&format!("{name}: lost, trying again"));
            }
            Err(failed) => {
                if !told {
                    told = true;
                    say(&match failed {
                        Failed::Network => format!("{name}: cannot reach the exchange"),
                        Failed::Refused => format!("{name}: the exchange refused the login"),
                    });
                }
            }
        }
        sleep(BEFORE_TRYING_AGAIN).await;
    }
}

struct Nobody;

async fn listen(
    connection: Connection,
    behind: u64,
    heard: &mpsc::Sender<Heard>,
) -> Result<(), Nobody> {
    let Connection {
        mut packets,
        wire,
        session,
        ..
    } = connection;
    let joined = Heard::Joined {
        wire: wire.clone(),
        session,
        behind,
    };
    heard.send(joined).await.map_err(|_| Nobody)?;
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
                        let message = Heard::Message(message.to_vec());
                        heard.send(message).await.map_err(|_| Nobody)?;
                    }
                    Ok(ServerPacket::Heartbeat | ServerPacket::Debug(_)) => {}
                    _ => break,
                }
            }
            _ = pace.tick() => {
                let silent = last.elapsed() > SILENCE;
                if silent || wire.packet(&ClientPacket::Heartbeat).await.is_err() {
                    break;
                }
            }
            () = wire.closed.notified() => break,
        }
    }
    heard.send(Heard::Lost).await.map_err(|_| Nobody)
}
