use std::fmt;

use openbell_protocol::itch::{Side, Symbol};

pub const RULES_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Account(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientOrderId(pub [u8; 14]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeInForce {
    Day,
    ImmediateOrCancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    AddStock {
        symbol: Symbol,
    },
    OpenAccount {
        account: Account,
    },
    Join {
        account: Account,
        amount: u64,
    },
    DepositCash {
        account: Account,
        amount: u64,
    },
    DepositShares {
        account: Account,
        symbol: Symbol,
        shares: u64,
    },
    OpenMarket,
    CloseMarket,
    Enter {
        account: Account,
        request: u32,
        side: Side,
        shares: u32,
        symbol: Symbol,
        price: u64,
        time_in_force: TimeInForce,
        client_order_id: ClientOrderId,
    },
    Replace {
        account: Account,
        original: u32,
        request: u32,
        shares: u32,
        price: u64,
        time_in_force: TimeInForce,
        client_order_id: ClientOrderId,
    },
    Cancel {
        account: Account,
        request: u32,
        shares: u32,
    },
    Refuse {
        account: Account,
        request: u32,
        reason: u16,
        client_order_id: ClientOrderId,
    },
}

const ADD_STOCK: u8 = b'S';
const OPEN_ACCOUNT: u8 = b'A';
const DEPOSIT_CASH: u8 = b'C';
const JOIN: u8 = b'N';
const DEPOSIT_SHARES: u8 = b'H';
const OPEN_MARKET: u8 = b'O';
const CLOSE_MARKET: u8 = b'Z';
const ENTER: u8 = b'E';
const REPLACE: u8 = b'R';
const CANCEL: u8 = b'X';
const REFUSE: u8 = b'J';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    TooShort,
    TooLong,
    UnknownCommand(u8),
    UnknownSide(u8),
    UnknownTimeInForce(u8),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::TooShort => write!(f, "the command ends too early"),
            Self::TooLong => write!(f, "bytes are left over after the command"),
            Self::UnknownCommand(byte) => {
                write!(f, "unknown command '{}'", byte.escape_ascii())
            }
            Self::UnknownSide(byte) => write!(f, "unknown side '{}'", byte.escape_ascii()),
            Self::UnknownTimeInForce(byte) => {
                write!(f, "unknown time in force '{}'", byte.escape_ascii())
            }
        }
    }
}

impl std::error::Error for DecodeError {}

impl Command {
    pub fn encode(&self, out: &mut Vec<u8>) {
        match *self {
            Self::AddStock { symbol } => {
                out.push(ADD_STOCK);
                out.extend(symbol.0);
            }
            Self::OpenAccount { account } => {
                out.push(OPEN_ACCOUNT);
                out.extend(account.0.to_be_bytes());
            }
            Self::Join { account, amount } => {
                out.push(JOIN);
                out.extend(account.0.to_be_bytes());
                out.extend(amount.to_be_bytes());
            }
            Self::DepositCash { account, amount } => {
                out.push(DEPOSIT_CASH);
                out.extend(account.0.to_be_bytes());
                out.extend(amount.to_be_bytes());
            }
            Self::DepositShares {
                account,
                symbol,
                shares,
            } => {
                out.push(DEPOSIT_SHARES);
                out.extend(account.0.to_be_bytes());
                out.extend(symbol.0);
                out.extend(shares.to_be_bytes());
            }
            Self::OpenMarket => out.push(OPEN_MARKET),
            Self::CloseMarket => out.push(CLOSE_MARKET),
            Self::Enter {
                account,
                request,
                side,
                shares,
                symbol,
                price,
                time_in_force,
                client_order_id,
            } => {
                out.push(ENTER);
                out.extend(account.0.to_be_bytes());
                out.extend(request.to_be_bytes());
                out.push(side_byte(side));
                out.extend(shares.to_be_bytes());
                out.extend(symbol.0);
                out.extend(price.to_be_bytes());
                out.push(time_in_force_byte(time_in_force));
                out.extend(client_order_id.0);
            }
            Self::Replace {
                account,
                original,
                request,
                shares,
                price,
                time_in_force,
                client_order_id,
            } => {
                out.push(REPLACE);
                out.extend(account.0.to_be_bytes());
                out.extend(original.to_be_bytes());
                out.extend(request.to_be_bytes());
                out.extend(shares.to_be_bytes());
                out.extend(price.to_be_bytes());
                out.push(time_in_force_byte(time_in_force));
                out.extend(client_order_id.0);
            }
            Self::Cancel {
                account,
                request,
                shares,
            } => {
                out.push(CANCEL);
                out.extend(account.0.to_be_bytes());
                out.extend(request.to_be_bytes());
                out.extend(shares.to_be_bytes());
            }
            Self::Refuse {
                account,
                request,
                reason,
                client_order_id,
            } => {
                out.push(REFUSE);
                out.extend(account.0.to_be_bytes());
                out.extend(request.to_be_bytes());
                out.extend(reason.to_be_bytes());
                out.extend(client_order_id.0);
            }
        }
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut input = Input(bytes);
        let command = match input.byte()? {
            ADD_STOCK => Self::AddStock {
                symbol: Symbol(input.array()?),
            },
            OPEN_ACCOUNT => Self::OpenAccount {
                account: input.account()?,
            },
            JOIN => Self::Join {
                account: input.account()?,
                amount: input.u64()?,
            },
            DEPOSIT_CASH => Self::DepositCash {
                account: input.account()?,
                amount: input.u64()?,
            },
            DEPOSIT_SHARES => Self::DepositShares {
                account: input.account()?,
                symbol: Symbol(input.array()?),
                shares: input.u64()?,
            },
            OPEN_MARKET => Self::OpenMarket,
            CLOSE_MARKET => Self::CloseMarket,
            ENTER => Self::Enter {
                account: input.account()?,
                request: input.u32()?,
                side: input.side()?,
                shares: input.u32()?,
                symbol: Symbol(input.array()?),
                price: input.u64()?,
                time_in_force: input.time_in_force()?,
                client_order_id: ClientOrderId(input.array()?),
            },
            REPLACE => Self::Replace {
                account: input.account()?,
                original: input.u32()?,
                request: input.u32()?,
                shares: input.u32()?,
                price: input.u64()?,
                time_in_force: input.time_in_force()?,
                client_order_id: ClientOrderId(input.array()?),
            },
            CANCEL => Self::Cancel {
                account: input.account()?,
                request: input.u32()?,
                shares: input.u32()?,
            },
            REFUSE => Self::Refuse {
                account: input.account()?,
                request: input.u32()?,
                reason: u16::from_be_bytes(input.array()?),
                client_order_id: ClientOrderId(input.array()?),
            },
            kind => return Err(DecodeError::UnknownCommand(kind)),
        };
        if !input.0.is_empty() {
            return Err(DecodeError::TooLong);
        }
        Ok(command)
    }
}

pub(crate) fn side_byte(side: Side) -> u8 {
    match side {
        Side::Buy => b'B',
        Side::Sell => b'S',
    }
}

pub(crate) fn time_in_force_byte(time_in_force: TimeInForce) -> u8 {
    match time_in_force {
        TimeInForce::Day => b'D',
        TimeInForce::ImmediateOrCancel => b'I',
    }
}

struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let (&array, rest) = self
            .0
            .split_first_chunk::<N>()
            .ok_or(DecodeError::TooShort)?;
        self.0 = rest;
        Ok(array)
    }

    fn byte(&mut self) -> Result<u8, DecodeError> {
        let [byte] = self.array()?;
        Ok(byte)
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        self.array().map(u32::from_be_bytes)
    }

    fn u64(&mut self) -> Result<u64, DecodeError> {
        self.array().map(u64::from_be_bytes)
    }

    fn account(&mut self) -> Result<Account, DecodeError> {
        self.u32().map(Account)
    }

    fn side(&mut self) -> Result<Side, DecodeError> {
        match self.byte()? {
            b'B' => Ok(Side::Buy),
            b'S' => Ok(Side::Sell),
            byte => Err(DecodeError::UnknownSide(byte)),
        }
    }

    fn time_in_force(&mut self) -> Result<TimeInForce, DecodeError> {
        match self.byte()? {
            b'D' => Ok(TimeInForce::Day),
            b'I' => Ok(TimeInForce::ImmediateOrCancel),
            byte => Err(DecodeError::UnknownTimeInForce(byte)),
        }
    }
}
