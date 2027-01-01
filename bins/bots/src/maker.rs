use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::ouch::{Inbound, TimeInForce};

use crate::portfolio::{Portfolio, Working};
use crate::rng::Rng;
use crate::view::View;

const CENT: i64 = 100;
const LEVELS: i64 = 5;
const HALF_SPREAD: i64 = 2 * CENT;
const BETWEEN_LEVELS: i64 = 2 * CENT;
const CLOSE_ENOUGH: u64 = 100;
const LOT: i64 = 100;
const WANDER: i64 = 2;
const FOLLOW: i64 = 8;
const PULL: i64 = 256;
const BAND_PERCENT: i64 = 10;
const SHARES_PER_CENT_OF_LEAN: i64 = 500;
const MOST_LEAN: i64 = 20 * CENT;
const RESTING_ONE_IN: u64 = 3;

#[derive(Clone, Copy, Debug)]
struct Quoting {
    symbol: Symbol,
    reference: i64,
    usual_shares: u64,
    fair: i64,
}

pub struct Maker {
    rng: Rng,
    stocks: Vec<Quoting>,
}

impl Maker {
    #[must_use]
    pub fn new(seed: u64, stocks: impl IntoIterator<Item = (Symbol, u64, u64)>) -> Self {
        Self {
            rng: Rng::new(seed),
            stocks: stocks
                .into_iter()
                .map(|(symbol, reference, usual_shares)| {
                    let reference = i64::try_from(reference).unwrap_or(i64::MAX / 2);
                    Quoting {
                        symbol,
                        reference,
                        usual_shares,
                        fair: reference,
                    }
                })
                .collect(),
        }
    }

    pub fn step(&mut self, view: &View, portfolio: &mut Portfolio) -> Vec<Inbound> {
        let mut requests = Vec::new();
        for stock in &mut self.stocks {
            if !self.rng.one_in(RESTING_ONE_IN) {
                continue;
            }
            stock.fair = next_fair(&mut self.rng, stock, view.quote(stock.symbol).last);
            let center = stock.fair + lean(stock.usual_shares, portfolio.shares(stock.symbol));
            let center = center - center % CENT;
            for side in [Side::Buy, Side::Sell] {
                quote_side(&mut self.rng, portfolio, stock, side, center, &mut requests);
            }
        }
        requests
    }
}

fn next_fair(rng: &mut Rng, stock: &Quoting, last: Option<u64>) -> i64 {
    let mut fair = stock.fair / CENT + rng.between(-WANDER, WANDER);
    if let Some(last) = last.and_then(|last| i64::try_from(last).ok()) {
        fair += (last / CENT - fair) / FOLLOW;
    }
    let reference = stock.reference / CENT;
    fair += (reference - fair) / PULL;
    let band = reference * BAND_PERCENT / 100;
    fair.clamp(reference - band, reference + band) * CENT
}

fn lean(usual: u64, held: u64) -> i64 {
    let spare = i64::try_from(held)
        .unwrap_or(i64::MAX)
        .saturating_sub(i64::try_from(usual).unwrap_or(i64::MAX));
    (-(spare / SHARES_PER_CENT_OF_LEAN).saturating_mul(CENT)).clamp(-MOST_LEAN, MOST_LEAN)
}

fn quote_side(
    rng: &mut Rng,
    portfolio: &mut Portfolio,
    stock: &Quoting,
    side: Side,
    center: i64,
    requests: &mut Vec<Inbound>,
) {
    let mut spare = portfolio.working(stock.symbol, side);
    let mut missing = Vec::new();
    for level in 0..LEVELS {
        let away = HALF_SPREAD + level * BETWEEN_LEVELS;
        let price = match side {
            Side::Buy => center - away,
            Side::Sell => center + away,
        };
        let Ok(price) = u64::try_from(price) else {
            continue;
        };
        if price == 0 {
            continue;
        }
        let size = u32::try_from(rng.between(1, level + 2) * LOT).unwrap_or(0);
        let kept = spare.iter().position(|order| {
            order.price.abs_diff(price) <= CLOSE_ENOUGH && order.open >= size / 4
        });
        match kept {
            Some(found) => {
                spare.remove(found);
            }
            None => missing.push((price, size)),
        }
    }
    let on_the_way = spare.iter().filter(|order| order.request.is_none()).count();
    missing.truncate(missing.len().saturating_sub(on_the_way));
    spare.retain(|order| order.request.is_some());
    spare.sort_by_key(|order| order.price);
    if side == Side::Buy {
        spare.reverse();
    }
    let mut spare = spare.into_iter();
    for (price, size) in missing {
        let request = match spare.next() {
            Some(Working {
                request: Some(old), ..
            }) => portfolio.replace(old, size, price),
            _ => portfolio.enter(stock.symbol, side, size, price, TimeInForce::Day),
        };
        requests.extend(request);
    }
    for order in spare {
        requests.extend(order.request.and_then(|old| portfolio.cancel(old)));
    }
}
