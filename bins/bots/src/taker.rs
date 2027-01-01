use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::ouch::{Inbound, TimeInForce};

use crate::portfolio::Portfolio;
use crate::rng::Rng;
use crate::view::View;

const CENT: u64 = 100;
const ACTS_ONE_IN: u64 = 12;
const LARGE_ONE_IN: u64 = 12;
const SLACK_CENTS: i64 = 3;
const LEAN_PERCENT: i64 = 40;

#[derive(Clone, Copy, Debug)]
struct Wanted {
    symbol: Symbol,
    usual_shares: u64,
}

pub struct Taker {
    rng: Rng,
    stocks: Vec<Wanted>,
}

impl Taker {
    #[must_use]
    pub fn new(seed: u64, stocks: impl IntoIterator<Item = (Symbol, u64)>) -> Self {
        Self {
            rng: Rng::new(seed),
            stocks: stocks
                .into_iter()
                .map(|(symbol, usual_shares)| Wanted {
                    symbol,
                    usual_shares,
                })
                .collect(),
        }
    }

    pub fn step(&mut self, view: &View, portfolio: &mut Portfolio) -> Vec<Inbound> {
        let mut requests = Vec::new();
        for stock in &self.stocks {
            if !self.rng.one_in(ACTS_ONE_IN) || portfolio.waiting_for(stock.symbol) {
                continue;
            }
            let buying = self.rng.between(0, 99)
                < buy_percent(stock.usual_shares, portfolio.shares(stock.symbol));
            let size = if self.rng.one_in(LARGE_ONE_IN) {
                self.rng.between(5, 15) * 100
            } else {
                self.rng.between(1, 20) * 10
            };
            let slack = u64::try_from(self.rng.between(0, SLACK_CENTS)).unwrap_or(0) * CENT;
            let quote = view.quote(stock.symbol);
            let (side, price) = if buying {
                (Side::Buy, quote.ask.map(|ask| ask.saturating_add(slack)))
            } else {
                (
                    Side::Sell,
                    quote.bid.map(|bid| bid.saturating_sub(slack).max(CENT)),
                )
            };
            let Some(price) = price else {
                continue;
            };
            let size = u32::try_from(size).unwrap_or(0);
            requests.extend(portfolio.enter(stock.symbol, side, size, price, TimeInForce::Ioc));
        }
        requests
    }
}

fn buy_percent(usual: u64, held: u64) -> i64 {
    let usual = i64::try_from(usual.max(1)).unwrap_or(i64::MAX);
    let held = i64::try_from(held).unwrap_or(i64::MAX);
    let short = usual.saturating_sub(held).saturating_mul(100) / usual;
    50 + short.clamp(-LEAN_PERCENT, LEAN_PERCENT)
}
