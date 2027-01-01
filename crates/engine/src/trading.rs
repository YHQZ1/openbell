use openbell_book::Order;
use openbell_protocol::itch::{Body, Price, Side, Symbol};

use crate::account::{cost, needed};
use crate::command::{Account, ClientOrderId, Command, TimeInForce};
use crate::engine::{Engine, MarketState, OpenOrder, feed};
use crate::event::{CancelReason, Event, Liquidity, RejectReason, Reply, ReplyBody};

const MOST_SHARES: u32 = 999_999;
const HIGHEST_PRICE: u32 = 1_999_999_900;
const ONE_DOLLAR: u32 = 10_000;
const ONE_CENT: u32 = 100;

#[derive(Clone, Copy)]
struct Incoming {
    number: u64,
    side: Side,
    price: u32,
    open: u32,
    symbol: Symbol,
    time_in_force: TimeInForce,
    owner: OpenOrder,
}

impl Engine {
    pub(crate) fn enter(&mut self, time: u64, command: &Command, events: &mut Vec<Event>) {
        let Command::Enter {
            account,
            request,
            side,
            shares,
            symbol,
            price,
            time_in_force,
            client_order_id,
        } = *command
        else {
            return;
        };
        if !self.use_up(time, account, request, client_order_id, events) {
            return;
        }
        let (locate, limit) = match self.check(account, side, shares, symbol, price) {
            Ok(checked) => checked,
            Err(reason) => {
                events.push(rejected(time, account, request, reason, client_order_id));
                return;
            }
        };
        self.account_mut(account)
            .backing(side, locate)
            .set_aside(needed(side, shares, limit));
        let number = self.next_order();
        events.push(reply(
            time,
            account,
            ReplyBody::Accepted {
                request,
                order: number,
                side,
                shares,
                symbol,
                price,
                time_in_force,
                client_order_id,
            },
        ));
        let incoming = Incoming {
            number,
            side,
            price: limit,
            open: shares,
            symbol,
            time_in_force,
            owner: OpenOrder {
                account,
                request,
                locate,
                filled: 0,
                client_order_id,
            },
        };
        self.execute(time, incoming, events);
    }

    pub(crate) fn replace(&mut self, time: u64, command: &Command, events: &mut Vec<Event>) {
        let Command::Replace {
            account,
            original,
            request,
            shares,
            price,
            time_in_force,
            client_order_id,
        } = *command
        else {
            return;
        };
        let Some(state) = self.accounts.get(&account) else {
            return;
        };
        let Some(&old_number) = state.live.get(&original) else {
            return;
        };
        if request <= state.last_request {
            return;
        }
        let old = self.orders[&old_number];
        let resting = self.resting(old_number);
        let limit = match valid_price(price) {
            Some(limit) if shares <= MOST_SHARES && shares > old.filled => limit,
            _ => {
                self.take_off(
                    time,
                    old_number,
                    resting.shares,
                    CancelReason::InvalidReplace,
                    events,
                );
                return;
            }
        };
        let open = shares
            .checked_sub(old.filled)
            .expect("the new size is larger than what has filled");

        let state = self.account_mut(account);
        state.last_request = request;
        let side = resting.side;
        let free_without_original = state
            .free(side, old.locate)
            .checked_add(needed(side, resting.shares, resting.price.0))
            .expect("what is free and what is set aside are parts of one total");
        if needed(side, open, limit) > free_without_original {
            let reason = not_enough(side);
            events.push(rejected(time, account, request, reason, client_order_id));
            return;
        }

        self.remove(old_number, resting.shares);
        self.account_mut(account)
            .backing(side, old.locate)
            .set_aside(needed(side, open, limit));
        let number = self.next_order();
        let symbol = self.stock(old.locate).symbol;
        events.push(reply(
            time,
            account,
            ReplyBody::Replaced {
                original,
                request,
                order: number,
                side,
                shares,
                open,
                symbol,
                price,
                time_in_force,
                client_order_id,
            },
        ));
        let incoming = Incoming {
            number,
            side,
            price: limit,
            open,
            symbol,
            time_in_force,
            owner: OpenOrder {
                account,
                request,
                locate: old.locate,
                filled: old.filled,
                client_order_id,
            },
        };
        if time_in_force == TimeInForce::Day && self.first_match(&incoming).is_none() {
            self.rest(incoming);
            events.push(feed(
                old.locate,
                time,
                Body::OrderReplaced {
                    old: old_number,
                    new: number,
                    shares: open,
                    price: Price(limit),
                },
            ));
        } else {
            events.push(feed(
                old.locate,
                time,
                Body::OrderDeleted { order: old_number },
            ));
            self.execute(time, incoming, events);
        }
    }

    pub(crate) fn cancel(
        &mut self,
        time: u64,
        account: Account,
        request: u32,
        shares: u32,
        events: &mut Vec<Event>,
    ) {
        let Some(&number) = self
            .accounts
            .get(&account)
            .and_then(|state| state.live.get(&request))
        else {
            return;
        };
        let filled = self.orders[&number].filled;
        let open = self.resting(number).shares;
        let size = filled
            .checked_add(open)
            .expect("an order's size fits in 32 bits");
        if shares >= size {
            return;
        }
        let keep = shares.saturating_sub(filled);
        let removed = open
            .checked_sub(keep)
            .expect("a smaller size keeps fewer shares");
        self.take_off(time, number, removed, CancelReason::Requested, events);
    }

    pub(crate) fn refuse(
        &mut self,
        time: u64,
        account: Account,
        request: u32,
        reason: u16,
        client_order_id: ClientOrderId,
        events: &mut Vec<Event>,
    ) {
        if self.use_up(time, account, request, client_order_id, events) {
            let reason = RejectReason::Unsupported(reason);
            events.push(rejected(time, account, request, reason, client_order_id));
        }
    }

    pub(crate) fn take_off(
        &mut self,
        time: u64,
        number: u64,
        shares: u32,
        reason: CancelReason,
        events: &mut Vec<Event>,
    ) {
        let order = self.orders[&number];
        let left = self.remove(number, shares);
        events.push(reply(
            time,
            order.account,
            ReplyBody::Cancelled {
                request: order.request,
                order: number,
                shares,
                reason,
            },
        ));
        let body = if left == 0 {
            Body::OrderDeleted { order: number }
        } else {
            Body::OrderCancelled {
                order: number,
                shares,
            }
        };
        events.push(feed(order.locate, time, body));
    }

    fn use_up(
        &mut self,
        time: u64,
        account: Account,
        request: u32,
        client_order_id: ClientOrderId,
        events: &mut Vec<Event>,
    ) -> bool {
        let Some(state) = self.accounts.get_mut(&account) else {
            let reason = RejectReason::UnknownAccount;
            events.push(rejected(time, account, request, reason, client_order_id));
            return false;
        };
        if request <= state.last_request {
            return false;
        }
        state.last_request = request;
        true
    }

    fn check(
        &self,
        account: Account,
        side: Side,
        shares: u32,
        symbol: Symbol,
        price: u64,
    ) -> Result<(u16, u32), RejectReason> {
        let locate = *self
            .locates
            .get(&symbol)
            .ok_or(RejectReason::UnknownStock)?;
        if self.market != MarketState::Open {
            return Err(RejectReason::MarketNotOpen);
        }
        if shares == 0 || shares > MOST_SHARES {
            return Err(RejectReason::InvalidSize);
        }
        let limit = valid_price(price).ok_or(RejectReason::InvalidPrice)?;
        if needed(side, shares, limit) > self.accounts[&account].free(side, locate) {
            return Err(not_enough(side));
        }
        Ok((locate, limit))
    }

    fn execute(&mut self, time: u64, mut incoming: Incoming, events: &mut Vec<Event>) {
        while incoming.open > 0 {
            let Some(maker) = self.first_match(&incoming) else {
                break;
            };
            if self.orders[&maker.id].account == incoming.owner.account {
                self.prevent_self_trade(time, &incoming, maker, events);
            } else {
                self.fill(time, &mut incoming, maker, events);
            }
        }
        if incoming.open == 0 {
            return;
        }
        let owner = incoming.owner;
        match incoming.time_in_force {
            TimeInForce::Day => {
                self.rest(incoming);
                events.push(feed(
                    owner.locate,
                    time,
                    Body::AddOrder {
                        order: incoming.number,
                        side: incoming.side,
                        shares: incoming.open,
                        symbol: incoming.symbol,
                        price: Price(incoming.price),
                        firm: None,
                    },
                ));
            }
            TimeInForce::ImmediateOrCancel => {
                self.account_mut(owner.account)
                    .backing(incoming.side, owner.locate)
                    .release(needed(incoming.side, incoming.open, incoming.price));
                events.push(reply(
                    time,
                    owner.account,
                    ReplyBody::Cancelled {
                        request: owner.request,
                        order: incoming.number,
                        shares: incoming.open,
                        reason: CancelReason::ImmediateOrCancel,
                    },
                ));
            }
        }
    }

    fn first_match(&self, incoming: &Incoming) -> Option<Order> {
        let other = match incoming.side {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        };
        let maker = self.stock(incoming.owner.locate).book.first(other)?;
        let acceptable = match incoming.side {
            Side::Buy => maker.price.0 <= incoming.price,
            Side::Sell => maker.price.0 >= incoming.price,
        };
        acceptable.then_some(maker)
    }

    fn prevent_self_trade(
        &mut self,
        time: u64,
        incoming: &Incoming,
        maker: Order,
        events: &mut Vec<Event>,
    ) {
        let order = self.orders[&maker.id];
        self.remove(maker.id, maker.shares);
        events.push(reply(
            time,
            order.account,
            ReplyBody::SelfTradePrevented {
                request: order.request,
                order: maker.id,
                shares: maker.shares,
                prevented: maker.shares.min(incoming.open),
                price: u64::from(maker.price.0),
            },
        ));
        events.push(feed(
            order.locate,
            time,
            Body::OrderDeleted { order: maker.id },
        ));
    }

    fn fill(&mut self, time: u64, incoming: &mut Incoming, maker: Order, events: &mut Vec<Event>) {
        let shares = incoming.open.min(maker.shares);
        let price = maker.price.0;
        let waiting = self.orders[&maker.id];
        let locate = waiting.locate;
        self.last_match = self
            .last_match
            .checked_add(1)
            .expect("fewer than 2^64 trades");
        let match_number = self.last_match;

        self.remove(maker.id, shares);
        if let Some(order) = self.orders.get_mut(&maker.id) {
            order.filled = order
                .filled
                .checked_add(shares)
                .expect("an order's size fits in 32 bits");
        }
        self.account_mut(incoming.owner.account)
            .backing(incoming.side, locate)
            .release(needed(incoming.side, shares, incoming.price));
        incoming.open = incoming
            .open
            .checked_sub(shares)
            .expect("no more fills than is open");
        incoming.owner.filled = incoming
            .owner
            .filled
            .checked_add(shares)
            .expect("an order's size fits in 32 bits");

        let (buyer, seller) = match incoming.side {
            Side::Buy => (incoming.owner.account, waiting.account),
            Side::Sell => (waiting.account, incoming.owner.account),
        };
        let money = cost(shares, price);
        let buyer = self.account_mut(buyer);
        buyer.cash.pay(money);
        buyer
            .shares
            .entry(locate)
            .or_default()
            .receive(u64::from(shares));
        let seller = self.account_mut(seller);
        seller.cash.receive(money);
        seller
            .shares
            .entry(locate)
            .or_default()
            .pay(u64::from(shares));

        for (owner, order, liquidity) in [
            (incoming.owner, incoming.number, Liquidity::Removed),
            (waiting, maker.id, Liquidity::Added),
        ] {
            events.push(reply(
                time,
                owner.account,
                ReplyBody::Executed {
                    request: owner.request,
                    order,
                    shares,
                    price: u64::from(price),
                    liquidity,
                    match_number,
                },
            ));
        }
        events.push(feed(
            locate,
            time,
            Body::OrderExecuted {
                order: maker.id,
                shares,
                match_number,
                price: None,
                printable: true,
            },
        ));
    }

    fn rest(&mut self, incoming: Incoming) {
        let owner = incoming.owner;
        self.stock_mut(owner.locate)
            .book
            .add(Order {
                id: incoming.number,
                side: incoming.side,
                price: Price(incoming.price),
                shares: incoming.open,
            })
            .expect("a new order number and at least one share");
        self.orders.insert(incoming.number, owner);
        self.account_mut(owner.account)
            .live
            .insert(owner.request, incoming.number);
    }

    fn remove(&mut self, number: u64, shares: u32) -> u32 {
        let order = self.orders[&number];
        let resting = self.resting(number);
        self.stock_mut(order.locate)
            .book
            .reduce(number, shares)
            .expect("no more is removed than is waiting");
        let left = resting
            .shares
            .checked_sub(shares)
            .expect("no more is removed than is waiting");
        let state = self.account_mut(order.account);
        state.backing(resting.side, order.locate).release(needed(
            resting.side,
            shares,
            resting.price.0,
        ));
        if left == 0 {
            state.live.remove(&order.request);
            self.orders.remove(&number);
        }
        left
    }

    fn resting(&self, number: u64) -> Order {
        let locate = self.orders[&number].locate;
        self.stock(locate)
            .book
            .get(number)
            .expect("every open order is in its book")
    }

    fn next_order(&mut self) -> u64 {
        self.last_order = self
            .last_order
            .checked_add(1)
            .expect("fewer than 2^64 orders");
        self.last_order
    }
}

fn valid_price(price: u64) -> Option<u32> {
    let price = u32::try_from(price).ok()?;
    let in_range = price > 0 && price <= HIGHEST_PRICE;
    let on_tick = price < ONE_DOLLAR || price.is_multiple_of(ONE_CENT);
    (in_range && on_tick).then_some(price)
}

fn not_enough(side: Side) -> RejectReason {
    match side {
        Side::Buy => RejectReason::NotEnoughCash,
        Side::Sell => RejectReason::NotEnoughShares,
    }
}

fn reply(time: u64, account: Account, body: ReplyBody) -> Event {
    Event::Reply(Reply {
        account,
        time,
        body,
    })
}

fn rejected(
    time: u64,
    account: Account,
    request: u32,
    reason: RejectReason,
    client_order_id: ClientOrderId,
) -> Event {
    reply(
        time,
        account,
        ReplyBody::Rejected {
            request,
            reason,
            client_order_id,
        },
    )
}
