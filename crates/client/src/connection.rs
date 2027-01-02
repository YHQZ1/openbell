use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::time::Duration;

use openbell_protocol::soup::{ClientPacket, PacketReader, RejectCode, ServerPacket};
use serde::{Deserialize, Serialize};

pub(crate) const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    pub username: String,
    pub password: String,
}

#[derive(Debug)]
pub enum ConnectError {
    Network(io::Error),
    Refused(RejectCode),
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(error) => write!(f, "network: {error}"),
            Self::Refused(RejectCode::NotAuthorized) => f.write_str("wrong username or password"),
            Self::Refused(RejectCode::SessionNotAvailable) => {
                f.write_str("the exchange no longer has the session this login asked for")
            }
        }
    }
}

impl std::error::Error for ConnectError {}

impl From<io::Error> for ConnectError {
    fn from(error: io::Error) -> Self {
        Self::Network(error)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Heard {
    Message(Vec<u8>),
    Heartbeat,
}

pub struct Packets {
    socket: BufReader<TcpStream>,
    reader: PacketReader,
}

impl Packets {
    fn packet(&mut self) -> io::Result<Vec<u8>> {
        loop {
            let waiting = self.socket.fill_buf()?;
            if waiting.is_empty() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let mut input = waiting;
            let before = input.len();
            let packet = self
                .reader
                .read(&mut input)
                .map_err(io::Error::other)?
                .map(<[u8]>::to_vec);
            let taken = before - input.len();
            self.socket.consume(taken);
            if let Some(packet) = packet {
                return Ok(packet);
            }
        }
    }

    pub fn listen(&mut self) -> io::Result<Heard> {
        loop {
            let packet = self.packet()?;
            match ServerPacket::decode(&packet).map_err(io::Error::other)? {
                ServerPacket::SequencedData(message) => {
                    return Ok(Heard::Message(message.to_vec()));
                }
                ServerPacket::Heartbeat => return Ok(Heard::Heartbeat),
                ServerPacket::Debug(_) => {}
                _ => return Err(io::ErrorKind::ConnectionAborted.into()),
            }
        }
    }
}

pub struct Connection {
    pub socket: TcpStream,
    pub packets: Packets,
    pub session: Vec<u8>,
    pub sequence: u64,
}

impl Connection {
    pub fn log_in(
        address: SocketAddr,
        login: &Login,
        session: &[u8],
        sequence: u64,
    ) -> Result<Self, ConnectError> {
        Self::log_in_within(address, login, session, sequence, PATIENCE, PATIENCE)
    }

    pub(crate) fn log_in_within(
        address: SocketAddr,
        login: &Login,
        session: &[u8],
        sequence: u64,
        answer_within: Duration,
        silent_after: Duration,
    ) -> Result<Self, ConnectError> {
        let socket = TcpStream::connect_timeout(&address, answer_within)?;
        socket.set_nodelay(true)?;
        socket.set_read_timeout(Some(answer_within))?;
        socket.set_write_timeout(Some(answer_within))?;
        send(
            &socket,
            &ClientPacket::LoginRequest {
                username: login.username.as_bytes(),
                password: login.password.as_bytes(),
                session,
                sequence,
            },
        )?;
        let mut packets = Packets {
            socket: BufReader::new(socket.try_clone()?),
            reader: PacketReader::new(u16::MAX),
        };
        loop {
            let packet = packets.packet()?;
            match ServerPacket::decode(&packet).map_err(io::Error::other)? {
                ServerPacket::LoginAccepted { session, sequence } => {
                    socket.set_read_timeout(Some(silent_after))?;
                    socket.set_write_timeout(Some(silent_after))?;
                    return Ok(Self {
                        socket,
                        packets,
                        session: session.to_vec(),
                        sequence,
                    });
                }
                ServerPacket::LoginRejected(code) => return Err(ConnectError::Refused(code)),
                ServerPacket::Debug(_) | ServerPacket::Heartbeat => {}
                _ => return Err(io::Error::from(io::ErrorKind::InvalidData).into()),
            }
        }
    }

    pub fn close(&self) {
        let _closed = self.socket.shutdown(Shutdown::Both);
    }
}

pub fn send(mut socket: &TcpStream, packet: &ClientPacket<'_>) -> io::Result<()> {
    let mut bytes = Vec::new();
    packet.encode(&mut bytes).map_err(io::Error::other)?;
    socket.write_all(&bytes)
}
