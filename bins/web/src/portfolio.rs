use std::collections::{BTreeMap, VecDeque};
use std::fmt;

use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::ouch::{CancelReason, ClOrdId, OrderDetails, Outbound, RejectReason};

pub const TRADES_KEPT: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ClickId(pub [u8; 14]);

impl ClickId {
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let bytes: [u8; 14] = text.as_bytes().try_into().ok()?;
        bytes
            .iter()
            .all(u8::is_ascii_alphanumeric)
            .then_some(Self(bytes))
    }

    #[must_use]
    pub fn text(self) -> String {
        String::from_utf8_lossy(&self.0).into_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub number: u32,
    pub symbol: Symbol,
    pub side: Side,
    pub price: u64,
    pub shares: u32,
    pub open: u32,
    pub filled: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trade {
    pub order: u32,
    pub symbol: Symbol,
    pub side: Side,
    pub shares: u32,
    pub price: u64,
    pub time: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    Accepted(u32),
    Rejected(RejectReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Accepted,
    Replaced,
    Filled { shares: u32, price: u64 },
    Cancelled { shares: u32, reason: CancelReason },
    Rejected(RejectReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub number: u32,
    pub click: Option<ClickId>,
    pub what: What,
    pub order: Option<Order>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mismatch {
    pub number: u32,
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a reply about order {} does not fit what came before",
            self.number
        )
    }
}

impl std::error::Error for Mismatch {}

#[derive(Clone, Debug, Default)]
pub struct Account {
    clicked: bool,
    cash: u64,
    shares: BTreeMap<Symbol, u64>,
    orders: BTreeMap<u32, Order>,
    finished: BTreeMap<u32, Order>,
    clicks: BTreeMap<ClickId, Click>,
    click_of: BTreeMap<u32, ClickId>,
    trades: VecDeque<Trade>,
    last_number: u32,
}

impl Account {
    #[must_use]
    pub fn new(cash: u64, clicked: bool) -> Self {
        Self {
            clicked,
            cash,
            ..Self::default()
        }
    }

    pub fn hold(&mut self, symbol: Symbol, shares: u64) {
        let held = self.shares.entry(symbol).or_default();
        *held = held.saturating_add(shares);
    }

    #[must_use]
    pub fn cash(&self) -> u64 {
        self.cash
    }

    #[must_use]
    pub fn cash_set_aside(&self) -> u64 {
        self.orders
            .values()
            .filter(|order| order.side == Side::Buy)
            .map(|order| u64::from(order.open).saturating_mul(order.price))
            .fold(0, u64::saturating_add)
    }

    #[must_use]
    pub fn shares(&self, symbol: Symbol) -> u64 {
        self.shares.get(&symbol).copied().unwrap_or(0)
    }

    #[must_use]
    pub fn shares_set_aside(&self, symbol: Symbol) -> u64 {
        self.orders
            .values()
            .filter(|order| order.side == Side::Sell && order.symbol == symbol)
            .map(|order| u64::from(order.open))
            .fold(0, u64::saturating_add)
    }

    pub fn holdings(&self) -> impl Iterator<Item = (Symbol, u64)> {
        self.shares
            .iter()
            .filter(|&(_, &shares)| shares > 0)
            .map(|(&symbol, &shares)| (symbol, shares))
    }

    pub fn waiting(&self) -> impl Iterator<Item = &Order> {
        self.orders.values()
    }

    pub fn trades(&self) -> impl Iterator<Item = &Trade> {
        self.trades.iter().rev()
    }

    #[must_use]
    pub fn waits(&self, number: u32) -> bool {
        self.orders.contains_key(&number)
    }

    #[must_use]
    pub fn order(&self, number: u32) -> Option<Order> {
        self.orders
            .get(&number)
            .or_else(|| self.finished.get(&number))
            .copied()
    }

    #[must_use]
    pub fn click(&self, click: ClickId) -> Option<Click> {
        self.clicks.get(&click).copied()
    }

    #[must_use]
    pub fn last_number(&self) -> u32 {
        self.last_number
    }

    pub fn hear(&mut self, reply: &Outbound) -> Result<Option<Change>, Mismatch> {
        let change = match *reply {
            Outbound::SystemEvent { .. } => return Ok(None),
            Outbound::Accepted { order, .. } => {
                self.used(order.user_ref);
                self.remember(
                    order.user_ref,
                    order.cl_ord_id,
                    Click::Accepted(order.user_ref),
                );
                self.open(order, 0);
                (order.user_ref, What::Accepted)
            }
            Outbound::Replaced {
                orig_user_ref,
                order,
                ..
            } => {
                self.used(order.user_ref);
                let old = self.orders.get(&orig_user_ref).ok_or(Mismatch {
                    number: orig_user_ref,
                })?;
                let filled = old.filled;
                self.close(orig_user_ref);
                self.open(order, filled);
                (order.user_ref, What::Replaced)
            }
            Outbound::Rejected {
                user_ref,
                reason,
                cl_ord_id,
                ..
            } => {
                self.used(user_ref);
                if self.clicked {
                    self.clicks
                        .insert(ClickId(cl_ord_id.0), Click::Rejected(reason));
                }
                return Ok(Some(Change {
                    number: user_ref,
                    click: self.clicked.then_some(ClickId(cl_ord_id.0)),
                    what: What::Rejected(reason),
                    order: None,
                }));
            }
            Outbound::Canceled {
                user_ref,
                quantity,
                reason,
                ..
            } => {
                let order = self.reduce(user_ref, quantity)?;
                return Ok(Some(self.change(
                    order,
                    What::Cancelled {
                        shares: quantity,
                        reason,
                    },
                )));
            }
            Outbound::AiqCanceled {
                user_ref,
                decremented,
                ..
            } => {
                let order = self.reduce(user_ref, decremented)?;
                return Ok(Some(self.change(
                    order,
                    What::Cancelled {
                        shares: decremented,
                        reason: CancelReason::SelfMatchPrevention,
                    },
                )));
            }
            Outbound::Executed {
                timestamp,
                user_ref,
                quantity,
                price,
                ..
            } => {
                let order = self.fill(user_ref, quantity, price, timestamp)?;
                return Ok(Some(self.change(
                    order,
                    What::Filled {
                        shares: quantity,
                        price,
                    },
                )));
            }
        };
        let (number, what) = change;
        let order = self.order(number).ok_or(Mismatch { number })?;
        Ok(Some(self.change(order, what)))
    }

    fn change(&self, order: Order, what: What) -> Change {
        Change {
            number: order.number,
            click: self.click_of.get(&order.number).copied(),
            what,
            order: Some(order),
        }
    }

    fn used(&mut self, number: u32) {
        self.last_number = self.last_number.max(number);
    }

    fn remember(&mut self, number: u32, id: ClOrdId, click: Click) {
        if self.clicked {
            self.clicks.insert(ClickId(id.0), click);
            self.click_of.insert(number, ClickId(id.0));
        }
    }

    fn open(&mut self, details: OrderDetails, filled: u32) {
        self.orders.insert(
            details.user_ref,
            Order {
                number: details.user_ref,
                symbol: details.symbol,
                side: details.side,
                price: details.price,
                shares: filled.saturating_add(details.quantity),
                open: details.quantity,
                filled,
            },
        );
    }

    fn close(&mut self, number: u32) {
        if let Some(mut order) = self.orders.remove(&number)
            && self.clicked
        {
            order.open = 0;
            self.finished.insert(number, order);
        }
    }

    fn reduce(&mut self, number: u32, shares: u32) -> Result<Order, Mismatch> {
        let mismatch = Mismatch { number };
        let order = self.orders.get_mut(&number).ok_or(mismatch)?;
        order.open = order.open.checked_sub(shares).ok_or(mismatch)?;
        let after = *order;
        if after.open == 0 {
            self.close(number);
        }
        Ok(after)
    }

    fn fill(&mut self, number: u32, shares: u32, price: u64, time: u64) -> Result<Order, Mismatch> {
        let mismatch = Mismatch { number };
        let order = self.orders.get_mut(&number).ok_or(mismatch)?;
        order.filled = order.filled.checked_add(shares).ok_or(mismatch)?;
        let (symbol, side) = (order.symbol, order.side);
        let money = u64::from(shares).checked_mul(price).ok_or(mismatch)?;
        let moved = u64::from(shares);
        let held = self.shares(symbol);
        let (cash, held) = match side {
            Side::Buy => (self.cash.checked_sub(money), held.checked_add(moved)),
            Side::Sell => (self.cash.checked_add(money), held.checked_sub(moved)),
        };
        self.cash = cash.ok_or(mismatch)?;
        self.shares.insert(symbol, held.ok_or(mismatch)?);
        self.trades.push_back(Trade {
            order: number,
            symbol,
            side,
            shares,
            price,
            time,
        });
        if self.trades.len() > TRADES_KEPT {
            self.trades.pop_front();
        }
        self.reduce(number, shares)
    }
}
