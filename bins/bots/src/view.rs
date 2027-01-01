use std::collections::BTreeMap;

use openbell_protocol::itch::{Body, Message, Side, Symbol};
use openbell_replay::Market;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Quote {
    pub bid: Option<u64>,
    pub ask: Option<u64>,
    pub last: Option<u64>,
    pub bid_levels: usize,
    pub ask_levels: usize,
}

#[derive(Debug, Default)]
pub struct View {
    market: Market,
    locates: BTreeMap<Symbol, u16>,
    last: BTreeMap<u16, u64>,
    trades: u64,
    refused_before: u64,
}

impl View {
    pub fn new_day(&mut self) {
        *self = Self {
            trades: self.trades,
            refused_before: self.refused(),
            ..Self::default()
        };
    }

    pub fn apply(&mut self, message: &Message) {
        if let Body::StockDirectory { symbol, .. } = message.body {
            self.locates.insert(symbol, message.locate);
        }
        if let Some(trade) = self.market.apply(message) {
            self.last.insert(message.locate, u64::from(trade.price.0));
            self.trades = self.trades.saturating_add(1);
        }
    }

    #[must_use]
    pub fn quote(&self, symbol: Symbol) -> Quote {
        let Some(&locate) = self.locates.get(&symbol) else {
            return Quote::default();
        };
        let last = self.last.get(&locate).copied();
        let Some(book) = self.market.book(locate) else {
            return Quote {
                last,
                ..Quote::default()
            };
        };
        Quote {
            bid: book.best_bid().map(|level| u64::from(level.price.0)),
            ask: book.best_ask().map(|level| u64::from(level.price.0)),
            last,
            bid_levels: book.depth(Side::Buy).count(),
            ask_levels: book.depth(Side::Sell).count(),
        }
    }

    #[must_use]
    pub fn trades(&self) -> u64 {
        self.trades
    }

    #[must_use]
    pub fn refused(&self) -> u64 {
        self.market
            .stats()
            .refused
            .values()
            .map(|refused| refused.count)
            .sum::<u64>()
            + self.refused_before
    }
}
