use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BadLength(pub u16);

impl fmt::Display for BadLength {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "packet length {} is not allowed", self.0)
    }
}

impl std::error::Error for BadLength {}

pub struct PacketReader {
    buf: Vec<u8>,
    max_length: u16,
}

impl PacketReader {
    #[must_use]
    pub fn new(max_length: u16) -> Self {
        Self {
            buf: Vec::with_capacity(2 + usize::from(max_length)),
            max_length,
        }
    }

    pub fn read(&mut self, input: &mut &[u8]) -> Result<Option<&[u8]>, BadLength> {
        if self.length().is_ok_and(|end| end == Some(self.buf.len())) {
            self.buf.clear();
        }
        self.fill(input, 2);
        let Some(end) = self.length()? else {
            return Ok(None);
        };
        self.fill(input, end);
        Ok((self.buf.len() == end).then(|| &self.buf[2..]))
    }

    fn length(&self) -> Result<Option<usize>, BadLength> {
        let [high, low, ..] = self.buf[..] else {
            return Ok(None);
        };
        let length = u16::from_be_bytes([high, low]);
        if length == 0 || length > self.max_length {
            return Err(BadLength(length));
        }
        Ok(Some(2 + usize::from(length)))
    }

    fn fill(&mut self, input: &mut &[u8], to: usize) {
        let wanted = to.saturating_sub(self.buf.len()).min(input.len());
        let (taken, rest) = input.split_at(wanted);
        self.buf.extend_from_slice(taken);
        *input = rest;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientPacket<'a> {
    Debug(&'a [u8]),
    LoginRequest {
        username: &'a [u8],
        password: &'a [u8],
        session: &'a [u8],
        sequence: u64,
    },
    UnsequencedData(&'a [u8]),
    Heartbeat,
    LogoutRequest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectCode {
    NotAuthorized,
    SessionNotAvailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerPacket<'a> {
    Debug(&'a [u8]),
    LoginAccepted { session: &'a [u8], sequence: u64 },
    LoginRejected(RejectCode),
    SequencedData(&'a [u8]),
    Heartbeat,
    EndOfSession,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    Empty,
    UnknownType(u8),
    WrongLength { kind: u8, actual: usize },
    InvalidField { kind: u8, field: &'static str },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Empty => write!(f, "empty packet"),
            Self::UnknownType(kind) => {
                write!(f, "unknown packet type '{}'", kind.escape_ascii())
            }
            Self::WrongLength { kind, actual } => write!(
                f,
                "packet '{}' cannot be {actual} bytes long",
                kind.escape_ascii()
            ),
            Self::InvalidField { kind, field } => {
                write!(f, "packet '{}' has invalid {field}", kind.escape_ascii())
            }
        }
    }
}

impl std::error::Error for DecodeError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeError {
    TooLong,
    InvalidField(&'static str),
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong => write!(f, "data does not fit in one packet"),
            Self::InvalidField(field) => write!(f, "{field} cannot be sent"),
        }
    }
}

impl std::error::Error for EncodeError {}

const USERNAME: usize = 6;
const PASSWORD: usize = 10;
const SESSION: usize = 10;
const SEQUENCE: usize = 20;

impl<'a> ClientPacket<'a> {
    pub fn decode(packet: &'a [u8]) -> Result<Self, DecodeError> {
        let (&kind, payload) = packet.split_first().ok_or(DecodeError::Empty)?;
        match kind {
            b'+' => Ok(Self::Debug(payload)),
            b'U' => Ok(Self::UnsequencedData(payload)),
            b'R' => empty(kind, payload, Self::Heartbeat),
            b'O' => empty(kind, payload, Self::LogoutRequest),
            b'L' => {
                exact(kind, payload, USERNAME + PASSWORD + SESSION + SEQUENCE)?;
                let (username, rest) = payload.split_at(USERNAME);
                let (password, rest) = rest.split_at(PASSWORD);
                let (session, sequence) = rest.split_at(SESSION);
                Ok(Self::LoginRequest {
                    username: text(kind, "username", trim_end(username))?,
                    password: text(kind, "password", trim_end(password))?,
                    session: text(kind, "session", trim(session))?,
                    sequence: number(kind, sequence)?,
                })
            }
            _ => Err(DecodeError::UnknownType(kind)),
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), EncodeError> {
        match *self {
            Self::Debug(text) => data(out, b'+', text),
            Self::UnsequencedData(message) => data(out, b'U', message),
            Self::Heartbeat => data(out, b'R', &[]),
            Self::LogoutRequest => data(out, b'O', &[]),
            Self::LoginRequest {
                username,
                password,
                session,
                sequence,
            } => {
                let mut payload = Vec::new();
                payload.extend(pad_right::<USERNAME>("username", username)?);
                payload.extend(pad_right::<PASSWORD>("password", password)?);
                payload.extend(pad_left::<SESSION>("session", session)?);
                payload.extend_from_slice(&right_aligned(sequence));
                data(out, b'L', &payload)
            }
        }
    }
}

impl<'a> ServerPacket<'a> {
    pub fn decode(packet: &'a [u8]) -> Result<Self, DecodeError> {
        let (&kind, payload) = packet.split_first().ok_or(DecodeError::Empty)?;
        match kind {
            b'+' => Ok(Self::Debug(payload)),
            b'S' => Ok(Self::SequencedData(payload)),
            b'H' => empty(kind, payload, Self::Heartbeat),
            b'Z' => empty(kind, payload, Self::EndOfSession),
            b'A' => {
                exact(kind, payload, SESSION + SEQUENCE)?;
                let (session, sequence) = payload.split_at(SESSION);
                Ok(Self::LoginAccepted {
                    session: text(kind, "session", trim(session))?,
                    sequence: number(kind, sequence)?,
                })
            }
            b'J' => {
                exact(kind, payload, 1)?;
                Ok(Self::LoginRejected(match payload[0] {
                    b'A' => RejectCode::NotAuthorized,
                    b'S' => RejectCode::SessionNotAvailable,
                    _ => {
                        return Err(DecodeError::InvalidField {
                            kind,
                            field: "reason",
                        });
                    }
                }))
            }
            _ => Err(DecodeError::UnknownType(kind)),
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), EncodeError> {
        match *self {
            Self::Debug(text) => data(out, b'+', text),
            Self::SequencedData(message) => data(out, b'S', message),
            Self::Heartbeat => data(out, b'H', &[]),
            Self::EndOfSession => data(out, b'Z', &[]),
            Self::LoginAccepted { session, sequence } => {
                let mut payload = pad_left::<SESSION>("session", session)?.to_vec();
                payload.extend_from_slice(&right_aligned(sequence));
                data(out, b'A', &payload)
            }
            Self::LoginRejected(code) => data(
                out,
                b'J',
                match code {
                    RejectCode::NotAuthorized => b"A",
                    RejectCode::SessionNotAvailable => b"S",
                },
            ),
        }
    }
}

fn data(out: &mut Vec<u8>, kind: u8, payload: &[u8]) -> Result<(), EncodeError> {
    let length = u16::try_from(payload.len() + 1).map_err(|_| EncodeError::TooLong)?;
    out.extend_from_slice(&length.to_be_bytes());
    out.push(kind);
    out.extend_from_slice(payload);
    Ok(())
}

fn trim_end(mut value: &[u8]) -> &[u8] {
    while let [rest @ .., b' '] = value {
        value = rest;
    }
    value
}

fn trim(value: &[u8]) -> &[u8] {
    let mut value = trim_end(value);
    while let [b' ', rest @ ..] = value {
        value = rest;
    }
    value
}

fn is_text(value: &[u8]) -> bool {
    value.iter().all(|&b| b == b' ' || b.is_ascii_graphic()) && trim(value) == value
}

fn text<'a>(kind: u8, field: &'static str, value: &'a [u8]) -> Result<&'a [u8], DecodeError> {
    if is_text(value) {
        Ok(value)
    } else {
        Err(DecodeError::InvalidField { kind, field })
    }
}

fn number(kind: u8, value: &[u8]) -> Result<u64, DecodeError> {
    let digits = trim(value);
    std::str::from_utf8(digits)
        .ok()
        .filter(|digits| digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse().ok())
        .ok_or(DecodeError::InvalidField {
            kind,
            field: "sequence number",
        })
}

fn pad_right<const N: usize>(name: &'static str, value: &[u8]) -> Result<[u8; N], EncodeError> {
    check_field(name, value, N)?;
    let mut out = [b' '; N];
    out[..value.len()].copy_from_slice(value);
    Ok(out)
}

fn pad_left<const N: usize>(name: &'static str, value: &[u8]) -> Result<[u8; N], EncodeError> {
    check_field(name, value, N)?;
    let mut out = [b' '; N];
    out[N - value.len()..].copy_from_slice(value);
    Ok(out)
}

fn check_field(name: &'static str, value: &[u8], width: usize) -> Result<(), EncodeError> {
    if value.len() <= width && is_text(value) {
        Ok(())
    } else {
        Err(EncodeError::InvalidField(name))
    }
}

fn right_aligned(number: u64) -> Vec<u8> {
    format!("{number:>SEQUENCE$}").into_bytes()
}

fn exact(kind: u8, payload: &[u8], length: usize) -> Result<(), DecodeError> {
    if payload.len() == length {
        Ok(())
    } else {
        Err(DecodeError::WrongLength {
            kind,
            actual: payload.len() + 1,
        })
    }
}

fn empty<T>(kind: u8, payload: &[u8], packet: T) -> Result<T, DecodeError> {
    exact(kind, payload, 0).map(|()| packet)
}
