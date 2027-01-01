use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use openbell_bots::{ExchangeConfig, Plan, Portfolio, symbol};
use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::ouch::{
    CancelReason, ClOrdId, Liquidity, OrderDetails, OrderState, Outbound, RejectReason, TimeInForce,
};

pub(crate) const MARKET: &str = include_str!("../../market.json");

pub(crate) fn plan() -> Plan {
    serde_json::from_str(MARKET).unwrap()
}

pub(crate) fn config(plan: &Plan) -> ExchangeConfig {
    ExchangeConfig::for_plan(plan).unwrap()
}

pub(crate) fn stock() -> Symbol {
    symbol("QUILLFOX").unwrap()
}

pub(crate) fn portfolio(cash: u64, shares: u64) -> Portfolio {
    Portfolio::new(cash, BTreeMap::from([(stock(), shares)]))
}

fn details(request: u32, side: Side, shares: u32, price: u64) -> OrderDetails {
    OrderDetails {
        user_ref: request,
        side,
        quantity: shares,
        symbol: stock(),
        price,
        time_in_force: TimeInForce::Day,
        order_number: u64::from(request),
        state: OrderState::Live,
        cl_ord_id: ClOrdId([b' '; 14]),
    }
}

pub(crate) fn accepted(request: u32, side: Side, shares: u32, price: u64) -> Outbound {
    Outbound::Accepted {
        timestamp: 0,
        order: details(request, side, shares, price),
    }
}

pub(crate) fn replaced(original: u32, request: u32, side: Side, open: u32, price: u64) -> Outbound {
    Outbound::Replaced {
        timestamp: 0,
        orig_user_ref: original,
        order: details(request, side, open, price),
    }
}

pub(crate) fn executed(request: u32, shares: u32, price: u64) -> Outbound {
    Outbound::Executed {
        timestamp: 0,
        user_ref: request,
        quantity: shares,
        price,
        liquidity: Liquidity::Added,
        match_number: 1,
    }
}

pub(crate) fn canceled(request: u32, shares: u32) -> Outbound {
    Outbound::Canceled {
        timestamp: 0,
        user_ref: request,
        quantity: shares,
        reason: CancelReason::UserRequested,
    }
}

pub(crate) fn prevented(request: u32, shares: u32) -> Outbound {
    Outbound::AiqCanceled {
        timestamp: 0,
        user_ref: request,
        decremented: shares,
        prevented: shares,
        price: 0,
    }
}

pub(crate) fn rejected(request: u32) -> Outbound {
    Outbound::Rejected {
        timestamp: 0,
        user_ref: request,
        reason: RejectReason::InsufficientFunds,
        cl_ord_id: ClOrdId([b' '; 14]),
    }
}

pub(crate) fn exchange_program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let mut build = Command::new(env!("CARGO"));
        build.args([
            "build",
            "--package",
            "openbell-exchange",
            "--message-format",
            "json",
        ]);
        if !cfg!(debug_assertions) {
            build.arg("--release");
        }
        let output = build.stderr(Stdio::inherit()).output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|line| line["target"]["name"] == "openbell-exchange")
            .find_map(|line| line["executable"].as_str().map(PathBuf::from))
            .expect("cargo names the program it built")
    })
}
