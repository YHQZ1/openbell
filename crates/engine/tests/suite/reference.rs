use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use openbell_engine::{
    Account, CancelReason, ClientOrderId, Command, Event, Holding, Liquidity, RejectReason, Reply,
    ReplyBody, SetupError, TimeInForce,
};
use openbell_protocol::itch::{Body, Message, Price, Side, Symbol};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Order {
    pub(crate) number: u64,
    pub(crate) account: Account,
    pub(crate) request: u32,
    pub(crate) stock: usize,
    pub(crate) side: Side,
    pub(crate) price: u64,
    pub(crate) open: u32,
    pub(crate) filled: u32,
}

#[derive(Default)]
struct Owner {
    joined: bool,
    cash: u64,
    shares: BTreeMap<usize, u64>,
    last_request: u32,
}

#[derive(Default)]
pub(crate) struct Reference {
    stocks: Vec<Symbol>,
    owners: BTreeMap<Account, Owner>,
    pub(crate) waiting: Vec<Order>,
    opened: bool,
    closed: bool,
    orders_given: u64,
    matches_given: u64,
    time: u64,
    out: Vec<Event>,
}

fn price_is_valid(price: u64) -> bool {
    price > 0 && price <= 1_999_999_900 && (price < 10_000 || price % 100 == 0)
}

fn needed(side: Side, shares: u32, price: u64) -> u64 {
    match side {
        Side::Buy => u64::from(shares) * price,
        Side::Sell => u64::from(shares),
    }
}

impl Reference {
    pub(crate) fn apply(&mut self, time: u64, command: &Command) -> Vec<Event> {
        self.time = time;
        match *command {
            Command::AddStock { symbol } => {
                if self.stocks.contains(&symbol) {
                    self.refuse_setup(command, SetupError::StockExists);
                } else {
                    self.stocks.push(symbol);
                    let locate = self.stocks.len() - 1;
                    self.feed(
                        Some(locate),
                        Body::StockDirectory {
                            symbol,
                            round_lot: 100,
                        },
                    );
                }
            }
            Command::OpenAccount { account } => {
                if let Entry::Vacant(free) = self.owners.entry(account) {
                    free.insert(Owner::default());
                } else {
                    self.refuse_setup(command, SetupError::AccountExists);
                }
            }
            Command::Join { account, amount } => {
                let total: u128 = self.owners.values().map(|o| u128::from(o.cash)).sum();
                let fits = total + u128::from(amount) <= u128::from(u64::MAX);
                match self.owners.entry(account) {
                    Entry::Occupied(_) => {
                        self.refuse_setup(command, SetupError::AccountExists);
                    }
                    Entry::Vacant(free) if fits => {
                        free.insert(Owner {
                            joined: true,
                            cash: amount,
                            ..Owner::default()
                        });
                    }
                    Entry::Vacant(_) => self.refuse_setup(command, SetupError::TooMuch),
                }
            }
            Command::DepositCash { account, amount } => {
                let total: u128 = self.owners.values().map(|o| u128::from(o.cash)).sum();
                if !self.owners.contains_key(&account) {
                    self.refuse_setup(command, SetupError::UnknownAccount);
                } else if total + u128::from(amount) > u128::from(u64::MAX) {
                    self.refuse_setup(command, SetupError::TooMuch);
                } else {
                    self.owner(account).cash += amount;
                }
            }
            Command::DepositShares {
                account,
                symbol,
                shares,
            } => {
                let Some(stock) = self.stocks.iter().position(|&s| s == symbol) else {
                    self.refuse_setup(command, SetupError::UnknownStock);
                    return std::mem::take(&mut self.out);
                };
                let total: u128 = self
                    .owners
                    .values()
                    .map(|o| u128::from(o.shares.get(&stock).copied().unwrap_or(0)))
                    .sum();
                if !self.owners.contains_key(&account) {
                    self.refuse_setup(command, SetupError::UnknownAccount);
                } else if total + u128::from(shares) > u128::from(u64::MAX) {
                    self.refuse_setup(command, SetupError::TooMuch);
                } else {
                    *self.owner(account).shares.entry(stock).or_default() += shares;
                }
            }
            Command::OpenMarket => {
                if self.opened {
                    self.refuse_setup(command, SetupError::MarketAlreadyOpened);
                } else {
                    self.opened = true;
                    self.feed(None, Body::SystemEvent { code: b'Q' });
                }
            }
            Command::CloseMarket => self.close(command),
            Command::Enter {
                account,
                request,
                side,
                shares,
                symbol,
                price,
                time_in_force,
                client_order_id,
            } => {
                if !self.take_number(account, request, client_order_id) {
                    return std::mem::take(&mut self.out);
                }
                let stock = self.stocks.iter().position(|&s| s == symbol);
                let reason = match stock {
                    None => Some(RejectReason::UnknownStock),
                    Some(_) if !self.opened || self.closed => Some(RejectReason::MarketNotOpen),
                    Some(_) if shares == 0 || shares >= 1_000_000 => {
                        Some(RejectReason::InvalidSize)
                    }
                    Some(_) if !price_is_valid(price) => Some(RejectReason::InvalidPrice),
                    Some(stock) => {
                        let held = self.holding(account, side, stock);
                        (needed(side, shares, price) > held.total - held.set_aside).then_some(
                            match side {
                                Side::Buy => RejectReason::NotEnoughCash,
                                Side::Sell => RejectReason::NotEnoughShares,
                            },
                        )
                    }
                };
                if let Some(reason) = reason {
                    self.reject(account, request, reason, client_order_id);
                } else {
                    self.orders_given += 1;
                    let order = Order {
                        number: self.orders_given,
                        account,
                        request,
                        stock: stock.expect("checked above"),
                        side,
                        price,
                        open: shares,
                        filled: 0,
                    };
                    self.reply(
                        account,
                        ReplyBody::Accepted {
                            request,
                            order: order.number,
                            side,
                            shares,
                            symbol,
                            price,
                            time_in_force,
                            client_order_id,
                        },
                    );
                    self.trade(order, time_in_force);
                }
            }
            Command::Replace {
                account,
                original,
                request,
                shares,
                price,
                time_in_force,
                client_order_id,
            } => {
                let Some(at) = self.find(account, original) else {
                    return std::mem::take(&mut self.out);
                };
                if request <= self.owner(account).last_request {
                    return std::mem::take(&mut self.out);
                }
                let old = self.waiting[at];
                if !price_is_valid(price) || shares >= 1_000_000 || shares <= old.filled {
                    self.cancel_some(at, old.open, CancelReason::InvalidReplace);
                    return std::mem::take(&mut self.out);
                }
                self.owner(account).last_request = request;
                let open = shares - old.filled;
                self.waiting.remove(at);
                let held = self.holding(account, old.side, old.stock);
                if needed(old.side, open, price) > held.total - held.set_aside {
                    self.waiting.insert(at, old);
                    let reason = match old.side {
                        Side::Buy => RejectReason::NotEnoughCash,
                        Side::Sell => RejectReason::NotEnoughShares,
                    };
                    self.reject(account, request, reason, client_order_id);
                    return std::mem::take(&mut self.out);
                }
                self.orders_given += 1;
                let new = Order {
                    number: self.orders_given,
                    request,
                    price,
                    open,
                    ..old
                };
                self.reply(
                    account,
                    ReplyBody::Replaced {
                        original,
                        request,
                        order: new.number,
                        side: new.side,
                        shares,
                        open,
                        symbol: self.stocks[new.stock],
                        price,
                        time_in_force,
                        client_order_id,
                    },
                );
                if time_in_force == TimeInForce::Day && self.best_against(&new).is_none() {
                    self.waiting.push(new);
                    self.feed(
                        Some(new.stock),
                        Body::OrderReplaced {
                            old: old.number,
                            new: new.number,
                            shares: open,
                            price: Price(price as u32),
                        },
                    );
                } else {
                    self.feed(Some(new.stock), Body::OrderDeleted { order: old.number });
                    self.trade(new, time_in_force);
                }
            }
            Command::Cancel {
                account,
                request,
                shares,
            } => {
                if let Some(at) = self.find(account, request) {
                    let order = self.waiting[at];
                    if shares < order.open + order.filled {
                        let keep = shares.saturating_sub(order.filled);
                        self.cancel_some(at, order.open - keep, CancelReason::Requested);
                    }
                }
            }
            Command::Refuse {
                account,
                request,
                reason,
                client_order_id,
            } => {
                if self.take_number(account, request, client_order_id) {
                    let reason = RejectReason::Unsupported(reason);
                    self.reject(account, request, reason, client_order_id);
                }
            }
        }
        std::mem::take(&mut self.out)
    }

    pub(crate) fn holding(&self, account: Account, side: Side, stock: usize) -> Holding {
        let owner = self.owners.get(&account);
        let total = owner.map_or(0, |owner| match side {
            Side::Buy => owner.cash,
            Side::Sell => owner.shares.get(&stock).copied().unwrap_or(0),
        });
        let set_aside = self
            .waiting
            .iter()
            .filter(|o| o.account == account && o.side == side)
            .filter(|o| side == Side::Buy || o.stock == stock)
            .map(|o| needed(o.side, o.open, o.price))
            .sum();
        Holding { total, set_aside }
    }

    pub(crate) fn joined(&self, account: Account) -> bool {
        self.owners.get(&account).is_some_and(|owner| owner.joined)
    }

    pub(crate) fn carry_over(&self) -> Vec<Command> {
        let mut commands = Vec::new();
        for (&account, owner) in self.owners.iter().filter(|(_, owner)| owner.joined) {
            commands.push(Command::Join {
                account,
                amount: owner.cash,
            });
            for (&stock, &shares) in &owner.shares {
                if shares > 0 {
                    commands.push(Command::DepositShares {
                        account,
                        symbol: self.stocks[stock],
                        shares,
                    });
                }
            }
        }
        commands
    }

    pub(crate) fn has_account(&self, account: Account) -> bool {
        self.owners.contains_key(&account)
    }

    pub(crate) fn last_request(&self, account: Account) -> u32 {
        self.owners.get(&account).map_or(0, |o| o.last_request)
    }

    pub(crate) fn stocks(&self) -> &[Symbol] {
        &self.stocks
    }

    pub(crate) fn line(&self, stock: usize, side: Side) -> Vec<Order> {
        let mut line: Vec<Order> = self
            .waiting
            .iter()
            .copied()
            .filter(|o| o.stock == stock && o.side == side)
            .collect();
        match side {
            Side::Buy => line.sort_by_key(|order| std::cmp::Reverse(order.price)),
            Side::Sell => line.sort_by_key(|order| order.price),
        }
        line
    }

    fn owner(&mut self, account: Account) -> &mut Owner {
        self.owners.get_mut(&account).expect("an open account")
    }

    fn find(&self, account: Account, request: u32) -> Option<usize> {
        self.waiting
            .iter()
            .position(|o| o.account == account && o.request == request)
    }

    fn take_number(
        &mut self,
        account: Account,
        request: u32,
        client_order_id: ClientOrderId,
    ) -> bool {
        if !self.owners.contains_key(&account) {
            self.reject(
                account,
                request,
                RejectReason::UnknownAccount,
                client_order_id,
            );
            return false;
        }
        if request <= self.owner(account).last_request {
            return false;
        }
        self.owner(account).last_request = request;
        true
    }

    fn best_against(&self, new: &Order) -> Option<Order> {
        let other = match new.side {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        };
        self.line(new.stock, other)
            .first()
            .copied()
            .filter(|maker| match new.side {
                Side::Buy => maker.price <= new.price,
                Side::Sell => maker.price >= new.price,
            })
    }

    fn trade(&mut self, mut new: Order, time_in_force: TimeInForce) {
        while new.open > 0 {
            let Some(maker) = self.best_against(&new) else {
                break;
            };
            let at = self
                .waiting
                .iter()
                .position(|o| o.number == maker.number)
                .expect("still waiting");
            let shares = new.open.min(maker.open);
            if maker.account == new.account {
                self.waiting.remove(at);
                self.reply(
                    maker.account,
                    ReplyBody::SelfTradePrevented {
                        request: maker.request,
                        order: maker.number,
                        shares: maker.open,
                        prevented: shares,
                        price: maker.price,
                    },
                );
                self.feed(
                    Some(maker.stock),
                    Body::OrderDeleted {
                        order: maker.number,
                    },
                );
                continue;
            }
            self.matches_given += 1;
            let match_number = self.matches_given;
            self.waiting[at].open -= shares;
            self.waiting[at].filled += shares;
            if self.waiting[at].open == 0 {
                self.waiting.remove(at);
            }
            new.open -= shares;
            new.filled += shares;
            let (buyer, seller) = match new.side {
                Side::Buy => (new.account, maker.account),
                Side::Sell => (maker.account, new.account),
            };
            let money = u64::from(shares) * maker.price;
            self.owner(buyer).cash -= money;
            *self.owner(buyer).shares.entry(new.stock).or_default() += u64::from(shares);
            self.owner(seller).cash += money;
            *self.owner(seller).shares.entry(new.stock).or_default() -= u64::from(shares);
            for (order, liquidity) in [(new, Liquidity::Removed), (maker, Liquidity::Added)] {
                self.reply(
                    order.account,
                    ReplyBody::Executed {
                        request: order.request,
                        order: order.number,
                        shares,
                        price: maker.price,
                        liquidity,
                        match_number,
                    },
                );
            }
            self.feed(
                Some(new.stock),
                Body::OrderExecuted {
                    order: maker.number,
                    shares,
                    match_number,
                    price: None,
                    printable: true,
                },
            );
        }
        if new.open == 0 {
            return;
        }
        if time_in_force == TimeInForce::Day {
            self.waiting.push(new);
            self.feed(
                Some(new.stock),
                Body::AddOrder {
                    order: new.number,
                    side: new.side,
                    shares: new.open,
                    symbol: self.stocks[new.stock],
                    price: Price(new.price as u32),
                    firm: None,
                },
            );
        } else {
            self.reply(
                new.account,
                ReplyBody::Cancelled {
                    request: new.request,
                    order: new.number,
                    shares: new.open,
                    reason: CancelReason::ImmediateOrCancel,
                },
            );
        }
    }

    fn cancel_some(&mut self, at: usize, shares: u32, reason: CancelReason) {
        let order = self.waiting[at];
        self.waiting[at].open -= shares;
        let gone = self.waiting[at].open == 0;
        if gone {
            self.waiting.remove(at);
        }
        self.reply(
            order.account,
            ReplyBody::Cancelled {
                request: order.request,
                order: order.number,
                shares,
                reason,
            },
        );
        let body = if gone {
            Body::OrderDeleted {
                order: order.number,
            }
        } else {
            Body::OrderCancelled {
                order: order.number,
                shares,
            }
        };
        self.feed(Some(order.stock), body);
    }

    fn close(&mut self, command: &Command) {
        if !self.opened || self.closed {
            self.refuse_setup(command, SetupError::MarketNotOpen);
            return;
        }
        self.closed = true;
        for stock in 0..self.stocks.len() {
            for side in [Side::Buy, Side::Sell] {
                for order in self.line(stock, side) {
                    let at = self
                        .waiting
                        .iter()
                        .position(|o| o.number == order.number)
                        .expect("still waiting");
                    self.cancel_some(at, order.open, CancelReason::MarketClosed);
                }
            }
        }
        self.feed(None, Body::SystemEvent { code: b'M' });
    }

    fn refuse_setup(&mut self, command: &Command, reason: SetupError) {
        self.out.push(Event::Refused {
            command: *command,
            reason,
        });
    }

    fn reply(&mut self, account: Account, body: ReplyBody) {
        self.out.push(Event::Reply(Reply {
            account,
            time: self.time,
            body,
        }));
    }

    fn reject(
        &mut self,
        account: Account,
        request: u32,
        reason: RejectReason,
        client_order_id: ClientOrderId,
    ) {
        self.reply(
            account,
            ReplyBody::Rejected {
                request,
                reason,
                client_order_id,
            },
        );
    }

    fn feed(&mut self, stock: Option<usize>, body: Body) {
        self.out.push(Event::Feed(Message {
            locate: stock.map_or(0, |stock| stock as u16 + 1),
            tracking: 0,
            timestamp: self.time,
            body,
        }));
    }
}
