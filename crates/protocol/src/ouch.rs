use std::fmt;

use crate::bytes::{bytes, u16_at, u32_at, u64_at};
use crate::itch::{Side, Symbol};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClOrdId(pub [u8; 14]);

impl fmt::Debug for ClOrdId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ClOrdId({})", self.0.trim_ascii_end().escape_ascii())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeInForce {
    Day,
    Ioc,
}

impl TimeInForce {
    const fn code(self) -> u8 {
        match self {
            Self::Day => b'0',
            Self::Ioc => b'3',
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            b'0' => Some(Self::Day),
            b'3' => Some(Self::Ioc),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventCode {
    StartOfDay,
    EndOfDay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderState {
    Live,
    Dead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Liquidity {
    Added,
    Removed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelReason {
    Closed,
    ImmediateOrCancel,
    SelfMatchPrevention,
    UserRequested,
}

impl CancelReason {
    const fn code(self) -> u8 {
        match self {
            Self::Closed => b'E',
            Self::ImmediateOrCancel => b'I',
            Self::SelfMatchPrevention => b'Q',
            Self::UserRequested => b'U',
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            b'E' => Some(Self::Closed),
            b'I' => Some(Self::ImmediateOrCancel),
            b'Q' => Some(Self::SelfMatchPrevention),
            b'U' => Some(Self::UserRequested),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectReason {
    DestinationClosed,
    InvalidDisplay,
    InvalidSide,
    Other,
    InvalidQuantity,
    InvalidSymbol,
    InvalidPrice,
    InsufficientFunds,
}

impl RejectReason {
    pub const fn code(self) -> u16 {
        match self {
            Self::DestinationClosed => 0x0002,
            Self::InvalidDisplay => 0x0003,
            Self::InvalidSide => 0x0009,
            Self::Other => 0x000F,
            Self::InvalidQuantity => 0x0013,
            Self::InvalidSymbol => 0x0017,
            Self::InvalidPrice => 0x001D,
            Self::InsufficientFunds => 0x0020,
        }
    }

    pub const fn from_code(code: u16) -> Option<Self> {
        match code {
            0x0002 => Some(Self::DestinationClosed),
            0x0003 => Some(Self::InvalidDisplay),
            0x0009 => Some(Self::InvalidSide),
            0x000F => Some(Self::Other),
            0x0013 => Some(Self::InvalidQuantity),
            0x0017 => Some(Self::InvalidSymbol),
            0x001D => Some(Self::InvalidPrice),
            0x0020 => Some(Self::InsufficientFunds),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    Empty,
    UnknownType(u8),
    WrongLength {
        kind: u8,
        actual: usize,
    },
    InvalidField {
        kind: u8,
        field: &'static str,
        value: u16,
    },
    BadAppendage {
        kind: u8,
    },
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
            Self::InvalidField { kind, field, value } => write!(
                f,
                "message '{}' has invalid {field} {value:#04x}",
                kind.escape_ascii()
            ),
            Self::BadAppendage { kind } => write!(
                f,
                "message '{}' has a malformed option",
                kind.escape_ascii()
            ),
        }
    }
}

impl std::error::Error for DecodeError {}

const VISIBLE: u8 = b'Y';
const CAPACITY_OTHER: u8 = b'O';
const NOT_SWEEP: u8 = b'N';
const CONTINUOUS: u8 = b'N';
const SELF_MATCH_REASON: u8 = b'Q';
const ADDED: u8 = b'A';
const REMOVED: u8 = b'R';
const CANCEL_OLDEST: u8 = b'O';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnterOrder {
    pub user_ref: u32,
    pub side: Side,
    pub quantity: u32,
    pub symbol: Symbol,
    pub price: u64,
    pub time_in_force: TimeInForce,
    pub cl_ord_id: ClOrdId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplaceOrder {
    pub orig_user_ref: u32,
    pub user_ref: u32,
    pub quantity: u32,
    pub price: u64,
    pub time_in_force: TimeInForce,
    pub cl_ord_id: ClOrdId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CancelOrder {
    pub user_ref: u32,
    pub quantity: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inbound {
    Enter(EnterOrder),
    Replace(ReplaceOrder),
    Cancel(CancelOrder),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decoded {
    Supported(Inbound),
    Unsupported {
        user_ref: u32,
        cl_ord_id: ClOrdId,
        reason: RejectReason,
    },
    UnsupportedCancel {
        user_ref: u32,
    },
}

type Supported<T> = Result<T, RejectReason>;

impl Inbound {
    pub fn decode(msg: &[u8]) -> Result<Decoded, DecodeError> {
        let &kind = msg.first().ok_or(DecodeError::Empty)?;
        match kind {
            b'O' => decode_enter(msg),
            b'U' => decode_replace(msg),
            b'X' => decode_cancel(msg),
            _ => Err(DecodeError::UnknownType(kind)),
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        match *self {
            Self::Enter(order) => {
                out.push(b'O');
                out.extend_from_slice(&order.user_ref.to_be_bytes());
                out.push(order.side.code());
                out.extend_from_slice(&order.quantity.to_be_bytes());
                out.extend_from_slice(&order.symbol.0);
                out.extend_from_slice(&order.price.to_be_bytes());
                out.extend_from_slice(&[
                    order.time_in_force.code(),
                    VISIBLE,
                    CAPACITY_OTHER,
                    NOT_SWEEP,
                    CONTINUOUS,
                ]);
                out.extend_from_slice(&order.cl_ord_id.0);
            }
            Self::Replace(order) => {
                out.push(b'U');
                out.extend_from_slice(&order.orig_user_ref.to_be_bytes());
                out.extend_from_slice(&order.user_ref.to_be_bytes());
                out.extend_from_slice(&order.quantity.to_be_bytes());
                out.extend_from_slice(&order.price.to_be_bytes());
                out.extend_from_slice(&[order.time_in_force.code(), VISIBLE, NOT_SWEEP]);
                out.extend_from_slice(&order.cl_ord_id.0);
            }
            Self::Cancel(cancel) => {
                out.push(b'X');
                out.extend_from_slice(&cancel.user_ref.to_be_bytes());
                out.extend_from_slice(&cancel.quantity.to_be_bytes());
            }
        }
        no_options(out);
    }
}

fn decode_enter(msg: &[u8]) -> Result<Decoded, DecodeError> {
    let has_options = options(msg, 45)?;
    let side = match msg[5] {
        b'B' => Ok(Side::Buy),
        b'S' => Ok(Side::Sell),
        b'T' | b'E' => Err(RejectReason::InvalidSide),
        _ => return Err(invalid(msg, "side", 5)),
    };
    let time_in_force = time_in_force(msg, 26)?;
    let display = display(msg, 27)?;
    if !matches!(msg[28], b'A' | b'P' | b'R' | b'O') {
        return Err(invalid(msg, "capacity", 28));
    }
    let sweep = sweep(msg, 29)?;
    let cross = match msg[30] {
        b'N' => Ok(()),
        b'O' | b'C' | b'H' | b'S' | b'R' | b'E' | b'A' => Err(RejectReason::Other),
        _ => return Err(invalid(msg, "cross type", 30)),
    };
    let user_ref = u32_at(msg, 1);
    let cl_ord_id = ClOrdId(bytes(msg, 31));

    let order = || -> Supported<EnterOrder> {
        let side = side?;
        let time_in_force = time_in_force?;
        display?;
        sweep?;
        cross?;
        without(has_options)?;
        Ok(EnterOrder {
            user_ref,
            side,
            quantity: u32_at(msg, 6),
            symbol: Symbol(bytes(msg, 10)),
            price: u64_at(msg, 18),
            time_in_force,
            cl_ord_id,
        })
    };
    Ok(decoded(order().map(Inbound::Enter), user_ref, cl_ord_id))
}

fn decode_replace(msg: &[u8]) -> Result<Decoded, DecodeError> {
    let has_options = options(msg, 38)?;
    let time_in_force = time_in_force(msg, 21)?;
    let display = display(msg, 22)?;
    let sweep = sweep(msg, 23)?;
    let user_ref = u32_at(msg, 5);
    let cl_ord_id = ClOrdId(bytes(msg, 24));

    let order = || -> Supported<ReplaceOrder> {
        let time_in_force = time_in_force?;
        display?;
        sweep?;
        without(has_options)?;
        Ok(ReplaceOrder {
            orig_user_ref: u32_at(msg, 1),
            user_ref,
            quantity: u32_at(msg, 9),
            price: u64_at(msg, 13),
            time_in_force,
            cl_ord_id,
        })
    };
    Ok(decoded(order().map(Inbound::Replace), user_ref, cl_ord_id))
}

fn decode_cancel(msg: &[u8]) -> Result<Decoded, DecodeError> {
    let has_options = optional_options(msg, 9)?;
    let user_ref = u32_at(msg, 1);
    Ok(if has_options {
        Decoded::UnsupportedCancel { user_ref }
    } else {
        Decoded::Supported(Inbound::Cancel(CancelOrder {
            user_ref,
            quantity: u32_at(msg, 5),
        }))
    })
}

fn decoded(order: Supported<Inbound>, user_ref: u32, cl_ord_id: ClOrdId) -> Decoded {
    match order {
        Ok(order) => Decoded::Supported(order),
        Err(reason) => Decoded::Unsupported {
            user_ref,
            cl_ord_id,
            reason,
        },
    }
}

fn without(has_options: bool) -> Supported<()> {
    if has_options {
        Err(RejectReason::Other)
    } else {
        Ok(())
    }
}

fn time_in_force(msg: &[u8], at: usize) -> Result<Supported<TimeInForce>, DecodeError> {
    match TimeInForce::from_code(msg[at]) {
        Some(time_in_force) => Ok(Ok(time_in_force)),
        None if matches!(msg[at], b'5' | b'6' | b'E') => Ok(Err(RejectReason::Other)),
        None => Err(invalid(msg, "time in force", at)),
    }
}

fn display(msg: &[u8], at: usize) -> Result<Supported<()>, DecodeError> {
    match msg[at] {
        VISIBLE => Ok(Ok(())),
        b'N' | b'A' => Ok(Err(RejectReason::InvalidDisplay)),
        _ => Err(invalid(msg, "display", at)),
    }
}

fn sweep(msg: &[u8], at: usize) -> Result<Supported<()>, DecodeError> {
    match msg[at] {
        NOT_SWEEP => Ok(Ok(())),
        b'Y' => Ok(Err(RejectReason::Other)),
        _ => Err(invalid(msg, "intermarket sweep", at)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrderDetails {
    pub user_ref: u32,
    pub side: Side,
    pub quantity: u32,
    pub symbol: Symbol,
    pub price: u64,
    pub time_in_force: TimeInForce,
    pub order_number: u64,
    pub state: OrderState,
    pub cl_ord_id: ClOrdId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outbound {
    SystemEvent {
        timestamp: u64,
        event: EventCode,
    },
    Accepted {
        timestamp: u64,
        order: OrderDetails,
    },
    Replaced {
        timestamp: u64,
        orig_user_ref: u32,
        order: OrderDetails,
    },
    Canceled {
        timestamp: u64,
        user_ref: u32,
        quantity: u32,
        reason: CancelReason,
    },
    AiqCanceled {
        timestamp: u64,
        user_ref: u32,
        decremented: u32,
        prevented: u32,
        price: u64,
    },
    Executed {
        timestamp: u64,
        user_ref: u32,
        quantity: u32,
        price: u64,
        liquidity: Liquidity,
        match_number: u64,
    },
    Rejected {
        timestamp: u64,
        user_ref: u32,
        reason: RejectReason,
        cl_ord_id: ClOrdId,
    },
}

impl Outbound {
    pub fn decode(msg: &[u8]) -> Result<Self, DecodeError> {
        let &kind = msg.first().ok_or(DecodeError::Empty)?;
        match kind {
            b'S' => {
                if msg.len() != 10 {
                    return Err(wrong_length(msg));
                }
                Ok(Self::SystemEvent {
                    timestamp: u64_at(msg, 1),
                    event: match msg[9] {
                        b'S' => EventCode::StartOfDay,
                        b'E' => EventCode::EndOfDay,
                        _ => return Err(invalid(msg, "event code", 9)),
                    },
                })
            }
            b'A' => {
                options(msg, 62)?;
                Ok(Self::Accepted {
                    timestamp: u64_at(msg, 1),
                    order: OrderDetails {
                        user_ref: u32_at(msg, 9),
                        side: side(msg, 13)?,
                        quantity: u32_at(msg, 14),
                        symbol: Symbol(bytes(msg, 18)),
                        price: u64_at(msg, 26),
                        time_in_force: accepted_time_in_force(msg, 34)?,
                        order_number: u64_at(msg, 36),
                        state: state(msg, 47)?,
                        cl_ord_id: ClOrdId(bytes(msg, 48)),
                    },
                })
            }
            b'U' => {
                options(msg, 66)?;
                Ok(Self::Replaced {
                    timestamp: u64_at(msg, 1),
                    orig_user_ref: u32_at(msg, 9),
                    order: OrderDetails {
                        user_ref: u32_at(msg, 13),
                        side: side(msg, 17)?,
                        quantity: u32_at(msg, 18),
                        symbol: Symbol(bytes(msg, 22)),
                        price: u64_at(msg, 30),
                        time_in_force: accepted_time_in_force(msg, 38)?,
                        order_number: u64_at(msg, 40),
                        state: state(msg, 51)?,
                        cl_ord_id: ClOrdId(bytes(msg, 52)),
                    },
                })
            }
            b'C' => {
                optional_options(msg, 18)?;
                Ok(Self::Canceled {
                    timestamp: u64_at(msg, 1),
                    user_ref: u32_at(msg, 9),
                    quantity: u32_at(msg, 13),
                    reason: CancelReason::from_code(msg[17])
                        .ok_or_else(|| invalid(msg, "reason", 17))?,
                })
            }
            b'D' => {
                optional_options(msg, 32)?;
                if msg[17] != SELF_MATCH_REASON {
                    return Err(invalid(msg, "reason", 17));
                }
                Ok(Self::AiqCanceled {
                    timestamp: u64_at(msg, 1),
                    user_ref: u32_at(msg, 9),
                    decremented: u32_at(msg, 13),
                    prevented: u32_at(msg, 18),
                    price: u64_at(msg, 22),
                })
            }
            b'E' => {
                options(msg, 34)?;
                Ok(Self::Executed {
                    timestamp: u64_at(msg, 1),
                    user_ref: u32_at(msg, 9),
                    quantity: u32_at(msg, 13),
                    price: u64_at(msg, 17),
                    liquidity: match msg[25] {
                        ADDED => Liquidity::Added,
                        REMOVED => Liquidity::Removed,
                        _ => return Err(invalid(msg, "liquidity flag", 25)),
                    },
                    match_number: u64_at(msg, 26),
                })
            }
            b'J' => {
                optional_options(msg, 29)?;
                let code = u16_at(msg, 13);
                Ok(Self::Rejected {
                    timestamp: u64_at(msg, 1),
                    user_ref: u32_at(msg, 9),
                    reason: RejectReason::from_code(code).ok_or(DecodeError::InvalidField {
                        kind,
                        field: "reason",
                        value: code,
                    })?,
                    cl_ord_id: ClOrdId(bytes(msg, 15)),
                })
            }
            _ => Err(DecodeError::UnknownType(kind)),
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        match *self {
            Self::SystemEvent { timestamp, event } => {
                header(out, b'S', timestamp);
                out.push(match event {
                    EventCode::StartOfDay => b'S',
                    EventCode::EndOfDay => b'E',
                });
            }
            Self::Accepted { timestamp, order } => {
                header(out, b'A', timestamp);
                details(out, &order);
            }
            Self::Replaced {
                timestamp,
                orig_user_ref,
                order,
            } => {
                header(out, b'U', timestamp);
                out.extend_from_slice(&orig_user_ref.to_be_bytes());
                details(out, &order);
            }
            Self::Canceled {
                timestamp,
                user_ref,
                quantity,
                reason,
            } => {
                header(out, b'C', timestamp);
                out.extend_from_slice(&user_ref.to_be_bytes());
                out.extend_from_slice(&quantity.to_be_bytes());
                out.push(reason.code());
            }
            Self::AiqCanceled {
                timestamp,
                user_ref,
                decremented,
                prevented,
                price,
            } => {
                header(out, b'D', timestamp);
                out.extend_from_slice(&user_ref.to_be_bytes());
                out.extend_from_slice(&decremented.to_be_bytes());
                out.push(SELF_MATCH_REASON);
                out.extend_from_slice(&prevented.to_be_bytes());
                out.extend_from_slice(&price.to_be_bytes());
                out.extend_from_slice(&[ADDED, CANCEL_OLDEST]);
            }
            Self::Executed {
                timestamp,
                user_ref,
                quantity,
                price,
                liquidity,
                match_number,
            } => {
                header(out, b'E', timestamp);
                out.extend_from_slice(&user_ref.to_be_bytes());
                out.extend_from_slice(&quantity.to_be_bytes());
                out.extend_from_slice(&price.to_be_bytes());
                out.push(match liquidity {
                    Liquidity::Added => ADDED,
                    Liquidity::Removed => REMOVED,
                });
                out.extend_from_slice(&match_number.to_be_bytes());
                no_options(out);
            }
            Self::Rejected {
                timestamp,
                user_ref,
                reason,
                cl_ord_id,
            } => {
                header(out, b'J', timestamp);
                out.extend_from_slice(&user_ref.to_be_bytes());
                out.extend_from_slice(&reason.code().to_be_bytes());
                out.extend_from_slice(&cl_ord_id.0);
            }
        }
    }
}

fn header(out: &mut Vec<u8>, kind: u8, timestamp: u64) {
    out.push(kind);
    out.extend_from_slice(&timestamp.to_be_bytes());
}

fn details(out: &mut Vec<u8>, order: &OrderDetails) {
    out.extend_from_slice(&order.user_ref.to_be_bytes());
    out.push(order.side.code());
    out.extend_from_slice(&order.quantity.to_be_bytes());
    out.extend_from_slice(&order.symbol.0);
    out.extend_from_slice(&order.price.to_be_bytes());
    out.extend_from_slice(&[order.time_in_force.code(), VISIBLE]);
    out.extend_from_slice(&order.order_number.to_be_bytes());
    let state = match order.state {
        OrderState::Live => b'L',
        OrderState::Dead => b'D',
    };
    out.extend_from_slice(&[CAPACITY_OTHER, NOT_SWEEP, CONTINUOUS, state]);
    out.extend_from_slice(&order.cl_ord_id.0);
    no_options(out);
}

fn no_options(out: &mut Vec<u8>) {
    out.extend_from_slice(&0u16.to_be_bytes());
}

fn side(msg: &[u8], at: usize) -> Result<Side, DecodeError> {
    match msg[at] {
        b'B' => Ok(Side::Buy),
        b'S' => Ok(Side::Sell),
        _ => Err(invalid(msg, "side", at)),
    }
}

fn accepted_time_in_force(msg: &[u8], at: usize) -> Result<TimeInForce, DecodeError> {
    TimeInForce::from_code(msg[at]).ok_or_else(|| invalid(msg, "time in force", at))
}

fn state(msg: &[u8], at: usize) -> Result<OrderState, DecodeError> {
    match msg[at] {
        b'L' => Ok(OrderState::Live),
        b'D' => Ok(OrderState::Dead),
        _ => Err(invalid(msg, "order state", at)),
    }
}

fn optional_options(msg: &[u8], at: usize) -> Result<bool, DecodeError> {
    if msg.len() == at {
        Ok(false)
    } else {
        options(msg, at)
    }
}

fn options(msg: &[u8], at: usize) -> Result<bool, DecodeError> {
    let start = at + 2;
    if msg.len() < start || msg.len() - start != usize::from(u16_at(msg, at)) {
        return Err(wrong_length(msg));
    }
    let mut rest = &msg[start..];
    while let Some((&length, tail)) = rest.split_first() {
        let length = usize::from(length);
        if length == 0 || length > tail.len() {
            return Err(DecodeError::BadAppendage { kind: msg[0] });
        }
        rest = &tail[length..];
    }
    Ok(msg.len() > start)
}

fn wrong_length(msg: &[u8]) -> DecodeError {
    DecodeError::WrongLength {
        kind: msg[0],
        actual: msg.len(),
    }
}

fn invalid(msg: &[u8], field: &'static str, at: usize) -> DecodeError {
    DecodeError::InvalidField {
        kind: msg[0],
        field,
        value: u16::from(msg[at]),
    }
}
