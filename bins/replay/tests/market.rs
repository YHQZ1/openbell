use openbell_book::{BookError, Order};
use openbell_protocol::itch::{Body, Message, Price, Side, Symbol};
use openbell_replay::{Market, Place, Refusal, Refused, Tally, Trade};

const APPLE: u16 = 1;
const MICRO: u16 = 2;

fn at(locate: u16, time: u64, body: Body) -> Message {
    Message {
        locate,
        tracking: 0,
        timestamp: time,
        body,
    }
}

fn add(locate: u16, order: u64, side: Side, shares: u32, price: u32) -> Message {
    at(
        locate,
        0,
        Body::AddOrder {
            order,
            side,
            shares,
            symbol: Symbol(*b"IGNORED "),
            price: Price(price),
            firm: None,
        },
    )
}

fn execute(locate: u16, order: u64, shares: u32) -> Message {
    at(
        locate,
        0,
        Body::OrderExecuted {
            order,
            shares,
            match_number: 1,
            price: None,
            printable: true,
        },
    )
}

fn cancel(locate: u16, order: u64, shares: u32) -> Message {
    at(locate, 0, Body::OrderCancelled { order, shares })
}

fn delete(locate: u16, order: u64) -> Message {
    at(locate, 0, Body::OrderDeleted { order })
}

fn replace(locate: u16, old: u64, new: u64, shares: u32, price: u32) -> Message {
    at(
        locate,
        0,
        Body::OrderReplaced {
            old,
            new,
            shares,
            price: Price(price),
        },
    )
}

fn market(messages: &[Message]) -> Market {
    let mut market = Market::default();
    for message in messages {
        market.apply(message);
    }
    market
}

fn waiting(market: &Market) -> Vec<(u16, u64, Side, u32, u32)> {
    market
        .orders()
        .map(|(locate, order)| (locate, order.id, order.side, order.price.0, order.shares))
        .collect()
}

#[test]
fn every_kind_of_book_message_changes_the_book() {
    let market = market(&[
        add(APPLE, 1, Side::Buy, 100, 500),
        add(APPLE, 2, Side::Buy, 100, 500),
        add(APPLE, 3, Side::Sell, 100, 600),
        add(APPLE, 4, Side::Sell, 100, 600),
        execute(APPLE, 1, 10),
        cancel(APPLE, 2, 20),
        delete(APPLE, 3),
        replace(APPLE, 4, 5, 70, 610),
    ]);
    assert_eq!(
        waiting(&market),
        [
            (APPLE, 1, Side::Buy, 500, 90),
            (APPLE, 2, Side::Buy, 500, 80),
            (APPLE, 5, Side::Sell, 610, 70),
        ]
    );
    assert_eq!(market.stats().changes, 8);
    assert!(market.stats().refused.is_empty());
}

#[test]
fn other_messages_leave_the_books_alone() {
    let mut market = market(&[add(APPLE, 1, Side::Buy, 100, 500)]);
    let before = market.fingerprint();
    let symbol = Symbol(*b"AAPL    ");
    for body in [
        Body::HiddenTrade {
            shares: 100,
            symbol,
            price: Price(500),
            match_number: 77,
        },
        Body::SystemEvent { code: b'Q' },
        Body::TradingAction {
            symbol,
            state: b'H',
        },
        Body::Other { kind: b'I' },
    ] {
        market.apply(&at(APPLE, 0, body));
    }
    assert_eq!(market.fingerprint(), before);
    assert_eq!(market.stats().changes, 1);
    assert_eq!(market.stats().executions, 0);
    assert!(market.stats().refused.is_empty());
}

#[test]
fn symbols_come_from_the_stock_directory() {
    let directory = Body::StockDirectory {
        symbol: Symbol(*b"AAPL    "),
        round_lot: 100,
    };
    let market = market(&[at(APPLE, 0, directory), add(MICRO, 1, Side::Buy, 1, 1)]);
    assert_eq!(market.symbol(APPLE), Some(Symbol(*b"AAPL    ")));
    assert_eq!(market.symbol(MICRO), None);
    assert_eq!(market.symbol(3), None);
}

#[test]
fn interleaved_stocks_do_not_affect_each_other() {
    let market = market(&[
        add(MICRO, 10, Side::Sell, 5, 300),
        add(APPLE, 11, Side::Buy, 6, 500),
        add(MICRO, 12, Side::Sell, 7, 300),
        add(APPLE, 13, Side::Buy, 8, 500),
        execute(MICRO, 10, 5),
        execute(APPLE, 11, 1),
    ]);
    assert_eq!(
        waiting(&market),
        [
            (APPLE, 11, Side::Buy, 500, 5),
            (APPLE, 13, Side::Buy, 500, 8),
            (MICRO, 12, Side::Sell, 300, 7),
        ]
    );
    assert_eq!(market.stats().executions, 2);
    assert_eq!(market.stats().out_of_turn, Tally::default());
    assert_eq!(market.stats().crossed, Tally::default());
}

#[test]
fn the_same_order_number_can_be_used_in_two_stocks() {
    let market = market(&[
        add(APPLE, 7, Side::Buy, 10, 500),
        add(MICRO, 7, Side::Sell, 20, 300),
        cancel(MICRO, 7, 5),
    ]);
    assert_eq!(
        waiting(&market),
        [
            (APPLE, 7, Side::Buy, 500, 10),
            (MICRO, 7, Side::Sell, 300, 15),
        ]
    );
    assert!(market.stats().refused.is_empty());
}

#[test]
fn messages_that_do_not_fit_are_counted_by_kind_and_the_run_goes_on() {
    let market = market(&[
        add(APPLE, 1, Side::Buy, 10, 500),
        at(APPLE, 100, Body::OrderDeleted { order: 9 }),
        at(MICRO, 200, Body::OrderDeleted { order: 1 }),
        execute(APPLE, 1, 11),
        add(APPLE, 1, Side::Buy, 10, 500),
        add(APPLE, 2, Side::Buy, 0, 500),
        add(APPLE, 3, Side::Buy, 10, 500),
    ]);
    let place = |locate, time| Place { locate, time };
    let expected = [
        (
            Refusal::UnknownOrder,
            Refused {
                count: 2,
                first: place(APPLE, 100),
                error: BookError::UnknownOrder(9),
            },
        ),
        (
            Refusal::DuplicateOrder,
            Refused {
                count: 1,
                first: place(APPLE, 0),
                error: BookError::DuplicateOrder(1),
            },
        ),
        (
            Refusal::TooManyShares,
            Refused {
                count: 1,
                first: place(APPLE, 0),
                error: BookError::TooManyShares {
                    order: 1,
                    requested: 11,
                    remaining: 10,
                },
            },
        ),
        (
            Refusal::ZeroShares,
            Refused {
                count: 1,
                first: place(APPLE, 0),
                error: BookError::ZeroShares(2),
            },
        ),
    ];
    assert!(
        market
            .stats()
            .refused
            .iter()
            .map(|(&kind, &refused)| (kind, refused))
            .eq(expected)
    );
    assert_eq!(market.stats().changes, 2);
    assert_eq!(market.stats().executions, 0);
    assert_eq!(
        waiting(&market),
        [
            (APPLE, 1, Side::Buy, 500, 10),
            (APPLE, 3, Side::Buy, 500, 10),
        ]
    );
}

#[test]
fn an_execution_away_from_the_front_of_the_line_is_reported() {
    let market = market(&[
        add(APPLE, 1, Side::Buy, 10, 500),
        add(APPLE, 2, Side::Buy, 10, 500),
        add(APPLE, 3, Side::Buy, 10, 499),
        add(APPLE, 4, Side::Sell, 10, 600),
        add(APPLE, 5, Side::Sell, 10, 601),
        execute(APPLE, 1, 1),
        execute(APPLE, 4, 1),
        at(
            APPLE,
            42,
            Body::OrderExecuted {
                order: 2,
                shares: 1,
                match_number: 1,
                price: Some(Price(450)),
                printable: false,
            },
        ),
        execute(APPLE, 3, 1),
        execute(APPLE, 5, 1),
    ]);
    assert_eq!(market.stats().executions, 5);
    assert_eq!(
        market.stats().out_of_turn,
        Tally {
            count: 3,
            first: Some(Place {
                locate: APPLE,
                time: 42
            }),
        }
    );
    assert!(market.stats().refused.is_empty());
}

#[test]
fn an_execution_that_fills_the_first_order_counts_as_first_in_line() {
    let market = market(&[
        add(APPLE, 1, Side::Sell, 10, 600),
        add(APPLE, 2, Side::Sell, 10, 600),
        execute(APPLE, 1, 10),
        execute(APPLE, 2, 10),
    ]);
    assert_eq!(market.stats().executions, 2);
    assert_eq!(market.stats().out_of_turn.count, 0);
}

#[test]
fn a_better_price_than_shown_explains_a_trade_out_of_turn() {
    let better = |order, price| {
        let market = market(&[
            add(APPLE, 1, Side::Buy, 10, 500),
            add(APPLE, 2, Side::Buy, 10, 500),
            add(APPLE, 3, Side::Buy, 10, 499),
            add(APPLE, 4, Side::Sell, 10, 600),
            add(APPLE, 5, Side::Sell, 10, 600),
            add(APPLE, 6, Side::Sell, 10, 601),
            printed(APPLE, order, 1, price, true),
        ]);
        let stats = market.stats();
        (stats.better_than_shown, stats.out_of_turn.count)
    };
    assert_eq!(better(1, 501), (0, 0));
    assert_eq!(better(2, 501), (1, 0));
    assert_eq!(better(2, 500), (0, 1));
    assert_eq!(better(2, 499), (0, 1));
    assert_eq!(better(3, 501), (0, 1));
    assert_eq!(better(4, 599), (0, 0));
    assert_eq!(better(5, 599), (1, 0));
    assert_eq!(better(5, 600), (0, 1));
    assert_eq!(better(5, 601), (0, 1));
    assert_eq!(better(6, 599), (0, 1));
}

#[test]
fn regression_an_early_order_announced_late_is_still_first_in_line() {
    let market = market(&[
        add(APPLE, 20, Side::Buy, 10, 500),
        add(APPLE, 10, Side::Buy, 10, 500),
        execute(APPLE, 10, 10),
        execute(APPLE, 20, 10),
    ]);
    assert_eq!(market.stats().executions, 2);
    assert_eq!(market.stats().out_of_turn.count, 0);
}

#[test]
fn locked_and_crossed_books_are_kept_apart_while_trading_is_stopped() {
    let state = |locate, state| {
        let symbol = Symbol(*b"IGNORED ");
        at(locate, 0, Body::TradingAction { symbol, state })
    };
    let market = market(&[
        state(APPLE, b'H'),
        add(APPLE, 1, Side::Buy, 10, 500),
        add(APPLE, 2, Side::Sell, 10, 500),
        state(APPLE, b'P'),
        add(APPLE, 3, Side::Sell, 10, 499),
        state(APPLE, b'Q'),
        cancel(APPLE, 3, 1),
        add(MICRO, 4, Side::Buy, 10, 500),
        add(MICRO, 5, Side::Sell, 10, 500),
        state(APPLE, b'T'),
        cancel(APPLE, 3, 1),
    ]);
    let stats = market.stats();
    assert_eq!(stats.while_stopped, 3);
    assert_eq!((stats.locked.count, stats.crossed.count), (1, 1));
}

#[test]
fn locked_and_crossed_books_are_counted_on_every_change() {
    let market = market(&[
        add(APPLE, 1, Side::Buy, 10, 500),
        add(APPLE, 2, Side::Sell, 10, 501),
        at(
            APPLE,
            10,
            Body::AddOrder {
                order: 3,
                side: Side::Sell,
                shares: 10,
                symbol: Symbol(*b"AAPL    "),
                price: Price(500),
                firm: None,
            },
        ),
        cancel(APPLE, 3, 1),
        at(
            APPLE,
            20,
            Body::OrderReplaced {
                old: 1,
                new: 4,
                shares: 10,
                price: Price(502),
            },
        ),
        add(MICRO, 5, Side::Sell, 10, 100),
        cancel(APPLE, 4, 1),
        delete(APPLE, 4),
    ]);
    let first = |time| {
        Some(Place {
            locate: APPLE,
            time,
        })
    };
    assert_eq!(
        market.stats().locked,
        Tally {
            count: 2,
            first: first(10)
        }
    );
    assert_eq!(
        market.stats().crossed,
        Tally {
            count: 2,
            first: first(20)
        }
    );
}

fn sequence() -> Vec<Message> {
    vec![
        add(MICRO, 30, Side::Sell, 300, 2_000_200),
        add(APPLE, 10, Side::Buy, 100, 1_999_900),
        add(APPLE, 11, Side::Buy, 200, 1_999_900),
        add(APPLE, 12, Side::Sell, 400, 2_000_300),
    ]
}

#[test]
fn the_fingerprint_of_a_known_sequence_never_changes() {
    assert_eq!(market(&[]).fingerprint(), 0xcbf2_9ce4_8422_2325);
    assert_eq!(market(&sequence()).fingerprint(), 0x55d2_bba8_c4f4_c531);
}

#[test]
fn the_same_input_gives_the_same_fingerprint() {
    assert_eq!(
        market(&sequence()).fingerprint(),
        market(&sequence()).fingerprint()
    );
}

#[test]
fn only_the_waiting_orders_decide_the_fingerprint() {
    let mut messages = sequence();
    messages.extend([
        add(3, 99, Side::Buy, 1, 1),
        delete(3, 99),
        delete(4, 98),
        add(APPLE, 13, Side::Buy, 5, 1_999_800),
        delete(APPLE, 13),
    ]);
    assert_eq!(
        market(&messages).fingerprint(),
        market(&sequence()).fingerprint()
    );
}

#[test]
fn any_difference_in_the_books_changes_the_fingerprint() {
    let original = market(&sequence()).fingerprint();
    let changed = |index: usize, message: Message| {
        let mut messages = sequence();
        messages[index] = message;
        market(&messages).fingerprint()
    };
    let others = [
        changed(1, add(APPLE, 10, Side::Buy, 101, 1_999_900)),
        changed(1, add(APPLE, 14, Side::Buy, 100, 1_999_900)),
        changed(1, add(APPLE, 10, Side::Buy, 100, 1_999_800)),
        changed(3, add(APPLE, 12, Side::Buy, 400, 2_000_300)),
        changed(0, add(3, 30, Side::Sell, 300, 2_000_200)),
    ];
    for other in others {
        assert_ne!(other, original);
    }
}

#[test]
fn the_order_in_which_orders_are_announced_does_not_change_the_fingerprint() {
    let mut swapped = sequence();
    swapped.swap(1, 2);
    assert_eq!(
        market(&swapped).fingerprint(),
        market(&sequence()).fingerprint()
    );
}

#[test]
fn orders_are_listed_by_stock_then_bids_then_asks() {
    assert_eq!(
        market(&sequence()).orders().next(),
        Some((
            APPLE,
            Order {
                id: 10,
                side: Side::Buy,
                price: Price(1_999_900),
                shares: 100
            }
        ))
    );
    assert_eq!(
        waiting(&market(&sequence())).last(),
        Some(&(MICRO, 30, Side::Sell, 2_000_200, 300))
    );
}

#[test]
fn stocks_are_listed_by_number_across_the_whole_range_however_they_arrive() {
    let market = market(&[
        add(u16::MAX, 1, Side::Buy, 10, 500),
        at(
            900,
            0,
            Body::StockDirectory {
                symbol: Symbol(*b"MIDDLE  "),
                round_lot: 100,
            },
        ),
        add(900, 2, Side::Sell, 20, 600),
        add(0, 3, Side::Buy, 30, 700),
    ]);

    assert_eq!(
        waiting(&market),
        vec![
            (0, 3, Side::Buy, 700, 30),
            (900, 2, Side::Sell, 600, 20),
            (u16::MAX, 1, Side::Buy, 500, 10),
        ]
    );
    assert_eq!(market.symbol(900), Some(Symbol(*b"MIDDLE  ")));
    assert_eq!(market.symbol(0), None);
    assert_eq!(market.symbol(901), None);
}

fn printed(locate: u16, order: u64, shares: u32, price: u32, printable: bool) -> Message {
    at(
        locate,
        0,
        Body::OrderExecuted {
            order,
            shares,
            match_number: 1,
            price: Some(Price(price)),
            printable,
        },
    )
}

fn trade(price: u32, shares: u32, taker: Option<Side>) -> Option<Trade> {
    Some(Trade {
        price: Price(price),
        shares,
        taker,
    })
}

#[test]
fn an_execution_is_a_trade_taken_by_the_opposite_side() {
    let mut market = market(&[
        add(APPLE, 1, Side::Buy, 100, 500),
        add(APPLE, 2, Side::Sell, 100, 600),
    ]);

    assert_eq!(
        market.apply(&execute(APPLE, 1, 100)),
        trade(500, 100, Some(Side::Sell))
    );
    assert_eq!(
        market.apply(&execute(APPLE, 2, 40)),
        trade(600, 40, Some(Side::Buy))
    );
    assert_eq!(
        market.apply(&printed(APPLE, 2, 10, 590, true)),
        trade(590, 10, Some(Side::Buy))
    );
}

#[test]
fn a_non_printable_execution_changes_the_book_but_is_not_a_trade() {
    let mut market = market(&[add(APPLE, 1, Side::Buy, 100, 500)]);

    assert_eq!(market.apply(&printed(APPLE, 1, 30, 500, false)), None);
    assert_eq!(waiting(&market), vec![(APPLE, 1, Side::Buy, 500, 70)]);
}

#[test]
fn a_hidden_trade_has_no_known_taker_and_leaves_the_book_alone() {
    let mut market = market(&[add(APPLE, 1, Side::Buy, 100, 500)]);
    let before = market.fingerprint();

    let hidden = at(
        APPLE,
        0,
        Body::HiddenTrade {
            shares: 25,
            symbol: Symbol(*b"AAPL    "),
            price: Price(505),
            match_number: 1,
        },
    );
    assert_eq!(market.apply(&hidden), trade(505, 25, None));
    assert_eq!(market.fingerprint(), before);
}

#[test]
fn a_refused_execution_is_not_a_trade() {
    let mut market = market(&[add(APPLE, 1, Side::Buy, 100, 500)]);

    assert_eq!(market.apply(&execute(APPLE, 1, 101)), None);
    assert_eq!(market.apply(&execute(APPLE, 9, 1)), None);
    assert_eq!(market.apply(&execute(MICRO, 9, 1)), None);
    assert_eq!(market.stats().refused[&Refusal::UnknownOrder].count, 2);
}
