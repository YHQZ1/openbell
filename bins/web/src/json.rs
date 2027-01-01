use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::ouch::{CancelReason, RejectReason};
use serde_json::{Value, json};

use crate::portfolio::{Account, Change, Click, ClickId, Order, What};

pub(crate) fn owner(account: u32) -> u32 {
    account & !1
}

pub(crate) fn is_browser(account: u32) -> bool {
    account == owner(account)
}

fn kind(account: u32) -> &'static str {
    if is_browser(account) {
        "browser"
    } else {
        "bot"
    }
}

fn symbol(symbol: Symbol) -> String {
    String::from_utf8_lossy(symbol.0.trim_ascii_end()).into_owned()
}

fn side(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

fn rejected_because(reason: RejectReason) -> &'static str {
    match reason {
        RejectReason::DestinationClosed => "market_closed",
        RejectReason::InvalidQuantity => "invalid_quantity",
        RejectReason::InvalidSymbol => "unknown_stock",
        RejectReason::InvalidPrice => "invalid_price",
        RejectReason::InsufficientFunds => "not_enough_money_or_shares",
        RejectReason::InvalidDisplay | RejectReason::InvalidSide | RejectReason::Other => "other",
    }
}

fn cancelled_because(reason: CancelReason) -> &'static str {
    match reason {
        CancelReason::Closed => "market_closed",
        CancelReason::ImmediateOrCancel => "nothing_left_to_trade",
        CancelReason::SelfMatchPrevention => "would_trade_with_yourself",
        CancelReason::UserRequested => "asked",
    }
}

pub(crate) fn order(order: &Order) -> Value {
    json!({
        "number": order.number,
        "symbol": symbol(order.symbol),
        "side": side(order.side),
        "price": order.price,
        "shares": order.shares,
        "open": order.open,
        "filled": order.filled,
        "state": if order.open > 0 { "waiting" } else { "done" },
    })
}

pub(crate) fn clicked(click: Click, details: Option<Order>) -> Value {
    match click {
        Click::Accepted(_) => json!({
            "status": "accepted",
            "order": details.as_ref().map(order),
        }),
        Click::Rejected(reason) => json!({
            "status": "rejected",
            "reason": rejected_because(reason),
        }),
    }
}

pub(crate) fn change(account: u32, change: &Change) -> Value {
    let mut value = json!({
        "type": "order",
        "account": kind(account),
        "number": change.number,
        "click": change.click.map(ClickId::text),
        "order": change.order.as_ref().map(order),
    });
    let (what, more) = match change.what {
        What::Accepted => ("accepted", json!({})),
        What::Replaced => ("replaced", json!({})),
        What::Filled { shares, price } => ("filled", json!({"shares": shares, "price": price})),
        What::Cancelled { shares, reason } => (
            "cancelled",
            json!({"shares": shares, "reason": cancelled_because(reason)}),
        ),
        What::Rejected(reason) => ("rejected", json!({"reason": rejected_because(reason)})),
    };
    value["what"] = what.into();
    if let (Some(value), Value::Object(more)) = (value.as_object_mut(), more) {
        value.extend(more);
    }
    value
}

pub(crate) fn account(number: u32, account: &Account) -> Value {
    json!({
        "account": number,
        "cash": account.cash(),
        "cash_set_aside": account.cash_set_aside(),
        "shares": account
            .holdings()
            .map(|(name, shares)| {
                json!({
                    "symbol": symbol(name),
                    "shares": shares,
                    "set_aside": account.shares_set_aside(name),
                })
            })
            .collect::<Vec<_>>(),
        "orders": account.waiting().map(order).collect::<Vec<_>>(),
        "trades": account
            .trades()
            .map(|trade| {
                json!({
                    "order": trade.order,
                    "symbol": symbol(trade.symbol),
                    "side": side(trade.side),
                    "shares": trade.shares,
                    "price": trade.price,
                    "time": trade.time,
                })
            })
            .collect::<Vec<_>>(),
    })
}
