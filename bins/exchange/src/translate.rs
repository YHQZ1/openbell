use openbell_engine::{
    Account, CancelReason, ClientOrderId, Command, Liquidity, RejectReason, Reply, ReplyBody,
    TimeInForce,
};
use openbell_protocol::ouch::{self, ClOrdId, Decoded, Inbound, OrderDetails, Outbound};

pub(crate) fn command(
    account: Account,
    message: &[u8],
) -> Result<Option<Command>, ouch::DecodeError> {
    Ok(match Inbound::decode(message)? {
        Decoded::Supported(Inbound::Enter(order)) => Some(Command::Enter {
            account,
            request: order.user_ref,
            side: order.side,
            shares: order.quantity,
            symbol: order.symbol,
            price: order.price,
            time_in_force: from_wire(order.time_in_force),
            client_order_id: ClientOrderId(order.cl_ord_id.0),
        }),
        Decoded::Supported(Inbound::Replace(order)) => Some(Command::Replace {
            account,
            original: order.orig_user_ref,
            request: order.user_ref,
            shares: order.quantity,
            price: order.price,
            time_in_force: from_wire(order.time_in_force),
            client_order_id: ClientOrderId(order.cl_ord_id.0),
        }),
        Decoded::Supported(Inbound::Cancel(cancel)) => Some(Command::Cancel {
            account,
            request: cancel.user_ref,
            shares: cancel.quantity,
        }),
        Decoded::Unsupported {
            user_ref,
            cl_ord_id,
            reason,
        } => Some(Command::Refuse {
            account,
            request: user_ref,
            reason: reason.code(),
            client_order_id: ClientOrderId(cl_ord_id.0),
        }),
        Decoded::UnsupportedCancel { .. } => None,
    })
}

pub(crate) fn outbound(reply: &Reply) -> Outbound {
    let timestamp = reply.time;
    match reply.body {
        ReplyBody::Accepted {
            request,
            order,
            side,
            shares,
            symbol,
            price,
            time_in_force,
            client_order_id,
        } => Outbound::Accepted {
            timestamp,
            order: OrderDetails {
                user_ref: request,
                side,
                quantity: shares,
                symbol,
                price,
                time_in_force: to_wire(time_in_force),
                order_number: order,
                state: ouch::OrderState::Live,
                cl_ord_id: ClOrdId(client_order_id.0),
            },
        },
        ReplyBody::Replaced {
            original,
            request,
            order,
            side,
            shares: _,
            open,
            symbol,
            price,
            time_in_force,
            client_order_id,
        } => Outbound::Replaced {
            timestamp,
            orig_user_ref: original,
            order: OrderDetails {
                user_ref: request,
                side,
                quantity: open,
                symbol,
                price,
                time_in_force: to_wire(time_in_force),
                order_number: order,
                state: ouch::OrderState::Live,
                cl_ord_id: ClOrdId(client_order_id.0),
            },
        },
        ReplyBody::Cancelled {
            request,
            order: _,
            shares,
            reason,
        } => Outbound::Canceled {
            timestamp,
            user_ref: request,
            quantity: shares,
            reason: match reason {
                CancelReason::Requested | CancelReason::InvalidReplace => {
                    ouch::CancelReason::UserRequested
                }
                CancelReason::ImmediateOrCancel => ouch::CancelReason::ImmediateOrCancel,
                CancelReason::MarketClosed => ouch::CancelReason::Closed,
            },
        },
        ReplyBody::SelfTradePrevented {
            request,
            order: _,
            shares,
            prevented,
            price,
        } => Outbound::AiqCanceled {
            timestamp,
            user_ref: request,
            decremented: shares,
            prevented,
            price,
        },
        ReplyBody::Executed {
            request,
            order: _,
            shares,
            price,
            liquidity,
            match_number,
        } => Outbound::Executed {
            timestamp,
            user_ref: request,
            quantity: shares,
            price,
            liquidity: match liquidity {
                Liquidity::Added => ouch::Liquidity::Added,
                Liquidity::Removed => ouch::Liquidity::Removed,
            },
            match_number,
        },
        ReplyBody::Rejected {
            request,
            reason,
            client_order_id,
        } => Outbound::Rejected {
            timestamp,
            user_ref: request,
            reason: match reason {
                RejectReason::UnknownAccount => ouch::RejectReason::Other,
                RejectReason::UnknownStock => ouch::RejectReason::InvalidSymbol,
                RejectReason::MarketNotOpen => ouch::RejectReason::DestinationClosed,
                RejectReason::InvalidSize => ouch::RejectReason::InvalidQuantity,
                RejectReason::InvalidPrice => ouch::RejectReason::InvalidPrice,
                RejectReason::NotEnoughCash | RejectReason::NotEnoughShares => {
                    ouch::RejectReason::InsufficientFunds
                }
                RejectReason::Unsupported(code) => {
                    ouch::RejectReason::from_code(code).unwrap_or(ouch::RejectReason::Other)
                }
            },
            cl_ord_id: ClOrdId(client_order_id.0),
        },
    }
}

fn from_wire(time_in_force: ouch::TimeInForce) -> TimeInForce {
    match time_in_force {
        ouch::TimeInForce::Day => TimeInForce::Day,
        ouch::TimeInForce::Ioc => TimeInForce::ImmediateOrCancel,
    }
}

fn to_wire(time_in_force: TimeInForce) -> ouch::TimeInForce {
    match time_in_force {
        TimeInForce::Day => ouch::TimeInForce::Day,
        TimeInForce::ImmediateOrCancel => ouch::TimeInForce::Ioc,
    }
}
