use std::collections::BTreeMap;
use std::fmt;

use openbell_protocol::itch::{Price, Symbol};

use crate::view::Quote;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StockHealth {
    pub samples: u64,
    pub not_two_sided: u64,
    pub longest_not_two_sided: u64,
    pub widest_spread: u64,
    pub lowest_last: Option<u64>,
    pub highest_last: Option<u64>,
    pub fewest_levels: Option<usize>,
    pub now: Quote,
    run_not_two_sided: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holdings {
    pub lowest_cash: u64,
    pub lowest_shares: u64,
    pub highest_shares: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Health {
    pub stocks: BTreeMap<Symbol, StockHealth>,
    pub bots: BTreeMap<String, Holdings>,
    pub requests: u64,
    pub replies: u64,
    pub rejected: u64,
    pub resent: u64,
    pub logins: u64,
    pub trades: u64,
}

impl Health {
    pub fn holding(&mut self, name: &str, cash: u64, shares: impl Iterator<Item = u64>) {
        for shares in shares {
            let held = self.bots.entry(name.to_owned()).or_insert(Holdings {
                lowest_cash: cash,
                lowest_shares: shares,
                highest_shares: shares,
            });
            held.lowest_cash = held.lowest_cash.min(cash);
            held.lowest_shares = held.lowest_shares.min(shares);
            held.highest_shares = held.highest_shares.max(shares);
        }
    }

    pub fn sample(&mut self, symbol: Symbol, quote: Quote) {
        let stock = self.stocks.entry(symbol).or_default();
        stock.now = quote;
        if stock.samples == 0 && (quote.bid.is_none() || quote.ask.is_none()) {
            return;
        }
        if let Some(last) = quote.last {
            stock.lowest_last = Some(stock.lowest_last.map_or(last, |low| low.min(last)));
            stock.highest_last = Some(stock.highest_last.map_or(last, |high| high.max(last)));
        }
        stock.samples += 1;
        match (quote.bid, quote.ask) {
            (Some(bid), Some(ask)) => {
                stock.run_not_two_sided = 0;
                stock.widest_spread = stock.widest_spread.max(ask.saturating_sub(bid));
                let levels = quote.bid_levels.min(quote.ask_levels);
                stock.fewest_levels =
                    Some(stock.fewest_levels.map_or(levels, |few| few.min(levels)));
            }
            _ => {
                stock.not_two_sided += 1;
                stock.run_not_two_sided += 1;
                stock.longest_not_two_sided =
                    stock.longest_not_two_sided.max(stock.run_not_two_sided);
            }
        }
    }
}

fn money(price: Option<u64>) -> String {
    price
        .and_then(|price| u32::try_from(price).ok())
        .map_or_else(|| "-".into(), |price| Price(price).to_string())
}

impl fmt::Display for Health {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "{} requests, {} replies, {} trades, {} rejected, {} resent, {} logins",
            self.requests, self.replies, self.trades, self.rejected, self.resent, self.logins
        )?;
        for (symbol, stock) in &self.stocks {
            writeln!(
                f,
                "{:<8} {} / {}  last {} in {}..{}  widest spread {}  levels {}/{} fewest {}  \
                 not two-sided {} of {} (longest {})",
                symbol.to_string(),
                money(stock.now.bid),
                money(stock.now.ask),
                money(stock.now.last),
                money(stock.lowest_last),
                money(stock.highest_last),
                money(Some(stock.widest_spread)),
                stock.now.bid_levels,
                stock.now.ask_levels,
                stock.fewest_levels.unwrap_or(0),
                stock.not_two_sided,
                stock.samples,
                stock.longest_not_two_sided,
            )?;
        }
        for (name, held) in &self.bots {
            writeln!(
                f,
                "{name:<8} lowest cash ${}  shares of a stock {}..{}",
                held.lowest_cash / 10_000,
                held.lowest_shares,
                held.highest_shares,
            )?;
        }
        Ok(())
    }
}
