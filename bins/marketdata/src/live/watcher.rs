use std::collections::VecDeque;
use std::time::Duration;

use super::board::{Board, Stock};
use crate::viewer::NANOS_PER_MILLI;
use crate::wire::{Command, ErrorCode, FeedState, Outgoing, Rejected, Update};

const PENDING_ERRORS: usize = 8;

#[derive(Default)]
pub struct Watcher {
    greeted: bool,
    states: Option<u64>,
    listings: u64,
    selected: Option<(String, u16)>,
    send_stock: bool,
    days: u64,
    find_again: bool,
    trades: u64,
    samples: u64,
    version: u64,
    boundaries: u64,
    changed: bool,
    errors: VecDeque<(ErrorCode, &'static str)>,
}

impl Watcher {
    pub fn handle(&mut self, command: Result<Command, Rejected>, board: &Board) {
        match command {
            Ok(Command::Select { symbol }) => match board.symbols.get(&symbol) {
                Some(&locate) => {
                    self.selected = Some((symbol, locate));
                    self.send_stock = true;
                }
                None => self.refuse(ErrorCode::UnknownSymbol, "no stock has that symbol"),
            },
            Ok(Command::Pause { .. } | Command::Speed { .. } | Command::Restart) => self.refuse(
                ErrorCode::BadMessage,
                "a live market cannot be paused, sped up or restarted",
            ),
            Err(Rejected(reason)) => self.refuse(ErrorCode::BadMessage, reason),
        }
    }

    pub fn messages(&mut self, board: &mut Board, now: Duration) -> Vec<Outgoing> {
        board.advance(now);
        let mut messages = Vec::new();
        if !self.greeted {
            self.greeted = true;
            messages.push(Outgoing::Hello {
                date: board.date.clone(),
            });
        }
        if self.states != Some(board.states) {
            self.states = Some(board.states);
            self.changed = true;
            messages.push(Outgoing::Feed {
                state: board.state,
                date: board.date.clone(),
                reason: board.reason.clone(),
            });
        }
        let settled = matches!(board.state, FeedState::Live | FeedState::Lost);
        if self.days != board.days {
            self.days = board.days;
            self.find_again = true;
            self.samples = 0;
            if let Some((_, locate)) = &mut self.selected {
                *locate = 0;
            }
        }
        if settled && let Some((symbol, locate)) = &mut self.selected {
            let found = board.symbols.get(symbol).copied().unwrap_or(0);
            if std::mem::take(&mut self.find_again) || found != *locate {
                *locate = found;
                self.send_stock = true;
            }
        }
        if settled && self.listings != board.listings {
            self.listings = board.listings;
            messages.push(Outgoing::Instruments {
                symbols: board.symbols.keys().cloned().collect(),
            });
        }
        let errors = self.errors.drain(..);
        messages.extend(errors.map(|(code, message)| Outgoing::Error { code, message }));
        if matches!(board.state, FeedState::Connecting | FeedState::Broken) {
            return messages;
        }
        messages.extend(self.stock(board));
        messages.extend(self.update(board, now));
        messages
    }

    fn stock(&mut self, board: &Board) -> Option<Outgoing> {
        if !std::mem::take(&mut self.send_stock) {
            return None;
        }
        let (symbol, locate) = self.selected.clone()?;
        let stock = board.stocks.get(usize::from(locate));
        if let Some(stock) = stock {
            self.trades = stock.tape.front().map_or(self.trades, |trade| trade.id);
            self.samples = stock.sampled;
        }
        self.changed = true;
        Some(Outgoing::Stock {
            symbol,
            trades: stock
                .map(|stock| stock.tape.iter().copied().collect())
                .unwrap_or_default(),
        })
    }

    fn update(&mut self, board: &Board, now: Duration) -> Option<Outgoing> {
        let locate = self.selected.as_ref().map(|&(_, locate)| locate);
        let stock = locate.and_then(|locate| board.stocks.get(usize::from(locate)));
        let version = stock.map_or(0, |stock| stock.version);
        let news = version != self.version || board.boundaries != self.boundaries;
        if !std::mem::take(&mut self.changed) && !news {
            return None;
        }
        self.version = version;
        self.boundaries = board.boundaries;
        let (bids, asks) = board.depth(locate);
        let mut update = Update {
            time: board.time(now) / NANOS_PER_MILLI,
            paused: false,
            speed: 1,
            seeking: board.state == FeedState::CatchingUp,
            ended: None,
            faults: board.faults(),
            symbol: self.selected.as_ref().map(|(symbol, _)| symbol.clone()),
            last: locate.and_then(|locate| board.last(locate)),
            bids,
            asks,
            trades: Vec::new(),
            samples: Vec::new(),
        };
        if let Some(stock) = stock {
            self.take_new(stock, &mut update);
        }
        Some(Outgoing::Update(update))
    }

    fn take_new(&mut self, stock: &Stock, update: &mut Update) {
        let seen = self.trades;
        let new = stock.tape.iter().take_while(|trade| trade.id > seen);
        update.trades = new.copied().collect();
        if let Some(newest) = update.trades.first() {
            self.trades = newest.id;
        }
        let missed = usize::try_from(stock.sampled - self.samples).unwrap_or(usize::MAX);
        let skip = stock.samples.len().saturating_sub(missed);
        update.samples = stock.samples.iter().skip(skip).cloned().collect();
        self.samples = stock.sampled;
    }

    fn refuse(&mut self, code: ErrorCode, message: &'static str) {
        if self.errors.len() < PENDING_ERRORS {
            self.errors.push_back((code, message));
        }
    }
}
