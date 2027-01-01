use openbell_engine::{
    Account, CancelReason, Command, Engine, Event, Holding, Liquidity, RejectReason, Reply,
    ReplyBody, SetupError, TimeInForce,
};
use openbell_protocol::itch::{Body, Message, Price, Side, Symbol};

use crate::common::{
    AAA, ASHA, BBB, BEN, CHEN, buy, cancel, cents, client, dollars, market, replace, run, sell,
};

const ZZZ: Symbol = Symbol(*b"ZZZ     ");

fn holding(total: u64, set_aside: u64) -> Holding {
    Holding { total, set_aside }
}

fn replies(events: &[Event]) -> Vec<(Account, ReplyBody)> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Reply(reply) => Some((reply.account, reply.body)),
            _ => None,
        })
        .collect()
}

fn feed(events: &[Event]) -> Vec<Body> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Feed(message) => Some(message.body),
            _ => None,
        })
        .collect()
}

fn rejection(events: &[Event]) -> RejectReason {
    let [
        Event::Reply(Reply {
            body: ReplyBody::Rejected { reason, .. },
            ..
        }),
    ] = events
    else {
        panic!("expected one rejection, got {events:?}");
    };
    *reason
}

fn cancelled(events: &[Event]) -> (u32, CancelReason) {
    let Some(ReplyBody::Cancelled { shares, reason, .. }) =
        replies(events).first().map(|&(_, body)| body)
    else {
        panic!("expected a cancel, got {events:?}");
    };
    (shares, reason)
}

#[test]
fn the_example_in_the_design_has_exact_amounts() {
    let mut engine = market();
    let price = dollars(200) + cents(2);
    let limit = dollars(200) + cents(5);
    run(&mut engine, sell(BEN, 1, 30, price));

    let mut events = Vec::new();
    engine.apply(34_200_000_000_000, &buy(ASHA, 1, 30, limit), &mut events);

    let time = 34_200_000_000_000;
    let reply = |account, body| {
        Event::Reply(Reply {
            account,
            time,
            body,
        })
    };
    let executed = |order, liquidity| ReplyBody::Executed {
        request: 1,
        order,
        shares: 30,
        price,
        liquidity,
        match_number: 1,
    };
    assert_eq!(
        events,
        [
            reply(
                ASHA,
                ReplyBody::Accepted {
                    request: 1,
                    order: 2,
                    side: Side::Buy,
                    shares: 30,
                    symbol: AAA,
                    price: limit,
                    time_in_force: TimeInForce::Day,
                    client_order_id: client(b'a'),
                }
            ),
            reply(ASHA, executed(2, Liquidity::Removed)),
            reply(BEN, executed(1, Liquidity::Added)),
            Event::Feed(Message {
                locate: 1,
                tracking: 0,
                timestamp: time,
                body: Body::OrderExecuted {
                    order: 1,
                    shares: 30,
                    match_number: 1,
                    price: None,
                    printable: true,
                },
            }),
        ]
    );
    let spent = 60_006_000;
    assert_eq!(engine.cash(ASHA), Some(holding(dollars(10_000) - spent, 0)));
    assert_eq!(engine.cash(BEN), Some(holding(dollars(10_000) + spent, 0)));
    assert_eq!(engine.shares(ASHA, 1), holding(130, 0));
    assert_eq!(engine.shares(BEN, 1), holding(70, 0));
}

#[test]
fn buying_sets_aside_the_most_it_can_cost() {
    let mut engine = market();
    run(&mut engine, buy(ASHA, 1, 30, dollars(200) + cents(5)));
    assert_eq!(
        engine.cash(ASHA),
        Some(holding(dollars(10_000), 60_015_000))
    );
}

#[test]
fn an_order_appears_in_the_feed_only_once_it_waits() {
    let mut engine = market();
    let events = run(&mut engine, sell(BEN, 1, 10, dollars(10)));
    assert_eq!(
        feed(&events),
        [Body::AddOrder {
            order: 1,
            side: Side::Sell,
            shares: 10,
            symbol: AAA,
            price: Price(100_000),
            firm: None,
        }]
    );
    let events = run(&mut engine, buy(ASHA, 1, 15, dollars(10)));
    assert!(matches!(
        feed(&events)[..],
        [
            Body::OrderExecuted { order: 1, .. },
            Body::AddOrder {
                order: 2,
                shares: 5,
                ..
            }
        ]
    ));
}

#[test]
fn sizes_from_one_to_999999_are_accepted() {
    let mut engine = market();
    for shares in [0, 1_000_000, u32::MAX] {
        let mut engine = market();
        let events = run(&mut engine, buy(ASHA, 1, shares, 1));
        assert_eq!(rejection(&events), RejectReason::InvalidSize);
    }
    for (request, shares) in [(1, 1), (2, 999_999)] {
        let events = run(&mut engine, buy(ASHA, request, shares, 1));
        assert!(matches!(replies(&events)[0].1, ReplyBody::Accepted { .. }));
    }
}

#[test]
fn prices_must_be_in_range_and_on_the_tick() {
    let refused = [
        0,
        dollars(1) + 1,
        dollars(1) + 99,
        1_999_999_901,
        dollars(200_000),
        (1 << 32) + dollars(1),
        u64::MAX,
    ];
    for price in refused {
        let mut engine = market();
        let events = run(&mut engine, sell(ASHA, 1, 1, price));
        assert_eq!(rejection(&events), RejectReason::InvalidPrice, "{price}");
    }
    for price in [1, 9_999, dollars(1), dollars(1) + 100, 1_999_999_900] {
        let mut engine = market();
        let events = run(&mut engine, sell(ASHA, 1, 1, price));
        assert!(
            matches!(replies(&events)[0].1, ReplyBody::Accepted { .. }),
            "{price}"
        );
    }
}

#[test]
fn regression_an_order_too_large_to_pay_for_is_refused_however_large() {
    let costs_nothing_in_32_bits = (65_536, 1_638_400);
    for (shares, price) in [costs_nothing_in_32_bits, (999_999, 1_999_999_900)] {
        let mut engine = market();
        let events = run(&mut engine, buy(ASHA, 1, shares, price));
        assert_eq!(rejection(&events), RejectReason::NotEnoughCash);
        assert_eq!(engine.cash(ASHA), Some(holding(dollars(10_000), 0)));
    }
}

#[test]
fn an_unknown_stock_and_a_market_that_is_not_open_are_rejected() {
    let mut engine = market();
    let mut unknown = buy(ASHA, 1, 1, dollars(1));
    if let Command::Enter { symbol, .. } = &mut unknown {
        *symbol = ZZZ;
    }
    assert_eq!(
        rejection(&run(&mut engine, unknown)),
        RejectReason::UnknownStock
    );
    run(&mut engine, Command::CloseMarket);
    let events = run(&mut engine, buy(ASHA, 2, 1, dollars(1)));
    assert_eq!(rejection(&events), RejectReason::MarketNotOpen);

    let mut early = Engine::default();
    run(&mut early, Command::AddStock { symbol: AAA });
    run(&mut early, Command::OpenAccount { account: ASHA });
    let events = run(&mut early, buy(ASHA, 1, 1, dollars(1)));
    assert_eq!(rejection(&events), RejectReason::MarketNotOpen);
}

#[test]
fn cash_and_shares_cannot_be_used_twice() {
    let mut engine = market();
    run(&mut engine, buy(ASHA, 1, 60, dollars(100)));
    let events = run(&mut engine, buy(ASHA, 2, 41, dollars(100)));
    assert_eq!(rejection(&events), RejectReason::NotEnoughCash);
    run(&mut engine, buy(ASHA, 3, 40, dollars(100)));
    assert_eq!(
        engine.cash(ASHA),
        Some(holding(dollars(10_000), dollars(10_000)))
    );

    run(&mut engine, sell(BEN, 1, 100, dollars(101)));
    let events = run(&mut engine, sell(BEN, 2, 1, dollars(101)));
    assert_eq!(rejection(&events), RejectReason::NotEnoughShares);
}

#[test]
fn a_rejected_order_uses_up_its_number() {
    let mut engine = market();
    let events = run(&mut engine, buy(ASHA, 5, 0, dollars(1)));
    assert_eq!(rejection(&events), RejectReason::InvalidSize);
    for request in [0, 4, 5] {
        assert_eq!(run(&mut engine, buy(ASHA, request, 1, dollars(1))), []);
    }
    assert!(!run(&mut engine, buy(ASHA, 6, 1, dollars(1))).is_empty());
}

#[test]
fn a_replace_or_cancel_of_an_order_that_is_not_live_is_ignored() {
    let mut engine = market();
    run(&mut engine, buy(ASHA, 1, 1, dollars(1)));
    run(&mut engine, cancel(ASHA, 1, 0));
    assert_eq!(run(&mut engine, cancel(ASHA, 1, 0)), []);
    assert_eq!(run(&mut engine, replace(ASHA, 1, 2, 1, dollars(1))), []);
    assert_eq!(run(&mut engine, replace(BEN, 1, 2, 1, dollars(1))), []);
    assert_eq!(run(&mut engine, cancel(Account(9), 1, 0)), []);
    assert_eq!(
        run(&mut engine, replace(Account(9), 1, 2, 1, dollars(1))),
        []
    );
    assert!(!run(&mut engine, buy(ASHA, 2, 1, dollars(1))).is_empty());
}

#[test]
fn a_replace_with_a_used_number_changes_nothing() {
    let mut engine = market();
    run(&mut engine, buy(ASHA, 1, 5, dollars(10)));
    run(&mut engine, buy(ASHA, 2, 5, dollars(10)));
    let before = engine.fingerprint();
    for price in [dollars(11), 0] {
        assert_eq!(run(&mut engine, replace(ASHA, 1, 2, 5, price)), []);
    }
    assert_eq!(engine.fingerprint(), before);
}

#[test]
fn an_invalid_replace_cancels_the_original_and_keeps_the_number() {
    let invalid = [
        (0, dollars(10)),
        (1_000_000, dollars(10)),
        (3, dollars(10)),
        (2, dollars(10)),
        (5, 0),
        (5, dollars(10) + 1),
    ];
    for (shares, price) in invalid {
        let mut engine = market();
        run(&mut engine, buy(ASHA, 1, 10, dollars(10)));
        run(&mut engine, sell(BEN, 1, 3, dollars(10)));
        let events = run(&mut engine, replace(ASHA, 1, 2, shares, price));
        assert_eq!(cancelled(&events), (7, CancelReason::InvalidReplace));
        assert_eq!(feed(&events), [Body::OrderDeleted { order: 1 }]);
        assert_eq!(engine.cash(ASHA).unwrap().set_aside, 0);
        assert!(!run(&mut engine, buy(ASHA, 2, 1, dollars(1))).is_empty());
    }
}

#[test]
fn a_replacement_size_counts_the_shares_already_filled() {
    let mut engine = market();
    run(&mut engine, buy(ASHA, 1, 10, dollars(10)));
    run(&mut engine, sell(BEN, 1, 3, dollars(10)));
    let events = run(&mut engine, replace(ASHA, 1, 2, 8, dollars(9)));
    assert!(matches!(
        replies(&events)[..],
        [(
            ASHA,
            ReplyBody::Replaced {
                original: 1,
                request: 2,
                order: 3,
                shares: 8,
                open: 5,
                ..
            }
        )]
    ));
    assert_eq!(
        feed(&events),
        [Body::OrderReplaced {
            old: 1,
            new: 3,
            shares: 5,
            price: Price(90_000),
        }]
    );
    assert_eq!(engine.cash(ASHA).unwrap().set_aside, dollars(45));
    assert_eq!(engine.order(3).unwrap().filled, 3);
}

#[test]
fn a_replace_without_enough_money_keeps_the_original() {
    let mut engine = market();
    run(&mut engine, buy(ASHA, 1, 50, dollars(100)));
    let events = run(&mut engine, replace(ASHA, 1, 2, 101, dollars(100)));
    assert_eq!(rejection(&events), RejectReason::NotEnoughCash);
    assert_eq!(engine.cash(ASHA).unwrap().set_aside, dollars(5_000));
    assert_eq!(run(&mut engine, buy(ASHA, 2, 1, dollars(1))), []);

    let events = run(&mut engine, replace(ASHA, 1, 3, 100, dollars(100)));
    assert!(matches!(replies(&events)[0].1, ReplyBody::Replaced { .. }));
    assert_eq!(engine.cash(ASHA).unwrap().set_aside, dollars(10_000));
}

#[test]
fn a_replacement_goes_to_the_back_of_the_line_but_a_shrunk_order_stays() {
    let mut engine = market();
    run(&mut engine, sell(ASHA, 1, 10, dollars(10)));
    run(&mut engine, sell(BEN, 1, 10, dollars(10)));
    run(&mut engine, cancel(ASHA, 1, 9));
    let line = |engine: &Engine| -> Vec<u64> {
        let book = engine.book(1).unwrap();
        book.orders(Side::Sell).map(|order| order.id).collect()
    };
    assert_eq!(line(&engine), [1, 2]);
    run(&mut engine, replace(ASHA, 1, 2, 9, dollars(10)));
    assert_eq!(line(&engine), [2, 3]);
}

#[test]
fn a_replacement_that_crosses_leaves_the_feed_then_trades() {
    let mut engine = market();
    run(&mut engine, sell(BEN, 1, 4, dollars(11)));
    run(&mut engine, buy(ASHA, 1, 10, dollars(10)));
    let events = run(&mut engine, replace(ASHA, 1, 2, 10, dollars(11)));
    assert!(matches!(
        feed(&events)[..],
        [
            Body::OrderDeleted { order: 2 },
            Body::OrderExecuted { order: 1, .. },
            Body::AddOrder {
                order: 3,
                shares: 6,
                ..
            }
        ]
    ));
}

#[test]
fn cancel_takes_the_intended_total_size_including_filled_shares() {
    let mut engine = market();
    run(&mut engine, buy(ASHA, 1, 10, dollars(10)));
    run(&mut engine, sell(BEN, 1, 3, dollars(10)));
    for size in [10, 11, u32::MAX] {
        assert_eq!(run(&mut engine, cancel(ASHA, 1, size)), []);
    }
    let events = run(&mut engine, cancel(ASHA, 1, 8));
    assert_eq!(cancelled(&events), (2, CancelReason::Requested));
    assert_eq!(
        feed(&events),
        [Body::OrderCancelled {
            order: 1,
            shares: 2
        }]
    );
    let events = run(&mut engine, cancel(ASHA, 1, 2));
    assert_eq!(cancelled(&events), (5, CancelReason::Requested));
    assert_eq!(feed(&events), [Body::OrderDeleted { order: 1 }]);
    assert_eq!(engine.cash(ASHA).unwrap().set_aside, 0);
}

#[test]
fn trading_with_yourself_cancels_the_older_order() {
    let mut engine = market();
    run(&mut engine, sell(ASHA, 1, 10, dollars(10)));
    run(&mut engine, sell(BEN, 1, 2, dollars(10)));
    let events = run(&mut engine, buy(ASHA, 2, 4, dollars(10)));
    assert_eq!(
        replies(&events)[1],
        (
            ASHA,
            ReplyBody::SelfTradePrevented {
                request: 1,
                order: 1,
                shares: 10,
                prevented: 4,
                price: dollars(10),
            }
        )
    );
    assert!(matches!(
        feed(&events)[..],
        [
            Body::OrderDeleted { order: 1 },
            Body::OrderExecuted {
                order: 2,
                shares: 2,
                ..
            },
            Body::AddOrder {
                order: 3,
                shares: 2,
                ..
            }
        ]
    ));
    assert_eq!(engine.shares(ASHA, 1), holding(102, 0));
}

#[test]
fn closing_cancels_every_waiting_order_and_cannot_be_undone() {
    let mut engine = market();
    run(&mut engine, sell(BEN, 1, 5, dollars(12)));
    run(&mut engine, buy(ASHA, 1, 5, dollars(9)));
    run(&mut engine, buy(CHEN, 1, 5, dollars(10)));
    let events = run(&mut engine, Command::CloseMarket);
    let who: Vec<Account> = replies(&events).iter().map(|&(who, _)| who).collect();
    assert_eq!(who, [CHEN, ASHA, BEN]);
    assert_eq!(feed(&events).len(), 4);
    assert_eq!(feed(&events)[3], Body::SystemEvent { code: b'M' });
    for account in [ASHA, BEN, CHEN] {
        assert_eq!(engine.cash(account).unwrap().set_aside, 0);
        assert_eq!(engine.shares(account, 1).set_aside, 0);
    }
    for command in [Command::OpenMarket, Command::CloseMarket] {
        assert!(matches!(
            run(&mut engine, command)[..],
            [Event::Refused { .. }]
        ));
    }
}

#[test]
fn a_refused_request_uses_up_its_number() {
    let mut engine = market();
    let refuse = Command::Refuse {
        account: ASHA,
        request: 3,
        reason: 17,
        client_order_id: client(b'h'),
    };
    let events = run(&mut engine, refuse);
    assert_eq!(rejection(&events), RejectReason::Unsupported(17));
    assert_eq!(run(&mut engine, refuse), []);
    assert_eq!(run(&mut engine, buy(ASHA, 3, 1, dollars(1))), []);
}

#[test]
fn an_account_that_was_never_opened_is_rejected() {
    let mut engine = market();
    let stranger = Account(9);
    let events = run(&mut engine, buy(stranger, 1, 1, dollars(1)));
    assert_eq!(rejection(&events), RejectReason::UnknownAccount);
    assert_eq!(engine.cash(stranger), None);
}

#[test]
fn setup_commands_that_cannot_be_done_are_refused() {
    let mut engine = market();
    let cases = [
        (Command::AddStock { symbol: AAA }, SetupError::StockExists),
        (
            Command::OpenAccount { account: ASHA },
            SetupError::AccountExists,
        ),
        (
            Command::DepositCash {
                account: Account(9),
                amount: 1,
            },
            SetupError::UnknownAccount,
        ),
        (
            Command::DepositShares {
                account: Account(9),
                symbol: AAA,
                shares: 1,
            },
            SetupError::UnknownAccount,
        ),
        (
            Command::DepositShares {
                account: ASHA,
                symbol: BBB,
                shares: 1,
            },
            SetupError::UnknownStock,
        ),
        (Command::OpenMarket, SetupError::MarketAlreadyOpened),
    ];
    for (command, reason) in cases {
        let before = engine.cash(ASHA);
        assert_eq!(
            run(&mut engine, command),
            [Event::Refused { command, reason }]
        );
        assert_eq!(engine.cash(ASHA), before);
    }
    let close = Command::CloseMarket;
    assert_eq!(
        run(&mut Engine::default(), close),
        [Event::Refused {
            command: close,
            reason: SetupError::MarketNotOpen
        }]
    );
}

#[test]
fn stocks_are_numbered_from_one_until_the_numbers_run_out() {
    let mut engine = Engine::default();
    let stock = |number: u64| Command::AddStock {
        symbol: Symbol(number.to_be_bytes()),
    };
    for number in 1..=u64::from(u16::MAX) {
        let events = run(&mut engine, stock(number));
        let [Event::Feed(message)] = events[..] else {
            panic!("stock {number} was not added: {events:?}");
        };
        assert_eq!(u64::from(message.locate), number);
    }
    let command = stock(u64::from(u16::MAX) + 1);
    assert_eq!(
        run(&mut engine, command),
        [Event::Refused {
            command,
            reason: SetupError::TooManyStocks
        }]
    );
}

#[test]
fn deposits_stop_where_any_balance_could_overflow() {
    let mut engine = market();
    let room = u64::MAX - dollars(30_000);
    let deposit = |account, amount| Command::DepositCash { account, amount };
    assert!(matches!(
        run(&mut engine, deposit(ASHA, room + 1))[..],
        [Event::Refused {
            reason: SetupError::TooMuch,
            ..
        }]
    ));
    assert_eq!(run(&mut engine, deposit(ASHA, room)), []);
    assert!(matches!(
        run(&mut engine, deposit(BEN, 1))[..],
        [Event::Refused {
            reason: SetupError::TooMuch,
            ..
        }]
    ));

    let more = |account, shares| Command::DepositShares {
        account,
        symbol: AAA,
        shares,
    };
    assert!(matches!(
        run(&mut engine, more(CHEN, u64::MAX - 299))[..],
        [Event::Refused {
            reason: SetupError::TooMuch,
            ..
        }]
    ));
    assert_eq!(run(&mut engine, more(CHEN, u64::MAX - 300)), []);

    let most = 999_999 * 1_999_999_900;
    run(&mut engine, sell(CHEN, 1, 999_999, 1_999_999_900));
    run(&mut engine, buy(ASHA, 1, 999_999, 1_999_999_900));
    assert_eq!(engine.cash(CHEN), Some(holding(dollars(10_000) + most, 0)));
    assert_eq!(
        engine.cash(ASHA),
        Some(holding(dollars(10_000) + room - most, 0))
    );
    assert_eq!(engine.shares(ASHA, 1), holding(100 + 999_999, 0));
    assert_eq!(engine.shares(CHEN, 1).total, u64::MAX - 200 - 999_999);
}

#[test]
fn a_seller_can_be_paid_when_all_the_money_there_can_be_has_been_deposited() {
    let mut engine = market();
    let room = u64::MAX - dollars(30_000);
    run(
        &mut engine,
        Command::DepositCash {
            account: ASHA,
            amount: room,
        },
    );
    run(&mut engine, buy(ASHA, 1, 100, dollars(100)));
    run(&mut engine, sell(BEN, 1, 100, dollars(100)));
    assert_eq!(engine.cash(BEN).unwrap().total, dollars(20_000));
}

mod lessons_from_version_one {
    use super::*;

    #[test]
    fn a_cancelled_order_never_trades() {
        let mut engine = market();
        run(&mut engine, sell(BEN, 1, 10, dollars(10)));
        run(&mut engine, cancel(BEN, 1, 0));
        let events = run(&mut engine, buy(ASHA, 1, 10, dollars(10)));
        assert!(matches!(
            replies(&events)[..],
            [(ASHA, ReplyBody::Accepted { .. })]
        ));
    }

    #[test]
    fn fills_add_up_to_the_filled_amount() {
        let mut engine = market();
        run(&mut engine, buy(ASHA, 1, 10, dollars(10)));
        run(&mut engine, sell(BEN, 1, 3, dollars(10)));
        run(&mut engine, sell(BEN, 2, 4, dollars(10)));
        assert_eq!(engine.order(1).unwrap().filled, 7);
        let events = run(&mut engine, cancel(ASHA, 1, 0));
        assert_eq!(cancelled(&events), (3, CancelReason::Requested));
    }

    #[test]
    fn an_order_whose_cost_passes_32_bits_is_still_checked() {
        let mut engine = market();
        let price = 1_999_999_900;
        let shares = 999_999;
        let events = run(&mut engine, buy(ASHA, 1, shares, price));
        assert_eq!(rejection(&events), RejectReason::NotEnoughCash);
        assert_eq!(engine.cash(ASHA), Some(holding(dollars(10_000), 0)));
    }

    #[test]
    fn nothing_without_a_price_waits_in_the_book() {
        let mut engine = market();
        let events = run(&mut engine, sell(BEN, 1, 10, 0));
        assert_eq!(rejection(&events), RejectReason::InvalidPrice);
        let mut immediate = sell(BEN, 2, 10, dollars(10));
        if let Command::Enter { time_in_force, .. } = &mut immediate {
            *time_in_force = TimeInForce::ImmediateOrCancel;
        }
        let events = run(&mut engine, immediate);
        assert!(matches!(
            replies(&events)[..],
            [
                (BEN, ReplyBody::Accepted { .. }),
                (
                    BEN,
                    ReplyBody::Cancelled {
                        shares: 10,
                        reason: CancelReason::ImmediateOrCancel,
                        ..
                    }
                )
            ]
        ));
        assert_eq!(feed(&events), []);
        assert_eq!(engine.book(1).unwrap().best_ask(), None);
        assert_eq!(engine.shares(BEN, 1), holding(100, 0));
    }

    #[test]
    fn every_accepted_order_ends_in_a_reported_state() {
        let mut engine = market();
        run(&mut engine, sell(BEN, 1, 4, dollars(10)));
        let mut events = run(&mut engine, buy(ASHA, 1, 10, dollars(10)));
        events.extend(run(&mut engine, Command::CloseMarket));
        let reported: u32 = replies(&events)
            .iter()
            .filter(|&&(account, _)| account == ASHA)
            .map(|&(_, body)| match body {
                ReplyBody::Executed { shares, .. } | ReplyBody::Cancelled { shares, .. } => shares,
                _ => 0,
            })
            .sum();
        assert_eq!(reported, 10);
    }

    #[test]
    fn a_balance_is_never_stale() {
        let mut engine = market();
        run(&mut engine, sell(BEN, 1, 100, dollars(100)));
        run(&mut engine, buy(ASHA, 1, 100, dollars(100)));
        let events = run(&mut engine, buy(ASHA, 2, 1, dollars(1)));
        assert_eq!(rejection(&events), RejectReason::NotEnoughCash);
        let events = run(&mut engine, sell(ASHA, 3, 200, dollars(100)));
        assert!(matches!(replies(&events)[0].1, ReplyBody::Accepted { .. }));
    }

    #[test]
    fn a_better_price_leaves_no_cash_locked() {
        let mut engine = market();
        run(&mut engine, sell(BEN, 1, 10, dollars(90)));
        run(&mut engine, buy(ASHA, 1, 20, dollars(100)));
        assert_eq!(
            engine.cash(ASHA),
            Some(holding(dollars(10_000 - 900), dollars(1_000)))
        );
    }

    #[test]
    fn a_resent_order_does_not_move_money_twice() {
        let mut engine = market();
        run(&mut engine, sell(BEN, 1, 20, dollars(10)));
        run(&mut engine, buy(ASHA, 1, 10, dollars(10)));
        let before = engine.fingerprint();
        assert_eq!(run(&mut engine, buy(ASHA, 1, 10, dollars(10))), []);
        assert_eq!(engine.fingerprint(), before);
    }

    #[test]
    fn every_part_of_a_split_fill_settles() {
        let mut engine = market();
        run(&mut engine, buy(ASHA, 1, 10, dollars(10)));
        for request in 1..=5 {
            run(&mut engine, sell(BEN, request, 2, dollars(10)));
        }
        assert_eq!(engine.cash(ASHA), Some(holding(dollars(9_900), 0)));
        assert_eq!(engine.cash(BEN), Some(holding(dollars(10_100), 0)));
        assert_eq!(engine.shares(ASHA, 1), holding(110, 0));
        assert_eq!(engine.shares(BEN, 1), holding(90, 0));
    }
}

#[test]
fn joining_opens_an_account_with_its_money_in_one_step_and_only_once() {
    let mut engine = market();
    let dan = Account(1_000);
    let join = |amount| Command::Join {
        account: dan,
        amount,
    };
    assert_eq!(run(&mut engine, join(dollars(100))), []);
    assert_eq!(engine.cash(dan), Some(holding(dollars(100), 0)));
    assert!(engine.joined(dan));
    assert!(!engine.joined(ASHA));
    for (command, reason) in [
        (join(dollars(100)), SetupError::AccountExists),
        (
            Command::Join {
                account: ASHA,
                amount: 1,
            },
            SetupError::AccountExists,
        ),
        (
            Command::Join {
                account: Account(1_001),
                amount: u64::MAX,
            },
            SetupError::TooMuch,
        ),
    ] {
        let before = engine.fingerprint();
        assert_eq!(
            run(&mut engine, command),
            [Event::Refused { command, reason }]
        );
        assert_ne!(engine.fingerprint(), before, "a refusal is history too");
        assert_eq!(engine.cash(dan), Some(holding(dollars(100), 0)));
        assert_eq!(engine.cash(ASHA), Some(holding(dollars(10_000), 0)));
        assert_eq!(engine.cash(Account(1_001)), None);
    }
}

#[test]
fn only_those_who_joined_are_carried_over_with_what_they_hold() {
    let mut engine = market();
    let (dan, eve) = (Account(1_000), Account(1_001));
    for account in [eve, dan] {
        run(
            &mut engine,
            Command::Join {
                account,
                amount: dollars(1_000),
            },
        );
    }
    run(&mut engine, sell(ASHA, 1, 30, dollars(10)));
    run(&mut engine, buy(dan, 1, 20, dollars(10)));
    assert!(engine.is_open());
    run(&mut engine, Command::CloseMarket);
    assert!(!engine.is_open());
    assert_eq!(
        engine.carry_over(),
        [
            Command::Join {
                account: dan,
                amount: dollars(800),
            },
            Command::DepositShares {
                account: dan,
                symbol: AAA,
                shares: 20,
            },
            Command::Join {
                account: eve,
                amount: dollars(1_000),
            },
        ]
    );
}
