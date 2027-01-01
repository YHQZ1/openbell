use std::collections::{BTreeMap, VecDeque};

use openbell_bots::{ExchangeConfig, Plan, Rng, Team, View, symbol};
use openbell_engine::{
    Account, CancelReason, ClientOrderId, Command, Engine, Event, Liquidity, Reply, ReplyBody,
    TimeInForce,
};
use openbell_protocol::itch::{Message, Side};
use openbell_protocol::ouch::{self, ClOrdId, Inbound, OrderDetails, Outbound};

use crate::support::{config, plan};

struct Run {
    sent: Vec<(u32, Inbound)>,
    trades: u64,
    lowest_free_cash: u64,
    one_sided: u64,
    furthest_percent: u64,
}

fn command(account: u32, request: &Inbound) -> Command {
    let account = Account(account);
    let time = |time_in_force| match time_in_force {
        ouch::TimeInForce::Day => TimeInForce::Day,
        ouch::TimeInForce::Ioc => TimeInForce::ImmediateOrCancel,
    };
    match *request {
        Inbound::Enter(order) => Command::Enter {
            account,
            request: order.user_ref,
            side: order.side,
            shares: order.quantity,
            symbol: order.symbol,
            price: order.price,
            time_in_force: time(order.time_in_force),
            client_order_id: ClientOrderId(order.cl_ord_id.0),
        },
        Inbound::Replace(order) => Command::Replace {
            account,
            original: order.orig_user_ref,
            request: order.user_ref,
            shares: order.quantity,
            price: order.price,
            time_in_force: time(order.time_in_force),
            client_order_id: ClientOrderId(order.cl_ord_id.0),
        },
        Inbound::Cancel(cancel) => Command::Cancel {
            account,
            request: cancel.user_ref,
            shares: cancel.quantity,
        },
    }
}

fn outbound(reply: &Reply) -> Outbound {
    let timestamp = reply.time;
    let details = |request, side, quantity, symbol, price| OrderDetails {
        user_ref: request,
        side,
        quantity,
        symbol,
        price,
        time_in_force: ouch::TimeInForce::Day,
        order_number: 0,
        state: ouch::OrderState::Live,
        cl_ord_id: ClOrdId([b' '; 14]),
    };
    match reply.body {
        ReplyBody::Accepted {
            request,
            side,
            shares,
            symbol,
            price,
            ..
        } => Outbound::Accepted {
            timestamp,
            order: details(request, side, shares, symbol, price),
        },
        ReplyBody::Replaced {
            original,
            request,
            side,
            open,
            symbol,
            price,
            ..
        } => Outbound::Replaced {
            timestamp,
            orig_user_ref: original,
            order: details(request, side, open, symbol, price),
        },
        ReplyBody::Cancelled {
            request,
            shares,
            reason,
            ..
        } => Outbound::Canceled {
            timestamp,
            user_ref: request,
            quantity: shares,
            reason: match reason {
                CancelReason::ImmediateOrCancel => ouch::CancelReason::ImmediateOrCancel,
                _ => ouch::CancelReason::UserRequested,
            },
        },
        ReplyBody::SelfTradePrevented {
            request,
            shares,
            prevented,
            price,
            ..
        } => Outbound::AiqCanceled {
            timestamp,
            user_ref: request,
            decremented: shares,
            prevented,
            price,
        },
        ReplyBody::Executed {
            request,
            shares,
            price,
            liquidity,
            match_number,
            ..
        } => Outbound::Executed {
            timestamp,
            user_ref: request,
            quantity: shares,
            price,
            liquidity: match liquidity {
                Liquidity::Added => ouch::Liquidity::Added,
                Liquidity::Removed => ouch::Liquidity::Removed,
            },
            match_number,
        },
        ReplyBody::Rejected { reason, .. } => panic!("account {:?}: {reason:?}", reply.account),
    }
}

#[derive(Default)]
struct Exchange {
    engine: Engine,
    events: Vec<Event>,
    replies: BTreeMap<u32, VecDeque<Outbound>>,
    feed: VecDeque<Message>,
}

impl Exchange {
    fn apply(&mut self, command: &Command) {
        self.engine.apply(0, command, &mut self.events);
        for event in self.events.drain(..) {
            match event {
                Event::Reply(reply) => self
                    .replies
                    .entry(reply.account.0)
                    .or_default()
                    .push_back(outbound(&reply)),
                Event::Feed(message) => self.feed.push_back(message),
                Event::Refused { command, reason } => panic!("{command:?}: {reason:?}"),
            }
        }
    }
}

fn open(config: &ExchangeConfig) -> Exchange {
    let mut exchange = Exchange::default();
    for name in &config.stocks {
        exchange.apply(&Command::AddStock {
            symbol: symbol(name).unwrap(),
        });
    }
    for account in &config.accounts {
        let id = Account(account.id);
        exchange.apply(&Command::OpenAccount { account: id });
        exchange.apply(&Command::DepositCash {
            account: id,
            amount: account.dollars * 10_000,
        });
        for (name, &shares) in &account.shares {
            exchange.apply(&Command::DepositShares {
                account: id,
                symbol: symbol(name).unwrap(),
                shares,
            });
        }
    }
    exchange.apply(&Command::OpenMarket);
    exchange
}

fn take<T>(queue: &mut VecDeque<T>, delays: &mut Rng, all: bool) -> Vec<T> {
    let count = if all {
        queue.len()
    } else {
        usize::try_from(delays.between(0, i64::try_from(queue.len()).unwrap())).unwrap()
    };
    queue.drain(..count).collect()
}

fn simulate(plan: &Plan, steps: u32, delays: u64) -> Run {
    let config = config(plan);
    let mut exchange = open(&config);
    let mut team = Team::new(plan, &config).unwrap();
    let mut delays = Rng::new(delays);
    let mut view = View::default();
    let mut on_the_way: Vec<VecDeque<Inbound>> =
        team.members.iter().map(|_| VecDeque::new()).collect();
    let mut run = Run {
        sent: Vec::new(),
        trades: 0,
        lowest_free_cash: u64::MAX,
        one_sided: 0,
        furthest_percent: 0,
    };
    let settling = 20;
    for step in 0..steps + settling {
        let settle = step >= steps;
        for message in take(&mut exchange.feed, &mut delays, settle) {
            view.apply(&message);
        }
        for ((id, member), outgoing) in (1..).zip(&mut team.members).zip(&mut on_the_way) {
            for reply in take(exchange.replies.entry(id).or_default(), &mut delays, settle) {
                member.bot.hear(&reply).unwrap();
            }
            if !settle {
                for request in member.bot.step(&view) {
                    run.sent.push((id, request));
                    outgoing.push_back(request);
                }
            }
            for request in take(outgoing, &mut delays, settle) {
                exchange.apply(&command(id, &request));
            }
            run.lowest_free_cash = run.lowest_free_cash.min(member.bot.portfolio.free_cash());
        }
        if step > 100 && !settle {
            for (locate, stock) in (1..).zip(&plan.stocks) {
                let book = exchange.engine.book(locate).unwrap();
                match (book.best_bid(), book.best_ask()) {
                    (Some(bid), Some(ask)) => {
                        let reference = stock.price_cents * 100;
                        let middle = u64::from(bid.price.0 + ask.price.0) / 2;
                        run.furthest_percent = run
                            .furthest_percent
                            .max(middle.abs_diff(reference) * 100 / reference);
                    }
                    _ => run.one_sided += 1,
                }
            }
        }
    }
    run.trades = view.trades();

    for (id, member) in (1..).zip(&team.members) {
        let held = &member.bot.portfolio;
        assert!(held.unanswered().is_empty(), "{:?}", held.unanswered());
        assert_eq!(
            exchange.engine.cash(Account(id)).unwrap().total,
            held.cash(),
            "{}",
            member.name
        );
        for (locate, name) in (1..).zip(&config.stocks) {
            let holding = exchange.engine.shares(Account(id), locate);
            let symbol = symbol(name).unwrap();
            assert_eq!(holding.total, held.shares(symbol), "{} {name}", member.name);
            let selling: u64 = held
                .orders()
                .values()
                .filter(|order| order.side == Side::Sell && order.symbol == symbol)
                .map(|order| u64::from(order.open))
                .sum();
            assert_eq!(holding.set_aside, selling, "{} {name}", member.name);
        }
    }
    run
}

#[test]
fn thirty_minutes_of_decisions_keep_a_believable_two_sided_market() {
    let run = simulate(&plan(), 18_000, 1);
    assert!(run.trades > 10_000, "{} trades", run.trades);
    assert_eq!(run.one_sided, 0);
    assert!(run.furthest_percent <= 10, "{}%", run.furthest_percent);
}

#[test]
fn bots_with_little_money_and_few_shares_are_never_refused() {
    let mut plan = plan();
    for trader in &mut plan.bots {
        trader.dollars = 60_000;
        trader.shares_of_each = 600;
    }
    for delays in 1..=4 {
        let run = simulate(&plan, 3_000, delays);
        assert!(run.trades > 100, "{} trades", run.trades);
        assert!(run.lowest_free_cash < 10_000 * 10_000);
    }
}

#[test]
fn the_same_seed_and_the_same_inputs_give_the_same_orders() {
    let orders = |seed| {
        let mut plan = plan();
        plan.seed = seed;
        simulate(&plan, 500, 7).sent
    };
    let first = orders(1);
    assert!(first.len() > 500);
    assert_eq!(first, orders(1));
    assert_ne!(first, orders(2));
}
