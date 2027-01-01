use std::fmt;

use crate::bytes::{bytes, u32_at, u64_at};
use crate::itch::Symbol;

pub const FIRST_ACCOUNT: u32 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request<'a> {
    Join { account: u32, cash: u64 },
    Order { account: u32, message: &'a [u8] },
    Key { account: u32, hash: [u8; 32] },
    KeyOff { account: u32 },
    KeysReady,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply<'a> {
    Joined {
        account: u32,
        cash: u64,
    },
    Holds {
        account: u32,
        symbol: Symbol,
        shares: u64,
    },
    JoinRefused {
        account: u32,
    },
    Order {
        account: u32,
        message: &'a [u8],
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    Empty,
    UnknownType(u8),
    WrongLength { kind: u8, actual: usize },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Empty => write!(f, "empty message"),
            Self::UnknownType(kind) => {
                write!(f, "unknown message type '{}'", kind.escape_ascii())
            }
            Self::WrongLength { kind, actual } => write!(
                f,
                "message '{}' cannot be {actual} bytes long",
                kind.escape_ascii()
            ),
        }
    }
}

impl std::error::Error for DecodeError {}

impl<'a> Request<'a> {
    pub fn decode(message: &'a [u8]) -> Result<Self, DecodeError> {
        let kind = *message.first().ok_or(DecodeError::Empty)?;
        match kind {
            b'J' => exact(message, 13).map(|()| Self::Join {
                account: u32_at(message, 1),
                cash: u64_at(message, 5),
            }),
            b'O' => order(message).map(|(account, message)| Self::Order { account, message }),
            b'K' => exact(message, 37).map(|()| Self::Key {
                account: u32_at(message, 1),
                hash: bytes(message, 5),
            }),
            b'X' => exact(message, 5).map(|()| Self::KeyOff {
                account: u32_at(message, 1),
            }),
            b'R' => exact(message, 1).map(|()| Self::KeysReady),
            _ => Err(DecodeError::UnknownType(kind)),
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        match *self {
            Self::Join { account, cash } => {
                start(out, b'J', account);
                out.extend_from_slice(&cash.to_be_bytes());
            }
            Self::Order { account, message } => {
                start(out, b'O', account);
                out.extend_from_slice(message);
            }
            Self::Key { account, hash } => {
                start(out, b'K', account);
                out.extend_from_slice(&hash);
            }
            Self::KeyOff { account } => start(out, b'X', account),
            Self::KeysReady => out.push(b'R'),
        }
    }
}

impl<'a> Reply<'a> {
    pub fn decode(message: &'a [u8]) -> Result<Self, DecodeError> {
        let kind = *message.first().ok_or(DecodeError::Empty)?;
        match kind {
            b'J' => exact(message, 13).map(|()| Self::Joined {
                account: u32_at(message, 1),
                cash: u64_at(message, 5),
            }),
            b'H' => exact(message, 21).map(|()| Self::Holds {
                account: u32_at(message, 1),
                symbol: Symbol(bytes(message, 5)),
                shares: u64_at(message, 13),
            }),
            b'F' => exact(message, 5).map(|()| Self::JoinRefused {
                account: u32_at(message, 1),
            }),
            b'O' => order(message).map(|(account, message)| Self::Order { account, message }),
            _ => Err(DecodeError::UnknownType(kind)),
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        match *self {
            Self::Joined { account, cash } => {
                start(out, b'J', account);
                out.extend_from_slice(&cash.to_be_bytes());
            }
            Self::Holds {
                account,
                symbol,
                shares,
            } => {
                start(out, b'H', account);
                out.extend_from_slice(&symbol.0);
                out.extend_from_slice(&shares.to_be_bytes());
            }
            Self::JoinRefused { account } => start(out, b'F', account),
            Self::Order { account, message } => {
                start(out, b'O', account);
                out.extend_from_slice(message);
            }
        }
    }
}

fn start(out: &mut Vec<u8>, kind: u8, account: u32) {
    out.push(kind);
    out.extend_from_slice(&account.to_be_bytes());
}

fn order(message: &[u8]) -> Result<(u32, &[u8]), DecodeError> {
    if message.len() < 6 {
        return Err(DecodeError::WrongLength {
            kind: message[0],
            actual: message.len(),
        });
    }
    Ok((u32_at(message, 1), &message[5..]))
}

fn exact(message: &[u8], length: usize) -> Result<(), DecodeError> {
    if message.len() == length {
        Ok(())
    } else {
        Err(DecodeError::WrongLength {
            kind: message[0],
            actual: message.len(),
        })
    }
}
