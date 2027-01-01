use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use openbell_protocol::itch::{self, Body, Message, Side};
use openbell_replay::{Market, Trade};

use crate::viewer::{NANOS_PER_MILLI, SAMPLE_NANOS, Volume, depth, push_newest, trade_row};
use crate::wire::{FeedState, Sample, TradeRow};

pub const KEPT_SAMPLES: usize = 256;

#[derive(Default)]
pub(super) struct Stock {
    pub(super) tape: VecDeque<TradeRow>,
    pub(super) samples: VecDeque<Sample>,
    pub(super) sampled: u64,
    pub(super) version: u64,
    volume: Volume,
}

#[derive(Default)]
pub struct Board {
    pub(super) market: Market,
    pub(super) stocks: Vec<Stock>,
    pub(super) symbols: BTreeMap<String, u16>,
    pub(super) listings: u64,
    pub(super) state: FeedState,
    pub(super) states: u64,
    pub(super) reason: Option<String>,
    pub(super) date: Option<String>,
    pub(super) boundaries: u64,
    pub(super) days: u64,
    behind: u64,
    trades: u64,
    unreadable: u64,
    exchange_time: u64,
    read_at: Duration,
    next_sample: u64,
}

impl Board {
    pub fn new_day(&mut self) {
        *self = Self {
            state: self.state,
            states: self.states,
            listings: self.listings + 1,
            boundaries: self.boundaries,
            trades: self.trades,
            days: self.days + 1,
            ..Self::default()
        };
    }

    pub fn joined(&mut self, session: &[u8], behind: u64, now: Duration) {
        self.date = session_date(session);
        self.behind = behind;
        self.change_to(FeedState::CatchingUp);
        if behind == 0 {
            self.go_live(now);
        }
    }

    pub fn message(&mut self, bytes: &[u8], now: Duration) {
        match itch::parse(bytes) {
            Ok(message) => self.apply(&message, now),
            Err(_) => self.unreadable += 1,
        }
        if self.state == FeedState::CatchingUp {
            self.behind = self.behind.saturating_sub(1);
            if self.behind == 0 {
                self.go_live(now);
            }
        }
    }

    pub fn lost(&mut self, now: Duration) {
        self.advance(now);
        self.exchange_time = self.time(now);
        self.change_to(FeedState::Lost);
    }

    pub fn failed(&mut self, reason: String) {
        *self = Self {
            reason: Some(reason),
            date: self.date.take(),
            states: self.states,
            listings: self.listings + 1,
            days: self.days,
            ..Self::default()
        };
        self.change_to(FeedState::Broken);
    }

    pub(super) fn advance(&mut self, now: Duration) {
        if self.state == FeedState::Live {
            self.sample_until(self.time(now));
        }
    }

    pub(super) fn time(&self, now: Duration) -> u64 {
        if self.state != FeedState::Live {
            return self.exchange_time;
        }
        let since = now.saturating_sub(self.read_at).as_nanos();
        self.exchange_time
            .saturating_add(u64::try_from(since).unwrap_or(u64::MAX))
    }

    pub(super) fn faults(&self) -> u64 {
        let refused = self.market.stats().refused.values();
        self.unreadable + refused.map(|refused| refused.count).sum::<u64>()
    }

    pub(super) fn depth(&self, locate: Option<u16>) -> crate::viewer::Depth {
        depth(locate.and_then(|locate| self.market.book(locate)))
    }

    pub(super) fn last(&self, locate: u16) -> Option<u32> {
        let stock = self.stocks.get(usize::from(locate))?;
        stock.tape.front().map(|trade| trade.price)
    }

    fn change_to(&mut self, state: FeedState) {
        self.state = state;
        self.states += 1;
    }

    fn go_live(&mut self, now: Duration) {
        self.read_at = now;
        self.next_sample = (self.exchange_time / SAMPLE_NANOS + 1) * SAMPLE_NANOS;
        for stock in &mut self.stocks {
            stock.volume = Volume::default();
        }
        self.change_to(FeedState::Live);
    }

    fn apply(&mut self, message: &Message, now: Duration) {
        if self.state == FeedState::Live {
            self.sample_until(message.timestamp);
            if message.timestamp > self.time(now) {
                self.exchange_time = message.timestamp;
                self.read_at = now;
            }
        } else {
            self.exchange_time = self.exchange_time.max(message.timestamp);
        }
        let trade = self.market.apply(message);
        if let Body::StockDirectory { symbol, .. } = message.body
            && self.symbols.insert(symbol.to_string(), message.locate) != Some(message.locate)
        {
            self.listings += 1;
        }
        let stock = self.stock_at(message.locate);
        stock.version += 1;
        if let Some(trade) = trade {
            self.record(message.locate, message.timestamp, trade);
        }
    }

    fn record(&mut self, locate: u16, time: u64, trade: Trade) {
        self.trades += 1;
        let row = trade_row(self.trades, time, trade);
        let stock = self.stock_at(locate);
        let volume = match trade.taker {
            Some(Side::Buy) => &mut stock.volume.bought,
            Some(Side::Sell) => &mut stock.volume.sold,
            None => &mut stock.volume.hidden,
        };
        *volume = volume.saturating_add(u64::from(trade.shares));
        push_newest(&mut stock.tape, row);
    }

    fn stock_at(&mut self, locate: u16) -> &mut Stock {
        let index = usize::from(locate);
        if index >= self.stocks.len() {
            self.stocks.resize_with(index + 1, Stock::default);
        }
        &mut self.stocks[index]
    }

    fn sample_until(&mut self, time: u64) {
        let kept = KEPT_SAMPLES as u64 * SAMPLE_NANOS;
        if time.saturating_sub(self.next_sample) > kept {
            self.next_sample = (time - kept) / SAMPLE_NANOS * SAMPLE_NANOS;
        }
        while self.next_sample < time {
            self.sample();
            self.next_sample += SAMPLE_NANOS;
        }
    }

    fn sample(&mut self) {
        self.boundaries += 1;
        for &locate in self.symbols.values() {
            let (bids, asks) = depth(self.market.book(locate));
            let stock = &mut self.stocks[usize::from(locate)];
            let volume = std::mem::take(&mut stock.volume);
            if stock.samples.len() == KEPT_SAMPLES {
                stock.samples.pop_front();
            }
            stock.samples.push_back(Sample {
                time: self.next_sample / NANOS_PER_MILLI,
                bids,
                asks,
                last: stock.tape.front().map(|trade| trade.price),
                bought: volume.bought,
                sold: volume.sold,
                hidden: volume.hidden,
            });
            stock.sampled += 1;
        }
    }
}

fn session_date(session: &[u8]) -> Option<String> {
    let day = std::str::from_utf8(session).ok()?.strip_prefix("OB")?;
    if day.len() != 8 || !day.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(format!("{}-{}-{}", &day[..4], &day[4..6], &day[6..]))
}
