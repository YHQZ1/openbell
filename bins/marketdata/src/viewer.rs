use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Read};
use std::time::Duration;

use openbell_book::Book;
use openbell_protocol::itch::{Body, Side};
use openbell_replay::Trade;

use crate::replay::Replay;
use crate::wire::{
    Command, DEPTH, End, ErrorCode, LevelPair, Outgoing, Rejected, Sample, TradeRow, Update,
};

pub const MAX_STEP: Duration = Duration::from_millis(100);
pub const MESSAGES_PER_TICK: usize = 200_000;
pub const TAPE: usize = 50;
pub const PENDING_SAMPLES: usize = 4_096;

pub(crate) const SAMPLE_NANOS: u64 = 500_000_000;
pub(crate) const NANOS_PER_MILLI: u64 = 1_000_000;
const PENDING_ERRORS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Speed {
    Normal,
    Fast,
    Fastest,
}

impl Speed {
    fn new(factor: u32) -> Option<Self> {
        match factor {
            1 => Some(Self::Normal),
            10 => Some(Self::Fast),
            100 => Some(Self::Fastest),
            _ => None,
        }
    }

    fn factor(self) -> u32 {
        match self {
            Self::Normal => 1,
            Self::Fast => 10,
            Self::Fastest => 100,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    FirstOrder,
    At(u64),
}

pub(crate) type Depth = (Vec<LevelPair>, Vec<LevelPair>);

#[derive(Default)]
pub(crate) struct Volume {
    pub(crate) bought: u64,
    pub(crate) sold: u64,
    pub(crate) hidden: u64,
}

pub struct Viewer<O, R> {
    open: O,
    replay: Replay<R>,
    start: Start,
    time: u64,
    seeking: bool,
    ended: Option<End>,
    paused: bool,
    speed: Speed,
    tapes: Vec<VecDeque<TradeRow>>,
    next_trade: u64,
    symbols: BTreeMap<String, u16>,
    selected: Option<(String, u16)>,
    next_sample: u64,
    volume: Volume,
    trades: VecDeque<TradeRow>,
    samples: VecDeque<Sample>,
    hello: Option<Option<String>>,
    list_changed: bool,
    list_changing: bool,
    stock_changed: bool,
    errors: VecDeque<(ErrorCode, &'static str)>,
    changed: bool,
}

impl<O, R> Viewer<O, R>
where
    O: FnMut() -> io::Result<R>,
    R: Read,
{
    pub fn new(mut open: O, start: Start, date: Option<String>) -> Self {
        let replay = Replay::new(open());
        Self {
            open,
            replay,
            start,
            time: 0,
            seeking: true,
            ended: None,
            paused: false,
            speed: Speed::Normal,
            tapes: Vec::new(),
            next_trade: 0,
            symbols: BTreeMap::new(),
            selected: None,
            next_sample: 0,
            volume: Volume::default(),
            trades: VecDeque::new(),
            samples: VecDeque::new(),
            hello: Some(date),
            list_changed: false,
            list_changing: false,
            stock_changed: false,
            errors: VecDeque::new(),
            changed: true,
        }
    }

    fn seeking(&self) -> bool {
        self.seeking && self.ended.is_none()
    }

    pub fn handle(&mut self, command: Result<Command, Rejected>) {
        match command {
            Ok(Command::Select { symbol }) => self.select(symbol),
            Ok(Command::Pause { paused }) => {
                self.paused = paused;
                self.changed = true;
            }
            Ok(Command::Speed { speed }) => match Speed::new(speed) {
                Some(speed) => {
                    self.speed = speed;
                    self.changed = true;
                }
                None => self.refuse(ErrorCode::BadMessage, "speed must be 1, 10 or 100"),
            },
            Ok(Command::Restart) => self.restart(),
            Err(Rejected(reason)) => self.refuse(ErrorCode::BadMessage, reason),
        }
    }

    pub fn tick(&mut self, elapsed: Duration) {
        self.list_changing = false;
        if self.ended.is_some() {
            return;
        }
        if self.seeking {
            self.seek();
        } else if !self.paused {
            self.play(elapsed);
        }
    }

    pub fn next_message(&mut self) -> Option<Outgoing> {
        if let Some(date) = self.hello.take() {
            return Some(Outgoing::Hello { date });
        }
        if self.list_changed && !self.list_changing && !self.seeking() {
            self.list_changed = false;
            return Some(Outgoing::Instruments {
                symbols: self.symbols.keys().cloned().collect(),
            });
        }
        if let Some((code, message)) = self.errors.pop_front() {
            return Some(Outgoing::Error { code, message });
        }
        if self.stock_changed {
            self.stock_changed = false;
            let (symbol, locate) = self.selected.clone()?;
            self.trades.clear();
            let tape = self.tapes.get(usize::from(locate));
            return Some(Outgoing::Stock {
                symbol,
                trades: tape.into_iter().flatten().copied().collect(),
            });
        }
        if self.changed {
            self.changed = false;
            return Some(Outgoing::Update(self.update()));
        }
        None
    }

    fn update(&mut self) -> Update {
        let locate = self.selected.as_ref().map(|&(_, locate)| locate);
        let (bids, asks) = self.depth();
        Update {
            time: self.time / NANOS_PER_MILLI,
            paused: self.paused,
            speed: self.speed.factor(),
            seeking: self.seeking(),
            ended: self.ended,
            faults: self.replay.faults(),
            symbol: self.selected.as_ref().map(|(symbol, _)| symbol.clone()),
            last: locate.and_then(|locate| self.last(locate)),
            bids,
            asks,
            trades: self.trades.drain(..).collect(),
            samples: self.samples.drain(..).collect(),
        }
    }

    fn select(&mut self, symbol: String) {
        let Some(&locate) = self.symbols.get(&symbol) else {
            self.refuse(ErrorCode::UnknownSymbol, "no stock has that symbol");
            return;
        };
        self.selected = Some((symbol, locate));
        self.follow_from_now();
    }

    fn arrive(&mut self) {
        self.seeking = false;
        self.list_changing = false;
        if self.selected.is_some() {
            self.follow_from_now();
        }
    }

    fn follow_from_now(&mut self) {
        self.next_sample = (self.time / SAMPLE_NANOS + 1) * SAMPLE_NANOS;
        self.volume = Volume::default();
        self.trades.clear();
        self.samples.clear();
        self.stock_changed = true;
        self.changed = true;
    }

    fn restart(&mut self) {
        self.replay = Replay::new((self.open)());
        self.time = 0;
        self.seeking = true;
        self.ended = None;
        self.paused = false;
        self.tapes.clear();
        self.follow_from_now();
    }

    fn refuse(&mut self, code: ErrorCode, message: &'static str) {
        if self.errors.len() < PENDING_ERRORS {
            self.errors.push_back((code, message));
        }
    }

    fn seek(&mut self) {
        for _ in 0..MESSAGES_PER_TICK {
            let Some(message) = self.replay.peek() else {
                self.finish();
                return;
            };
            let time = message.timestamp;
            let reached = match self.start {
                Start::FirstOrder => matches!(message.body, Body::AddOrder { .. }).then_some(time),
                Start::At(from) => (time > from).then_some(from),
            };
            if let Some(reached) = reached {
                self.time = reached;
                self.arrive();
                break;
            }
            self.time = self.time.max(time);
            self.take_next();
        }
        self.changed = true;
    }

    fn play(&mut self, elapsed: Duration) {
        let step = elapsed.min(MAX_STEP) * self.speed.factor();
        let step = u64::try_from(step.as_nanos()).unwrap_or(u64::MAX);
        let mut target = self.time.saturating_add(step);
        let mut budget = MESSAGES_PER_TICK;
        loop {
            let Some(time) = self.replay.peek().map(|message| message.timestamp) else {
                self.finish();
                return;
            };
            if time > target {
                break;
            }
            if budget == 0 {
                target = self.time;
                break;
            }
            budget -= 1;
            self.sample_until(time);
            self.time = self.time.max(time);
            self.take_next();
        }
        self.sample_until(target);
        self.time = target;
        self.changed = true;
    }

    fn finish(&mut self) {
        if self.seeking {
            self.arrive();
        } else {
            self.sample_until(self.time.saturating_add(1));
        }
        self.ended = self.replay.end();
        self.changed = true;
    }

    fn take_next(&mut self) {
        let Some((message, trade)) = self.replay.apply() else {
            return;
        };
        if let Body::StockDirectory { symbol, .. } = message.body
            && self.symbols.insert(symbol.to_string(), message.locate) != Some(message.locate)
        {
            self.list_changed = true;
            self.list_changing = true;
        }
        if let Some(trade) = trade {
            self.record(message.locate, message.timestamp, trade);
        }
    }

    fn record(&mut self, locate: u16, time: u64, trade: Trade) {
        self.next_trade += 1;
        let row = trade_row(self.next_trade, time, trade);
        let index = usize::from(locate);
        if index >= self.tapes.len() {
            self.tapes.resize_with(index + 1, VecDeque::new);
        }
        push_newest(&mut self.tapes[index], row);
        if self.selected.as_ref().is_some_and(|&(_, at)| at == locate) {
            let volume = match trade.taker {
                Some(Side::Buy) => &mut self.volume.bought,
                Some(Side::Sell) => &mut self.volume.sold,
                None => &mut self.volume.hidden,
            };
            *volume = volume.saturating_add(u64::from(trade.shares));
            push_newest(&mut self.trades, row);
        }
    }

    fn sample_until(&mut self, time: u64) {
        let Some(&(_, locate)) = self.selected.as_ref() else {
            return;
        };
        while self.next_sample < time {
            let (bids, asks) = self.depth();
            let volume = std::mem::take(&mut self.volume);
            if self.samples.len() == PENDING_SAMPLES {
                self.samples.pop_front();
            }
            self.samples.push_back(Sample {
                time: self.next_sample / NANOS_PER_MILLI,
                bids,
                asks,
                last: self.last(locate),
                bought: volume.bought,
                sold: volume.sold,
                hidden: volume.hidden,
            });
            self.next_sample += SAMPLE_NANOS;
        }
    }

    fn last(&self, locate: u16) -> Option<u32> {
        let tape = self.tapes.get(usize::from(locate))?;
        tape.front().map(|trade| trade.price)
    }

    fn depth(&self) -> Depth {
        let selected = self.selected.as_ref();
        depth(selected.and_then(|&(_, locate)| self.replay.market().book(locate)))
    }
}

pub(crate) fn depth(book: Option<&Book>) -> Depth {
    let side = |side| {
        book.into_iter()
            .flat_map(|book| book.depth(side))
            .take(DEPTH)
            .map(|level| (level.price.0, level.shares))
            .collect()
    };
    (side(Side::Buy), side(Side::Sell))
}

pub(crate) fn trade_row(id: u64, time: u64, trade: Trade) -> TradeRow {
    TradeRow {
        id,
        time: time / NANOS_PER_MILLI,
        price: trade.price.0,
        shares: trade.shares,
        taker: trade.taker.map(Into::into),
    }
}

pub(crate) fn push_newest(trades: &mut VecDeque<TradeRow>, row: TradeRow) {
    trades.truncate(TAPE - 1);
    trades.push_front(row);
}
