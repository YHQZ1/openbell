use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use openbell_protocol::itch::{self, Body, Side, Symbol};
use openbell_replay::Market;
use tokio::sync::mpsc;

use crate::config::LinkConfig;
use crate::link::{self, Heard, Wire};
use crate::say;

const WAITING: usize = 1_024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NoPrice {
    Away,
    UnknownStock,
    NobodyThere,
}

#[derive(Default)]
struct Books {
    connected: bool,
    behind: u64,
    market: Market,
    stocks: BTreeMap<Symbol, u16>,
}

impl Books {
    fn live(&self) -> bool {
        self.connected && self.behind == 0
    }

    fn joined(&mut self, behind: u64, resumed: bool) {
        if !resumed {
            *self = Self::default();
        }
        self.connected = true;
        self.behind = behind;
    }

    fn hear(&mut self, bytes: &[u8]) -> Result<(), itch::ParseError> {
        let message = itch::parse(bytes)?;
        if let Body::StockDirectory { symbol, .. } = message.body {
            self.stocks.insert(symbol, message.locate);
        }
        self.market.apply(&message);
        self.behind = self.behind.saturating_sub(1);
        Ok(())
    }
}

#[derive(Clone, Default)]
pub(crate) struct Prices {
    books: Arc<Mutex<Books>>,
}

impl Prices {
    pub(crate) fn follow(config: LinkConfig) -> Self {
        let prices = Self::default();
        let (tell, mut heard) = mpsc::channel(WAITING);
        tokio::spawn(link::follow("feed", config, tell));
        let mut reader = Reader::of(&prices);
        tokio::spawn(async move {
            while let Some(news) = heard.recv().await {
                reader.hear(news);
            }
        });
        prices
    }

    pub(crate) fn known(&self, symbol: Symbol) -> Option<bool> {
        let books = lock(&self.books);
        books.live().then(|| books.stocks.contains_key(&symbol))
    }

    pub(crate) fn best(&self, symbol: Symbol, side: Side) -> Result<u64, NoPrice> {
        let books = lock(&self.books);
        if !books.live() {
            return Err(NoPrice::Away);
        }
        let &locate = books.stocks.get(&symbol).ok_or(NoPrice::UnknownStock)?;
        let book = books.market.book(locate);
        let level = match side {
            Side::Buy => book.and_then(|book| book.best_bid()),
            Side::Sell => book.and_then(|book| book.best_ask()),
        };
        level
            .map(|level| u64::from(level.price.0))
            .ok_or(NoPrice::NobodyThere)
    }
}

struct Reader {
    books: Arc<Mutex<Books>>,
    wire: Option<Wire>,
    must_start_over: bool,
}

impl Reader {
    fn of(prices: &Prices) -> Self {
        Self {
            books: Arc::clone(&prices.books),
            wire: None,
            must_start_over: false,
        }
    }

    fn hear(&mut self, news: Heard) {
        match news {
            Heard::Joined { wire, resumed, .. } if resumed && self.must_start_over => {
                wire.start_over();
            }
            Heard::Joined {
                wire,
                behind,
                resumed,
                ..
            } => {
                self.must_start_over = false;
                self.wire = Some(wire);
                lock(&self.books).joined(behind, resumed);
            }
            Heard::Message(bytes) if self.wire.is_some() => {
                let heard = lock(&self.books).hear(&bytes);
                if let Err(error) = heard {
                    say(&format!("feed: a message cannot be read: {error}"));
                    self.must_start_over = true;
                    lock(&self.books).connected = false;
                    if let Some(wire) = self.wire.take() {
                        wire.start_over();
                    }
                }
            }
            Heard::Message(_) => {}
            Heard::Lost => {
                self.wire = None;
                lock(&self.books).connected = false;
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use openbell_protocol::itch::{Message, Price};

    use super::*;

    const STOCK: Symbol = Symbol(*b"AAA     ");

    fn hear(prices: &Prices, body: Body) {
        let message = Message {
            locate: 1,
            tracking: 0,
            timestamp: 0,
            body,
        };
        let mut bytes = Vec::new();
        message.encode(&mut bytes).unwrap();
        lock(&prices.books).hear(&bytes).unwrap();
    }

    #[test]
    fn a_half_read_feed_gives_no_prices() {
        let prices = Prices::default();
        *lock(&prices.books) = Books {
            connected: true,
            behind: 2,
            ..Books::default()
        };
        let directory = Body::StockDirectory {
            symbol: STOCK,
            round_lot: 100,
        };
        hear(&prices, directory);
        assert_eq!(prices.known(STOCK), None);
        assert_eq!(prices.best(STOCK, Side::Buy), Err(NoPrice::Away));
        let bid = Body::AddOrder {
            order: 1,
            side: Side::Buy,
            shares: 10,
            symbol: STOCK,
            price: Price(500),
            firm: None,
        };
        hear(&prices, bid);
        assert_eq!(prices.known(STOCK), Some(true));
        assert_eq!(prices.best(STOCK, Side::Buy), Ok(500));
        assert_eq!(prices.best(STOCK, Side::Sell), Err(NoPrice::NobodyThere));
    }

    #[tokio::test]
    async fn after_an_unreadable_message_it_never_carries_on_from_what_it_holds() {
        let prices = Prices::default();
        let mut reader = Reader::of(&prices);
        let joined = |wire: &Wire, resumed| Heard::Joined {
            wire: wire.clone(),
            session: String::new(),
            behind: 0,
            resumed,
        };
        let wires = [Wire::idle().await, Wire::idle().await, Wire::idle().await];
        reader.hear(joined(&wires[0], false));
        assert_eq!(prices.known(STOCK), Some(false));
        reader.hear(Heard::Message(b"nonsense".to_vec()));
        reader.hear(Heard::Lost);

        reader.hear(joined(&wires[1], true));

        assert!(wires[1].is_distrusted());
        assert_eq!(prices.known(STOCK), None);
        reader.hear(Heard::Lost);
        reader.hear(joined(&wires[2], false));
        assert!(!wires[2].is_distrusted());
        assert_eq!(prices.known(STOCK), Some(false));
    }
}
