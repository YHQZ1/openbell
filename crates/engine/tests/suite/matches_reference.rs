use std::collections::BTreeMap;

use openbell_engine::{
    Account, CancelReason, Command, Engine, Event, RejectReason, ReplyBody, SetupError,
};
use openbell_protocol::itch::Side;
use openbell_replay::Market;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;

use crate::generator::{Step, steps};
use crate::reference::Reference;

const ACCOUNTS: [Account; 7] = [
    Account(1),
    Account(2),
    Account(3),
    Account(4),
    Account(5),
    Account(6),
    Account(9),
];
const SIDES: [Side; 2] = [Side::Buy, Side::Sell];

#[derive(Clone, Copy, Debug, Default)]
struct Life {
    size: u64,
    filled: u64,
    cancelled: u64,
    order: u64,
}

#[derive(Default)]
struct Day {
    engine: Engine,
    copy: Engine,
    reference: Reference,
    feed: Market,
    lives: BTreeMap<(Account, u32), Life>,
    cash_deposited: u128,
    shares_deposited: Vec<u128>,
    seen: BTreeMap<&'static str, u64>,
    time: u64,
}

impl Day {
    fn run(&mut self, step: Step) {
        let command = step.command(&self.reference);
        self.time += 1;
        let before = self.waiting_filled(&command);

        let mut events = Vec::new();
        self.engine.apply(self.time, &command, &mut events);
        let expected = self.reference.apply(self.time, &command);
        assert_eq!(events, expected, "events differ for {command:?}");

        self.replay(&command, &events);
        self.count(&command, &events, before);
        self.record_deposit(&command, &events);
        self.follow_orders(&events);
        self.check_balances();
        self.check_books();
        self.check_lives();
        self.check_carried_over();
    }

    fn check_carried_over(&self) {
        for account in ACCOUNTS {
            assert_eq!(self.engine.joined(account), self.reference.joined(account));
        }
        assert_eq!(self.engine.carry_over(), self.reference.carry_over());
    }

    fn replay(&mut self, command: &Command, events: &[Event]) {
        let mut bytes = Vec::new();
        command.encode(&mut bytes);
        let decoded = Command::decode(&bytes).expect("an encoded command decodes");
        assert_eq!(decoded, *command);
        let mut replayed = Vec::new();
        self.copy.apply(self.time, &decoded, &mut replayed);
        assert_eq!(replayed, events);
        assert_eq!(self.copy.fingerprint(), self.engine.fingerprint());
    }

    fn record_deposit(&mut self, command: &Command, events: &[Event]) {
        self.shares_deposited
            .resize(self.reference.stocks().len(), 0);
        if !events.is_empty() {
            return;
        }
        match *command {
            Command::Join { amount, .. } | Command::DepositCash { amount, .. } => {
                self.cash_deposited += u128::from(amount);
            }
            Command::DepositShares { symbol, shares, .. } => {
                let stock = self.reference.stocks().iter().position(|&s| s == symbol);
                self.shares_deposited[stock.expect("a known stock")] += u128::from(shares);
            }
            _ => {}
        }
    }

    fn check_balances(&self) {
        let mut cash = 0;
        let mut shares = vec![0; self.reference.stocks().len()];
        for account in ACCOUNTS {
            let held = self.engine.cash(account);
            assert_eq!(held.is_some(), self.reference.has_account(account));
            let held = held.unwrap_or_default();
            assert_eq!(held, self.reference.holding(account, Side::Buy, 0));
            assert!(held.set_aside <= held.total);
            cash += u128::from(held.total);
            for (stock, total) in shares.iter_mut().enumerate() {
                let held = self.engine.shares(account, stock as u16 + 1);
                assert_eq!(held, self.reference.holding(account, Side::Sell, stock));
                assert!(held.set_aside <= held.total);
                *total += u128::from(held.total);
            }
            self.check_set_aside(account);
        }
        assert_eq!(cash, self.cash_deposited);
        assert_eq!(shares, self.shares_deposited);
    }

    fn check_set_aside(&self, account: Account) {
        let mut cash = 0;
        for stock in 0..self.reference.stocks().len() {
            let locate = stock as u16 + 1;
            let book = self.engine.book(locate).expect("an added stock");
            let mine = |side| {
                book.orders(side).filter(|order| {
                    self.engine
                        .order(order.id)
                        .expect("a waiting order")
                        .account
                        == account
                })
            };
            cash += mine(Side::Buy)
                .map(|order| u64::from(order.shares) * u64::from(order.price.0))
                .sum::<u64>();
            let shares: u64 = mine(Side::Sell).map(|order| u64::from(order.shares)).sum();
            assert_eq!(self.engine.shares(account, locate).set_aside, shares);
        }
        assert_eq!(
            self.engine.cash(account).unwrap_or_default().set_aside,
            cash
        );
    }

    fn check_books(&self) {
        for (stock, &symbol) in self.reference.stocks().iter().enumerate() {
            let locate = stock as u16 + 1;
            let book = self.engine.book(locate).expect("an added stock");
            let rebuilt = self.feed.book(locate).expect("the feed named the stock");
            assert_eq!(self.feed.symbol(locate), Some(symbol));
            for side in SIDES {
                let line: Vec<_> = book.orders(side).collect();
                let expected: Vec<_> = self
                    .reference
                    .line(stock, side)
                    .iter()
                    .map(|o| (o.number, o.price, o.open, o.account, o.request, o.filled))
                    .collect();
                let actual: Vec<_> = line
                    .iter()
                    .map(|o| {
                        let open = self.engine.order(o.id).expect("a waiting order");
                        let price = u64::from(o.price.0);
                        (
                            o.id,
                            price,
                            o.shares,
                            open.account,
                            open.request,
                            open.filled,
                        )
                    })
                    .collect();
                assert_eq!(actual, expected);
                assert_eq!(rebuilt.orders(side).collect::<Vec<_>>(), line);
            }
            if let (Some(bid), Some(ask)) = (book.best_bid(), book.best_ask()) {
                assert!(bid.price < ask.price, "locked or crossed");
            }
        }
        assert!(self.engine.book(0).is_none());
        let stats = self.feed.stats();
        assert!(stats.refused.is_empty(), "{:?}", stats.refused);
        assert_eq!(stats.out_of_turn.count, 0);
        assert_eq!(stats.locked.count, 0);
        assert_eq!(stats.crossed.count, 0);
    }

    fn follow_orders(&mut self, events: &[Event]) {
        for event in events {
            let reply = match event {
                Event::Feed(message) => {
                    self.feed.apply(message);
                    continue;
                }
                Event::Reply(reply) => reply,
                Event::Refused { .. } => continue,
            };
            let account = reply.account;
            match reply.body {
                ReplyBody::Accepted {
                    request,
                    order,
                    shares,
                    ..
                } => {
                    let life = Life {
                        size: u64::from(shares),
                        order,
                        ..Life::default()
                    };
                    assert!(self.lives.insert((account, request), life).is_none());
                }
                ReplyBody::Replaced {
                    original,
                    request,
                    order,
                    shares,
                    open,
                    ..
                } => {
                    let old = self
                        .lives
                        .remove(&(account, original))
                        .expect("a known order");
                    assert_eq!(u64::from(shares - open), old.filled);
                    let life = Life {
                        size: u64::from(shares),
                        filled: old.filled,
                        cancelled: 0,
                        order,
                    };
                    assert!(self.lives.insert((account, request), life).is_none());
                }
                ReplyBody::Executed {
                    request, shares, ..
                } => self.life(account, request).filled += u64::from(shares),
                ReplyBody::Cancelled {
                    request, shares, ..
                }
                | ReplyBody::SelfTradePrevented {
                    request, shares, ..
                } => self.life(account, request).cancelled += u64::from(shares),
                ReplyBody::Rejected { .. } => {}
            }
        }
    }

    fn life(&mut self, account: Account, request: u32) -> &mut Life {
        self.lives
            .get_mut(&(account, request))
            .expect("a known order")
    }

    fn check_lives(&self) {
        for life in self.lives.values() {
            let waiting = self
                .reference
                .waiting
                .iter()
                .find(|order| order.number == life.order)
                .map_or(0, |order| u64::from(order.open));
            assert_eq!(
                life.size,
                life.filled + life.cancelled + waiting,
                "{life:?}"
            );
        }
    }

    fn waiting_filled(&self, command: &Command) -> Option<u32> {
        let (account, request) = match *command {
            Command::Replace {
                account, original, ..
            } => (account, original),
            Command::Cancel {
                account, request, ..
            } => (account, request),
            _ => return None,
        };
        self.reference
            .waiting
            .iter()
            .find(|o| o.account == account && o.request == request)
            .map(|o| o.filled)
    }

    fn see(&mut self, case: &'static str) {
        *self.seen.entry(case).or_default() += 1;
    }

    fn count(&mut self, command: &Command, events: &[Event], filled: Option<u32>) {
        let partly_filled = filled.is_some_and(|filled| filled > 0);
        match command {
            Command::Enter { .. } | Command::Refuse { .. } if events.is_empty() => {
                self.see("resent order ignored");
            }
            Command::Replace { .. } if events.is_empty() && filled.is_none() => {
                self.see("replace of an order that is not live");
            }
            Command::Replace { .. } if events.is_empty() => {
                self.see("replace with a used number");
            }
            Command::Cancel { .. } if events.is_empty() && filled.is_none() => {
                self.see("cancel of an order that is not live");
            }
            Command::Cancel { .. } if events.is_empty() => {
                self.see("cancel to no smaller size");
            }
            Command::CloseMarket if events.len() > 1 => self.see("close with orders waiting"),
            Command::Join { .. } if events.is_empty() => self.see("joined"),
            Command::Join { .. } => self.see("join refused"),
            _ => {}
        }
        let mut fills = 0;
        let mut prices = Vec::new();
        for event in events {
            let reply = match event {
                Event::Reply(reply) => reply,
                Event::Refused { reason, .. } => {
                    if *reason == SetupError::TooMuch {
                        self.see("deposit refused as too much");
                    }
                    continue;
                }
                Event::Feed(_) => continue,
            };
            match reply.body {
                ReplyBody::Executed {
                    price, liquidity, ..
                } => {
                    if liquidity == openbell_engine::Liquidity::Removed {
                        fills += 1;
                        prices.push(price);
                        if let Command::Enter { price: limit, .. } = *command
                            && limit != price
                        {
                            self.see("fill at a better price");
                        }
                    }
                }
                ReplyBody::Replaced { open, .. } => {
                    self.see("replaced");
                    if partly_filled {
                        self.see("replace of a partly filled order");
                    }
                    let took = events.iter().any(|event| {
                        matches!(event, Event::Reply(r) if matches!(r.body, ReplyBody::Executed { .. }))
                    });
                    if took {
                        self.see("replace that trades at once");
                    }
                    assert!(open > 0);
                }
                ReplyBody::SelfTradePrevented { .. } => self.see("self-trade prevented"),
                ReplyBody::Cancelled { reason, .. } => match reason {
                    CancelReason::Requested => {
                        let whole = events.iter().any(|event| {
                            matches!(event, Event::Feed(m) if matches!(m.body, openbell_protocol::itch::Body::OrderDeleted { .. }))
                        });
                        self.see(if whole { "cancelled whole" } else { "shrunk" });
                        if partly_filled {
                            self.see("cancel of a partly filled order");
                        }
                    }
                    CancelReason::InvalidReplace => self.see("invalid replace cancels"),
                    CancelReason::ImmediateOrCancel => self.see("IOC remainder cancelled"),
                    CancelReason::MarketClosed => {}
                },
                ReplyBody::Rejected { reason, .. } => {
                    let replacing = matches!(command, Command::Replace { .. });
                    match reason {
                        RejectReason::NotEnoughCash if replacing => {
                            self.see("replace without the cash");
                        }
                        RejectReason::NotEnoughShares if replacing => {
                            self.see("replace without the shares");
                        }
                        RejectReason::NotEnoughCash => self.see("out of cash"),
                        RejectReason::NotEnoughShares => self.see("out of shares"),
                        RejectReason::InvalidSize => self.see("invalid size"),
                        RejectReason::InvalidPrice => self.see("invalid price"),
                        RejectReason::UnknownStock => self.see("unknown stock"),
                        RejectReason::UnknownAccount => self.see("unknown account"),
                        RejectReason::MarketNotOpen => self.see("market not open"),
                        RejectReason::Unsupported(_) => self.see("refused as unsupported"),
                    }
                }
                ReplyBody::Accepted { .. } => {
                    self.see("accepted");
                    if self.reference.joined(reply.account) {
                        self.see("order by someone who joined");
                    }
                }
            }
        }
        if fills > 1 {
            self.see("one order fills several");
        }
        prices.dedup();
        if prices.len() > 1 {
            self.see("fills across price levels");
        }
    }
}

const CASES: [&str; 33] = [
    "accepted",
    "replaced",
    "resent order ignored",
    "replace with a used number",
    "replace of an order that is not live",
    "replace of a partly filled order",
    "replace that trades at once",
    "replace without the cash",
    "replace without the shares",
    "invalid replace cancels",
    "cancel of an order that is not live",
    "cancel to no smaller size",
    "cancel of a partly filled order",
    "cancelled whole",
    "shrunk",
    "IOC remainder cancelled",
    "self-trade prevented",
    "fill at a better price",
    "one order fills several",
    "fills across price levels",
    "out of cash",
    "out of shares",
    "invalid size",
    "invalid price",
    "unknown stock",
    "unknown account",
    "market not open",
    "refused as unsupported",
    "close with orders waiting",
    "deposit refused as too much",
    "joined",
    "join refused",
    "order by someone who joined",
];

proptest! {
    #[test]
    fn the_engine_agrees_with_the_reference(steps in steps()) {
        let mut day = Day::default();
        for step in steps {
            day.run(step);
        }
    }
}

#[test]
fn the_random_days_reach_every_interesting_case() {
    let mut runner = TestRunner::deterministic();
    let strategy = steps();
    let mut seen: BTreeMap<&str, u64> = BTreeMap::new();
    let mut commands = 0;
    for _ in 0..300 {
        let mut day = Day::default();
        for step in strategy.new_tree(&mut runner).expect("a day").current() {
            day.run(step);
            commands += 1;
        }
        for (case, count) in day.seen {
            *seen.entry(case).or_default() += count;
        }
    }
    println!("{commands} commands");
    for (case, count) in &seen {
        println!("{count:>7}  {case}");
    }
    for case in CASES {
        assert!(seen.get(case).is_some_and(|&n| n >= 20), "too rare: {case}");
    }
}
