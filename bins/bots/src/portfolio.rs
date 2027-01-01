use std::collections::BTreeMap;
use std::fmt;

use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::ouch::{
    CancelOrder, ClOrdId, EnterOrder, Inbound, OrderDetails, Outbound, ReplaceOrder, TimeInForce,
};

const MOST_SHARES: u32 = 999_999;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub symbol: Symbol,
    pub side: Side,
    pub price: u64,
    pub open: u32,
    pub filled: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Working {
    pub request: Option<u32>,
    pub price: u64,
    pub open: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mismatch {
    pub request: u32,
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a reply about request {} does not fit what came before",
            self.request
        )
    }
}

impl std::error::Error for Mismatch {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Portfolio {
    cash: u64,
    shares: BTreeMap<Symbol, u64>,
    orders: BTreeMap<u32, Order>,
    unanswered: Vec<Inbound>,
    last_request: u32,
}

impl Portfolio {
    #[must_use]
    pub fn new(cash: u64, shares: BTreeMap<Symbol, u64>) -> Self {
        Self {
            cash,
            shares,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn cash(&self) -> u64 {
        self.cash
    }

    #[must_use]
    pub fn shares(&self, symbol: Symbol) -> u64 {
        self.shares.get(&symbol).copied().unwrap_or(0)
    }

    #[must_use]
    pub fn orders(&self) -> &BTreeMap<u32, Order> {
        &self.orders
    }

    #[must_use]
    pub fn unanswered(&self) -> &[Inbound] {
        &self.unanswered
    }

    #[must_use]
    pub fn free_cash(&self) -> u64 {
        let reserved = self
            .orders
            .values()
            .filter(|order| order.side == Side::Buy)
            .map(|order| cost(order.open, order.price))
            .chain(self.unanswered.iter().map(|request| {
                match request {
                    Inbound::Enter(new) if new.side == Side::Buy => cost(new.quantity, new.price),
                    Inbound::Replace(new) => self
                        .replaced(new, Side::Buy)
                        .map_or(0, |(old, open)| extra_cost(&old, open, new.price)),
                    Inbound::Enter(_) | Inbound::Cancel(_) => 0,
                }
            }))
            .fold(0, u64::saturating_add);
        self.cash.saturating_sub(reserved)
    }

    #[must_use]
    pub fn free_shares(&self, symbol: Symbol) -> u64 {
        let reserved = self
            .orders
            .values()
            .filter(|order| order.side == Side::Sell && order.symbol == symbol)
            .map(|order| u64::from(order.open))
            .chain(self.unanswered.iter().map(|request| {
                match request {
                    Inbound::Enter(new) if new.side == Side::Sell && new.symbol == symbol => {
                        u64::from(new.quantity)
                    }
                    Inbound::Replace(new) => self
                        .replaced(new, Side::Sell)
                        .filter(|(old, _)| old.symbol == symbol)
                        .map_or(0, |(old, open)| u64::from(open.saturating_sub(old.open))),
                    Inbound::Enter(_) | Inbound::Cancel(_) => 0,
                }
            }))
            .fold(0, u64::saturating_add);
        self.shares(symbol).saturating_sub(reserved)
    }

    #[must_use]
    pub fn working(&self, symbol: Symbol, side: Side) -> Vec<Working> {
        let mut working = Vec::new();
        for (&request, order) in &self.orders {
            if order.symbol != symbol || order.side != side {
                continue;
            }
            match self.unanswered_about(request) {
                None => working.push(Working {
                    request: Some(request),
                    price: order.price,
                    open: order.open,
                }),
                Some(Inbound::Replace(new)) => working.push(Working {
                    request: None,
                    price: new.price,
                    open: new.quantity.saturating_sub(order.filled),
                }),
                Some(Inbound::Cancel(_) | Inbound::Enter(_)) => {}
            }
        }
        for request in &self.unanswered {
            if let Inbound::Enter(new) = request
                && new.symbol == symbol
                && new.side == side
                && new.time_in_force == TimeInForce::Day
            {
                working.push(Working {
                    request: None,
                    price: new.price,
                    open: new.quantity,
                });
            }
        }
        working
    }

    #[must_use]
    pub fn waiting_for(&self, symbol: Symbol) -> bool {
        self.unanswered
            .iter()
            .any(|request| matches!(request, Inbound::Enter(new) if new.symbol == symbol))
    }

    pub fn enter(
        &mut self,
        symbol: Symbol,
        side: Side,
        shares: u32,
        price: u64,
        time_in_force: TimeInForce,
    ) -> Option<Inbound> {
        let affordable = match side {
            Side::Buy => cost(shares, price) <= self.free_cash(),
            Side::Sell => u64::from(shares) <= self.free_shares(symbol),
        };
        if shares == 0 || shares > MOST_SHARES || !affordable {
            return None;
        }
        let user_ref = self.next_request()?;
        Some(self.send(Inbound::Enter(EnterOrder {
            user_ref,
            side,
            quantity: shares,
            symbol,
            price,
            time_in_force,
            cl_ord_id: client_order_id(user_ref),
        })))
    }

    pub fn replace(&mut self, request: u32, open: u32, price: u64) -> Option<Inbound> {
        let order = *self.orders.get(&request)?;
        let quantity = order.filled.checked_add(open)?;
        let affordable = match order.side {
            Side::Buy => extra_cost(&order, open, price) <= self.free_cash(),
            Side::Sell => {
                u64::from(open.saturating_sub(order.open)) <= self.free_shares(order.symbol)
            }
        };
        let busy = self.unanswered_about(request).is_some();
        if busy || open == 0 || quantity > MOST_SHARES || !affordable {
            return None;
        }
        let user_ref = self.next_request()?;
        Some(self.send(Inbound::Replace(ReplaceOrder {
            orig_user_ref: request,
            user_ref,
            quantity,
            price,
            time_in_force: TimeInForce::Day,
            cl_ord_id: client_order_id(user_ref),
        })))
    }

    pub fn cancel(&mut self, request: u32) -> Option<Inbound> {
        if !self.orders.contains_key(&request) || self.unanswered_about(request).is_some() {
            return None;
        }
        Some(self.send(Inbound::Cancel(CancelOrder {
            user_ref: request,
            quantity: 0,
        })))
    }

    pub fn hear(&mut self, reply: &Outbound) -> Result<(), Mismatch> {
        match *reply {
            Outbound::Accepted { order, .. } => {
                self.answered(order.user_ref);
                self.open(order, 0);
            }
            Outbound::Replaced {
                orig_user_ref,
                order,
                ..
            } => {
                self.answered(order.user_ref);
                let filled = self.orders.get(&orig_user_ref).map_or(0, |old| old.filled);
                self.close(orig_user_ref);
                self.open(order, filled);
            }
            Outbound::Rejected { user_ref, .. } => {
                self.answered(user_ref);
            }
            Outbound::Canceled {
                user_ref, quantity, ..
            } => self.reduce(user_ref, quantity)?,
            Outbound::AiqCanceled {
                user_ref,
                decremented,
                ..
            } => self.reduce(user_ref, decremented)?,
            Outbound::Executed {
                user_ref,
                quantity,
                price,
                ..
            } => self.fill(user_ref, quantity, price)?,
            Outbound::SystemEvent { .. } => {}
        }
        Ok(())
    }

    fn fill(&mut self, request: u32, shares: u32, price: u64) -> Result<(), Mismatch> {
        let mismatch = Mismatch { request };
        let order = self.orders.get_mut(&request).ok_or(mismatch)?;
        let (symbol, side) = (order.symbol, order.side);
        order.filled = order.filled.checked_add(shares).ok_or(mismatch)?;
        let money = cost(shares, price);
        let shares_moved = u64::from(shares);
        let held = self.shares.entry(symbol).or_default();
        let (cash, now_held) = match side {
            Side::Buy => (self.cash.checked_sub(money), held.checked_add(shares_moved)),
            Side::Sell => (self.cash.checked_add(money), held.checked_sub(shares_moved)),
        };
        self.cash = cash.ok_or(mismatch)?;
        *held = now_held.ok_or(mismatch)?;
        self.reduce(request, shares)
    }

    fn reduce(&mut self, request: u32, shares: u32) -> Result<(), Mismatch> {
        let mismatch = Mismatch { request };
        let order = self.orders.get_mut(&request).ok_or(mismatch)?;
        order.open = order.open.checked_sub(shares).ok_or(mismatch)?;
        if order.open == 0 {
            self.close(request);
        }
        Ok(())
    }

    fn open(&mut self, order: OrderDetails, filled: u32) {
        self.last_request = self.last_request.max(order.user_ref);
        self.orders.insert(
            order.user_ref,
            Order {
                symbol: order.symbol,
                side: order.side,
                price: order.price,
                open: order.quantity,
                filled,
            },
        );
    }

    fn close(&mut self, request: u32) {
        self.orders.remove(&request);
        self.unanswered.retain(|waiting| match waiting {
            Inbound::Enter(_) => true,
            Inbound::Replace(new) => new.orig_user_ref != request,
            Inbound::Cancel(cancel) => cancel.user_ref != request,
        });
    }

    fn answered(&mut self, request: u32) {
        self.last_request = self.last_request.max(request);
        self.unanswered.retain(|waiting| match waiting {
            Inbound::Enter(new) => new.user_ref != request,
            Inbound::Replace(new) => new.user_ref != request,
            Inbound::Cancel(_) => true,
        });
    }

    fn unanswered_about(&self, request: u32) -> Option<&Inbound> {
        self.unanswered.iter().find(|waiting| match waiting {
            Inbound::Enter(_) => false,
            Inbound::Replace(new) => new.orig_user_ref == request,
            Inbound::Cancel(cancel) => cancel.user_ref == request,
        })
    }

    fn replaced(&self, new: &ReplaceOrder, side: Side) -> Option<(Order, u32)> {
        let old = *self.orders.get(&new.orig_user_ref)?;
        (old.side == side).then(|| (old, new.quantity.saturating_sub(old.filled)))
    }

    fn next_request(&mut self) -> Option<u32> {
        self.last_request = self.last_request.checked_add(1)?;
        Some(self.last_request)
    }

    fn send(&mut self, request: Inbound) -> Inbound {
        self.unanswered.push(request);
        request
    }
}

fn cost(shares: u32, price: u64) -> u64 {
    u64::from(shares).saturating_mul(price)
}

fn extra_cost(old: &Order, open: u32, price: u64) -> u64 {
    cost(open, price).saturating_sub(cost(old.open, old.price.min(price)))
}

fn client_order_id(request: u32) -> ClOrdId {
    let mut id = [b' '; 14];
    for (to, from) in id.iter_mut().zip(request.to_string().bytes()) {
        *to = from;
    }
    ClOrdId(id)
}
