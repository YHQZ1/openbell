use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Price(pub u32);

impl fmt::Display for Price {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:04}", self.0 / 10_000, self.0 % 10_000)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Symbol(pub [u8; 8]);

impl fmt::Display for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.trim_ascii_end().escape_ascii())
    }
}

impl fmt::Debug for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Symbol({self})")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Buy,
    Sell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Message {
    pub locate: u16,
    pub tracking: u16,
    pub timestamp: u64,
    pub body: Body,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body {
    SystemEvent {
        code: u8,
    },
    StockDirectory {
        symbol: Symbol,
        round_lot: u32,
    },
    TradingAction {
        symbol: Symbol,
        state: u8,
    },
    AddOrder {
        order: u64,
        side: Side,
        shares: u32,
        symbol: Symbol,
        price: Price,
        firm: Option<[u8; 4]>,
    },
    OrderExecuted {
        order: u64,
        shares: u32,
        match_number: u64,
        price: Option<Price>,
        printable: bool,
    },
    OrderCancelled {
        order: u64,
        shares: u32,
    },
    OrderDeleted {
        order: u64,
    },
    OrderReplaced {
        old: u64,
        new: u64,
        shares: u32,
        price: Price,
    },
    HiddenTrade {
        shares: u32,
        symbol: Symbol,
        price: Price,
        match_number: u64,
    },
    Other {
        kind: u8,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    Empty,
    UnknownType(u8),
    WrongLength {
        kind: u8,
        expected: usize,
        actual: usize,
    },
    InvalidField {
        kind: u8,
        field: &'static str,
        value: u8,
    },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Empty => write!(f, "empty message"),
            Self::UnknownType(kind) => {
                write!(f, "unknown message type '{}'", kind.escape_ascii())
            }
            Self::WrongLength {
                kind,
                expected,
                actual,
            } => write!(
                f,
                "message '{}' should be {expected} bytes, got {actual}",
                kind.escape_ascii()
            ),
            Self::InvalidField { kind, field, value } => write!(
                f,
                "message '{}' has invalid {field} '{}'",
                kind.escape_ascii(),
                value.escape_ascii()
            ),
        }
    }
}

impl std::error::Error for ParseError {}

#[must_use]
pub const fn message_len(kind: u8) -> Option<usize> {
    Some(match kind {
        b'S' | b'W' => 12,
        b'D' | b'B' => 19,
        b'Y' | b'N' => 20,
        b'h' => 21,
        b'X' => 23,
        b'H' => 25,
        b'L' => 26,
        b'K' => 28,
        b'E' => 31,
        b'U' | b'V' | b'J' => 35,
        b'A' | b'C' => 36,
        b'R' => 39,
        b'F' | b'Q' => 40,
        b'P' => 44,
        b'O' => 48,
        b'I' => 50,
        _ => return None,
    })
}

pub fn parse(msg: &[u8]) -> Result<Message, ParseError> {
    let &kind = msg.first().ok_or(ParseError::Empty)?;
    let expected = message_len(kind).ok_or(ParseError::UnknownType(kind))?;
    if msg.len() != expected {
        return Err(ParseError::WrongLength {
            kind,
            expected,
            actual: msg.len(),
        });
    }

    let body = match kind {
        b'S' => Body::SystemEvent { code: msg[11] },
        b'R' => Body::StockDirectory {
            symbol: Symbol(bytes(msg, 11)),
            round_lot: u32_at(msg, 21),
        },
        b'H' => Body::TradingAction {
            symbol: Symbol(bytes(msg, 11)),
            state: msg[19],
        },
        b'A' | b'F' => Body::AddOrder {
            order: u64_at(msg, 11),
            side: match msg[19] {
                b'B' => Side::Buy,
                b'S' => Side::Sell,
                value => {
                    return Err(ParseError::InvalidField {
                        kind,
                        field: "side",
                        value,
                    });
                }
            },
            shares: u32_at(msg, 20),
            symbol: Symbol(bytes(msg, 24)),
            price: Price(u32_at(msg, 32)),
            firm: (kind == b'F').then(|| bytes(msg, 36)),
        },
        b'E' => Body::OrderExecuted {
            order: u64_at(msg, 11),
            shares: u32_at(msg, 19),
            match_number: u64_at(msg, 23),
            price: None,
            printable: true,
        },
        b'C' => Body::OrderExecuted {
            order: u64_at(msg, 11),
            shares: u32_at(msg, 19),
            match_number: u64_at(msg, 23),
            price: Some(Price(u32_at(msg, 32))),
            printable: match msg[31] {
                b'Y' => true,
                b'N' => false,
                value => {
                    return Err(ParseError::InvalidField {
                        kind,
                        field: "printable",
                        value,
                    });
                }
            },
        },
        b'X' => Body::OrderCancelled {
            order: u64_at(msg, 11),
            shares: u32_at(msg, 19),
        },
        b'D' => Body::OrderDeleted {
            order: u64_at(msg, 11),
        },
        b'U' => Body::OrderReplaced {
            old: u64_at(msg, 11),
            new: u64_at(msg, 19),
            shares: u32_at(msg, 27),
            price: Price(u32_at(msg, 31)),
        },
        b'P' => Body::HiddenTrade {
            shares: u32_at(msg, 20),
            symbol: Symbol(bytes(msg, 24)),
            price: Price(u32_at(msg, 32)),
            match_number: u64_at(msg, 36),
        },
        _ => Body::Other { kind },
    };

    Ok(Message {
        locate: u16_at(msg, 1),
        tracking: u16_at(msg, 3),
        timestamp: u64::from(u16_at(msg, 5)) << 32 | u64::from(u32_at(msg, 7)),
        body,
    })
}

fn bytes<const N: usize>(msg: &[u8], at: usize) -> [u8; N] {
    let mut out = [0; N];
    out.copy_from_slice(&msg[at..at + N]);
    out
}

fn u16_at(msg: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(bytes(msg, at))
}

fn u32_at(msg: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes(msg, at))
}

fn u64_at(msg: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(bytes(msg, at))
}
