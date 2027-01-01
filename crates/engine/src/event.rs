use openbell_book::hash::Fnv1a;
use openbell_protocol::itch::{Body, Message, Side, Symbol};

use crate::command::{Account, ClientOrderId, Command, TimeInForce, side_byte, time_in_force_byte};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Reply(Reply),
    Feed(Message),
    Refused {
        command: Command,
        reason: SetupError,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub account: Account,
    pub time: u64,
    pub body: ReplyBody,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyBody {
    Accepted {
        request: u32,
        order: u64,
        side: Side,
        shares: u32,
        symbol: Symbol,
        price: u64,
        time_in_force: TimeInForce,
        client_order_id: ClientOrderId,
    },
    Replaced {
        original: u32,
        request: u32,
        order: u64,
        side: Side,
        shares: u32,
        open: u32,
        symbol: Symbol,
        price: u64,
        time_in_force: TimeInForce,
        client_order_id: ClientOrderId,
    },
    Cancelled {
        request: u32,
        order: u64,
        shares: u32,
        reason: CancelReason,
    },
    SelfTradePrevented {
        request: u32,
        order: u64,
        shares: u32,
        prevented: u32,
        price: u64,
    },
    Executed {
        request: u32,
        order: u64,
        shares: u32,
        price: u64,
        liquidity: Liquidity,
        match_number: u64,
    },
    Rejected {
        request: u32,
        reason: RejectReason,
        client_order_id: ClientOrderId,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Liquidity {
    Added,
    Removed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelReason {
    Requested,
    ImmediateOrCancel,
    MarketClosed,
    InvalidReplace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectReason {
    UnknownAccount,
    UnknownStock,
    MarketNotOpen,
    InvalidSize,
    InvalidPrice,
    NotEnoughCash,
    NotEnoughShares,
    Unsupported(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupError {
    StockExists,
    TooManyStocks,
    AccountExists,
    UnknownAccount,
    UnknownStock,
    TooMuch,
    MarketAlreadyOpened,
    MarketNotOpen,
}

impl Event {
    pub(crate) fn add_to(&self, hash: &mut Fnv1a) {
        match *self {
            Self::Reply(reply) => {
                hash.write(b"R");
                hash.write(&reply.account.0.to_be_bytes());
                hash.write(&reply.time.to_be_bytes());
                add_body(&reply.body, hash);
            }
            Self::Feed(message) => {
                hash.write(b"F");
                add_message(&message, hash);
            }
            Self::Refused { command, reason } => {
                let mut bytes = Vec::new();
                command.encode(&mut bytes);
                hash.write(b"X");
                hash.write(&[reason as u8]);
                hash.write(&bytes);
            }
        }
    }
}

fn add_body(body: &ReplyBody, hash: &mut Fnv1a) {
    match *body {
        ReplyBody::Accepted {
            request,
            order,
            side,
            shares,
            symbol,
            price,
            time_in_force,
            client_order_id,
        } => {
            hash.write(b"A");
            hash.write(&request.to_be_bytes());
            hash.write(&order.to_be_bytes());
            hash.write(&[side_byte(side), time_in_force_byte(time_in_force)]);
            hash.write(&shares.to_be_bytes());
            hash.write(&symbol.0);
            hash.write(&price.to_be_bytes());
            hash.write(&client_order_id.0);
        }
        ReplyBody::Replaced {
            original,
            request,
            order,
            side,
            shares,
            open,
            symbol,
            price,
            time_in_force,
            client_order_id,
        } => {
            hash.write(b"U");
            hash.write(&original.to_be_bytes());
            hash.write(&request.to_be_bytes());
            hash.write(&order.to_be_bytes());
            hash.write(&[side_byte(side), time_in_force_byte(time_in_force)]);
            hash.write(&shares.to_be_bytes());
            hash.write(&open.to_be_bytes());
            hash.write(&symbol.0);
            hash.write(&price.to_be_bytes());
            hash.write(&client_order_id.0);
        }
        ReplyBody::Cancelled {
            request,
            order,
            shares,
            reason,
        } => {
            hash.write(b"C");
            hash.write(&request.to_be_bytes());
            hash.write(&order.to_be_bytes());
            hash.write(&shares.to_be_bytes());
            hash.write(&[reason as u8]);
        }
        ReplyBody::SelfTradePrevented {
            request,
            order,
            shares,
            prevented,
            price,
        } => {
            hash.write(b"Q");
            hash.write(&request.to_be_bytes());
            hash.write(&order.to_be_bytes());
            hash.write(&shares.to_be_bytes());
            hash.write(&prevented.to_be_bytes());
            hash.write(&price.to_be_bytes());
        }
        ReplyBody::Executed {
            request,
            order,
            shares,
            price,
            liquidity,
            match_number,
        } => {
            hash.write(b"E");
            hash.write(&request.to_be_bytes());
            hash.write(&order.to_be_bytes());
            hash.write(&shares.to_be_bytes());
            hash.write(&price.to_be_bytes());
            hash.write(&[liquidity as u8]);
            hash.write(&match_number.to_be_bytes());
        }
        ReplyBody::Rejected {
            request,
            reason,
            client_order_id,
        } => {
            let (kind, code) = match reason {
                RejectReason::UnknownAccount => (0, 0),
                RejectReason::UnknownStock => (1, 0),
                RejectReason::MarketNotOpen => (2, 0),
                RejectReason::InvalidSize => (3, 0),
                RejectReason::InvalidPrice => (4, 0),
                RejectReason::NotEnoughCash => (5, 0),
                RejectReason::NotEnoughShares => (6, 0),
                RejectReason::Unsupported(code) => (7, code),
            };
            hash.write(b"J");
            hash.write(&request.to_be_bytes());
            hash.write(&[kind]);
            hash.write(&code.to_be_bytes());
            hash.write(&client_order_id.0);
        }
    }
}

fn add_message(message: &Message, hash: &mut Fnv1a) {
    hash.write(&message.locate.to_be_bytes());
    hash.write(&message.tracking.to_be_bytes());
    hash.write(&message.timestamp.to_be_bytes());
    match message.body {
        Body::SystemEvent { code } => hash.write(&[b'S', code]),
        Body::StockDirectory { symbol, round_lot } => {
            hash.write(b"R");
            hash.write(&symbol.0);
            hash.write(&round_lot.to_be_bytes());
        }
        Body::AddOrder {
            order,
            side,
            shares,
            symbol,
            price,
            firm: None,
        } => {
            hash.write(b"A");
            hash.write(&order.to_be_bytes());
            hash.write(&[side_byte(side)]);
            hash.write(&shares.to_be_bytes());
            hash.write(&symbol.0);
            hash.write(&price.0.to_be_bytes());
        }
        Body::OrderExecuted {
            order,
            shares,
            match_number,
            price: None,
            printable: true,
        } => {
            hash.write(b"E");
            hash.write(&order.to_be_bytes());
            hash.write(&shares.to_be_bytes());
            hash.write(&match_number.to_be_bytes());
        }
        Body::OrderCancelled { order, shares } => {
            hash.write(b"X");
            hash.write(&order.to_be_bytes());
            hash.write(&shares.to_be_bytes());
        }
        Body::OrderDeleted { order } => {
            hash.write(b"D");
            hash.write(&order.to_be_bytes());
        }
        Body::OrderReplaced {
            old,
            new,
            shares,
            price,
        } => {
            hash.write(b"U");
            hash.write(&old.to_be_bytes());
            hash.write(&new.to_be_bytes());
            hash.write(&shares.to_be_bytes());
            hash.write(&price.0.to_be_bytes());
        }
        other => unreachable!("the engine never sends {other:?}"),
    }
}
