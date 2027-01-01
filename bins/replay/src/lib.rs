use std::cmp::Ordering;
use std::collections::BTreeMap;

use openbell_book::hash::Fnv1a;
use openbell_book::{Book, BookError, Order};
use openbell_protocol::itch::{Body, Message, Price, Side, Symbol};

const TRADING: u8 = b'T';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub locate: u16,
    pub time: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trade {
    pub price: Price,
    pub shares: u32,
    pub taker: Option<Side>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub count: u64,
    pub first: Option<Place>,
}

impl Tally {
    fn record(&mut self, place: Place) {
        self.count += 1;
        self.first.get_or_insert(place);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Refusal {
    UnknownOrder,
    DuplicateOrder,
    TooManyShares,
    ZeroShares,
}

impl From<BookError> for Refusal {
    fn from(error: BookError) -> Self {
        match error {
            BookError::UnknownOrder(_) => Self::UnknownOrder,
            BookError::DuplicateOrder(_) => Self::DuplicateOrder,
            BookError::TooManyShares { .. } => Self::TooManyShares,
            BookError::ZeroShares(_) => Self::ZeroShares,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused {
    pub count: u64,
    pub first: Place,
    pub error: BookError,
}

#[derive(Debug, Default)]
pub struct Stats {
    pub changes: u64,
    pub executions: u64,
    pub better_than_shown: u64,
    pub out_of_turn: Tally,
    pub locked: Tally,
    pub crossed: Tally,
    pub while_stopped: u64,
    pub refused: BTreeMap<Refusal, Refused>,
}

#[derive(Debug, Default)]
struct Stock {
    symbol: Option<Symbol>,
    stopped: bool,
    book: Book,
}

#[derive(Debug, Default)]
pub struct Market {
    stocks: Vec<Stock>,
    stats: Stats,
}

impl Market {
    pub fn apply(&mut self, message: &Message) -> Option<Trade> {
        let place = Place {
            locate: message.locate,
            time: message.timestamp,
        };
        match message.body {
            Body::StockDirectory { symbol, .. } => {
                stock_at(&mut self.stocks, place.locate).symbol = Some(symbol);
            }
            Body::AddOrder {
                order,
                side,
                shares,
                price,
                ..
            } => {
                self.change(place, |book| {
                    book.add(Order {
                        id: order,
                        side,
                        price,
                        shares,
                    })
                });
            }
            Body::OrderExecuted {
                order,
                shares,
                price,
                printable,
                ..
            } => {
                let trade = self.execute(place, order, shares, price);
                return trade.filter(|_| printable);
            }
            Body::HiddenTrade { shares, price, .. } => {
                return Some(Trade {
                    price,
                    shares,
                    taker: None,
                });
            }
            Body::OrderCancelled { order, shares } => {
                self.change(place, |book| book.reduce(order, shares));
            }
            Body::OrderDeleted { order } => {
                self.change(place, |book| book.delete(order));
            }
            Body::OrderReplaced {
                old,
                new,
                shares,
                price,
            } => {
                self.change(place, |book| book.replace(old, new, shares, price));
            }
            Body::TradingAction { state, .. } => {
                stock_at(&mut self.stocks, place.locate).stopped = state != TRADING;
            }
            Body::SystemEvent { .. } | Body::Other { .. } => {}
        }
        None
    }

    #[must_use]
    pub fn book(&self, locate: u16) -> Option<&Book> {
        self.stocks
            .get(usize::from(locate))
            .map(|stock| &stock.book)
    }

    #[must_use]
    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    #[must_use]
    pub fn symbol(&self, locate: u16) -> Option<Symbol> {
        self.stocks.get(usize::from(locate))?.symbol
    }

    pub fn orders(&self) -> impl Iterator<Item = (u16, Order)> {
        (0..=u16::MAX)
            .zip(&self.stocks)
            .flat_map(|(locate, stock)| {
                [Side::Buy, Side::Sell]
                    .into_iter()
                    .flat_map(|side| stock.book.orders(side))
                    .map(move |order| (locate, order))
            })
    }

    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        let mut hash = Fnv1a::default();
        for (locate, order) in self.orders() {
            let side = match order.side {
                Side::Buy => b'B',
                Side::Sell => b'S',
            };
            hash.write(&locate.to_be_bytes());
            hash.write(&[side]);
            hash.write(&order.price.0.to_be_bytes());
            hash.write(&order.id.to_be_bytes());
            hash.write(&order.shares.to_be_bytes());
        }
        hash.finish()
    }

    fn execute(
        &mut self,
        place: Place,
        order: u64,
        shares: u32,
        price: Option<Price>,
    ) -> Option<Trade> {
        let book = self.book(place.locate);
        let resting = book.and_then(|book| book.get(order));
        let first = resting.and_then(|resting| book?.first(resting.side));
        if !self.change(place, |book| book.reduce(order, shares)) {
            return None;
        }
        self.stats.executions += 1;
        let (resting, first) = (resting?, first?);
        let price = price.unwrap_or(resting.price);
        if first.id != order {
            let better = match resting.side {
                Side::Buy => price > resting.price,
                Side::Sell => price < resting.price,
            };
            if better && first.price == resting.price {
                self.stats.better_than_shown += 1;
            } else {
                self.stats.out_of_turn.record(place);
            }
        }
        Some(Trade {
            price,
            shares,
            taker: Some(match resting.side {
                Side::Buy => Side::Sell,
                Side::Sell => Side::Buy,
            }),
        })
    }

    fn change(
        &mut self,
        place: Place,
        action: impl FnOnce(&mut Book) -> Result<(), BookError>,
    ) -> bool {
        let Stock { stopped, book, .. } = stock_at(&mut self.stocks, place.locate);
        if let Err(error) = action(book) {
            self.stats
                .refused
                .entry(error.into())
                .and_modify(|refused| refused.count += 1)
                .or_insert(Refused {
                    count: 1,
                    first: place,
                    error,
                });
            return false;
        }
        self.stats.changes += 1;
        if let (Some(bid), Some(ask)) = (book.best_bid(), book.best_ask()) {
            match bid.price.cmp(&ask.price) {
                Ordering::Less => {}
                _ if *stopped => self.stats.while_stopped += 1,
                Ordering::Equal => self.stats.locked.record(place),
                Ordering::Greater => self.stats.crossed.record(place),
            }
        }
        true
    }
}

fn stock_at(stocks: &mut Vec<Stock>, locate: u16) -> &mut Stock {
    let index = usize::from(locate);
    if index >= stocks.len() {
        stocks.resize_with(index + 1, Stock::default);
    }
    &mut stocks[index]
}
