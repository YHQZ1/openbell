use openbell_protocol::itch::{Body, Price, Side};
use openbell_protocol::ouch::{
    CancelReason, Liquidity, OrderDetails, OrderState, Outbound, RejectReason, TimeInForce,
};
use openbell_protocol::soup::RejectCode;

use crate::common::{
    Client, FEED, Home, USERS, assert_nothing_made_or_lost, assert_same_books, cancel,
    client_order_id, enter, login, rebuild, replace, symbol,
};

const DAY: TimeInForce = TimeInForce::Day;
const IOC: TimeInForce = TimeInForce::Ioc;
const AT_200_02: u64 = 2_000_200;
const AT_200_05: u64 = 2_000_500;
const AT_201: u64 = 2_010_000;

fn accepted(
    timestamp: u64,
    user_ref: u32,
    side: Side,
    quantity: u32,
    price: u64,
    order_number: u64,
) -> Outbound {
    Outbound::Accepted {
        timestamp,
        order: OrderDetails {
            user_ref,
            side,
            quantity,
            symbol: symbol("AAPL"),
            price,
            time_in_force: DAY,
            order_number,
            state: OrderState::Live,
            cl_ord_id: client_order_id(user_ref),
        },
    }
}

fn time_of(reply: &Outbound) -> u64 {
    match *reply {
        Outbound::SystemEvent { timestamp, .. }
        | Outbound::Accepted { timestamp, .. }
        | Outbound::Replaced { timestamp, .. }
        | Outbound::Canceled { timestamp, .. }
        | Outbound::AiqCanceled { timestamp, .. }
        | Outbound::Executed { timestamp, .. }
        | Outbound::Rejected { timestamp, .. } => timestamp,
    }
}

#[test]
fn two_clients_trade_and_both_hear_of_it_and_so_does_the_feed() {
    let home = Home::new();
    let exchange = home.start();
    let asha = Client::join(exchange.orders, USERS[0], 1);
    let ben = Client::join(exchange.orders, USERS[1], 1);
    let feed = Client::join(exchange.feed, FEED, 1);

    let start = feed.feed(3);
    assert!(
        matches!(start[0].body, Body::StockDirectory { symbol: name, .. } if name == symbol("AAPL"))
    );
    assert!(
        matches!(start[1].body, Body::StockDirectory { symbol: name, .. } if name == symbol("MSFT"))
    );
    assert_eq!(start[2].body, Body::SystemEvent { code: b'Q' });

    ben.send(&enter(1, Side::Sell, 50, "AAPL", AT_200_02, DAY));
    let resting = ben.replies(1).remove(0);
    let sold_at = time_of(&resting);
    assert_eq!(resting, accepted(sold_at, 1, Side::Sell, 50, AT_200_02, 1));

    asha.send(&enter(1, Side::Buy, 30, "AAPL", AT_200_05, DAY));
    let replies = asha.replies(2);
    let bought_at = time_of(&replies[0]);
    assert_eq!(
        replies,
        [
            accepted(bought_at, 1, Side::Buy, 30, AT_200_05, 2),
            Outbound::Executed {
                timestamp: bought_at,
                user_ref: 1,
                quantity: 30,
                price: AT_200_02,
                liquidity: Liquidity::Removed,
                match_number: 1,
            },
        ]
    );
    assert_eq!(
        ben.replies(1),
        [Outbound::Executed {
            timestamp: bought_at,
            user_ref: 1,
            quantity: 30,
            price: AT_200_02,
            liquidity: Liquidity::Added,
            match_number: 1,
        }]
    );
    assert!(sold_at <= bought_at);

    let traded = feed.feed(2);
    assert_eq!(traded[0].timestamp, sold_at);
    assert_eq!(
        traded[0].body,
        Body::AddOrder {
            order: 1,
            side: Side::Sell,
            shares: 50,
            symbol: symbol("AAPL"),
            price: Price(2_000_200),
            firm: None,
        }
    );
    assert_eq!(traded[1].timestamp, bought_at);
    assert_eq!(
        traded[1].body,
        Body::OrderExecuted {
            order: 1,
            shares: 30,
            match_number: 1,
            price: None,
            printable: true,
        }
    );
}

#[test]
fn every_kind_of_reply_reaches_the_right_client() {
    let home = Home::new();
    let mut exchange = home.start();
    let asha = Client::join(exchange.orders, USERS[0], 1);
    let feed = Client::join(exchange.feed, FEED, 1);

    asha.send(&enter(1, Side::Buy, 100, "AAPL", AT_200_02, DAY));
    asha.replies(1);
    asha.send(&replace(1, 2, 80, AT_200_05));
    let reply = asha.replies(1).remove(0);
    let timestamp = time_of(&reply);
    assert_eq!(
        reply,
        Outbound::Replaced {
            timestamp,
            orig_user_ref: 1,
            order: OrderDetails {
                user_ref: 2,
                side: Side::Buy,
                quantity: 80,
                symbol: symbol("AAPL"),
                price: AT_200_05,
                time_in_force: DAY,
                order_number: 2,
                state: OrderState::Live,
                cl_ord_id: client_order_id(2),
            },
        }
    );

    asha.send(&cancel(2, 50));
    assert!(matches!(
        asha.replies(1)[0],
        Outbound::Canceled {
            user_ref: 2,
            quantity: 30,
            reason: CancelReason::UserRequested,
            ..
        }
    ));

    asha.send(&enter(3, Side::Sell, 10, "AAPL", AT_200_02, DAY));
    let replies = asha.replies(2);
    assert!(matches!(
        replies[1],
        Outbound::AiqCanceled {
            user_ref: 2,
            decremented: 50,
            prevented: 10,
            price: AT_200_05,
            ..
        }
    ));

    asha.send(&enter(4, Side::Buy, 25, "AAPL", AT_201, IOC));
    let replies = asha.replies(3);
    assert!(matches!(replies[0], Outbound::Accepted { .. }));
    assert!(matches!(
        replies[1],
        Outbound::AiqCanceled { user_ref: 3, .. }
    ));
    assert!(matches!(
        replies[2],
        Outbound::Canceled {
            user_ref: 4,
            quantity: 25,
            reason: CancelReason::ImmediateOrCancel,
            ..
        }
    ));

    for (user_ref, order, reason) in [
        (
            5,
            enter(5, Side::Buy, 900_000, "AAPL", AT_201, DAY),
            RejectReason::InsufficientFunds,
        ),
        (
            6,
            enter(6, Side::Sell, 900_000, "AAPL", AT_201, DAY),
            RejectReason::InsufficientFunds,
        ),
        (
            7,
            enter(7, Side::Buy, 10, "NONE", AT_201, DAY),
            RejectReason::InvalidSymbol,
        ),
        (
            8,
            enter(8, Side::Buy, 0, "AAPL", AT_201, DAY),
            RejectReason::InvalidQuantity,
        ),
        (
            9,
            enter(9, Side::Buy, 10, "AAPL", 2_010_001, DAY),
            RejectReason::InvalidPrice,
        ),
    ] {
        asha.send(&order);
        let reply = asha.replies(1).remove(0);
        assert_eq!(
            reply,
            Outbound::Rejected {
                timestamp: time_of(&reply),
                user_ref,
                reason,
                cl_ord_id: client_order_id(user_ref),
            }
        );
    }

    let mut hidden = Vec::new();
    enter(10, Side::Buy, 10, "AAPL", AT_200_02, DAY).encode(&mut hidden);
    hidden[27] = b'N';
    asha.send_bytes(&hidden);
    assert!(matches!(
        asha.replies(1)[0],
        Outbound::Rejected {
            user_ref: 10,
            reason: RejectReason::InvalidDisplay,
            ..
        }
    ));

    asha.send(&enter(11, Side::Buy, 10, "AAPL", AT_200_02, DAY));
    asha.replies(1);
    let mut cancel_with_an_option = Vec::new();
    cancel(11, 0).encode(&mut cancel_with_an_option);
    cancel_with_an_option.truncate(9);
    cancel_with_an_option.extend([0, 3, 2, 1, 0]);
    asha.send_bytes(&cancel_with_an_option);
    asha.send(&enter(11, Side::Buy, 10, "AAPL", AT_200_02, DAY));
    asha.send(&enter(12, Side::Buy, 10, "AAPL", AT_200_02, DAY));
    assert!(
        matches!(&asha.replies(1)[0], Outbound::Accepted { order, .. } if order.user_ref == 12),
        "neither a cancel with options nor a resent order is answered"
    );

    asha.send(&replace(11, 13, 10, 2_000_201));
    assert!(matches!(
        asha.replies(1)[0],
        Outbound::Canceled {
            user_ref: 11,
            reason: CancelReason::UserRequested,
            ..
        }
    ));

    exchange.kill();
    let rebuilt = rebuild(&home.log(), home.day);
    let published: Vec<_> = feed.messages(rebuilt.feed.len());
    assert_eq!(published, rebuilt.feed);
    assert_same_books(&rebuilt.engine, &published);
    assert_nothing_made_or_lost(&rebuilt.engine);
}

#[test]
fn a_replaced_reply_gives_the_shares_still_open() {
    let home = Home::new();
    let exchange = home.start();
    let asha = Client::join(exchange.orders, USERS[0], 1);
    let ben = Client::join(exchange.orders, USERS[1], 1);

    asha.send(&enter(1, Side::Buy, 100, "AAPL", AT_200_02, DAY));
    asha.replies(1);
    ben.send(&enter(1, Side::Sell, 30, "AAPL", AT_200_02, DAY));
    asha.replies(1);
    asha.send(&replace(1, 2, 80, AT_200_02));

    assert!(
        matches!(&asha.replies(1)[0], Outbound::Replaced { order, .. } if order.quantity == 50)
    );
}

#[test]
fn a_client_that_comes_back_gets_exactly_what_it_missed() {
    let home = Home::new();
    let exchange = home.start();
    let asha = Client::join(exchange.orders, USERS[0], 1);
    assert_eq!(asha.sequence, 1);
    let session = asha.session.clone();
    assert_eq!(session, format!("OB{}", home.day).as_bytes());
    for user_ref in 1..=5 {
        asha.send(&enter(user_ref, Side::Buy, 1, "AAPL", AT_200_02, DAY));
    }
    let all = asha.messages(5);

    let back = login(exchange.orders, USERS[0], &session, 3).unwrap();
    assert_eq!(back.sequence, 3);
    assert_eq!(back.messages(3), all[2..]);
    back.hears_nothing_for(std::time::Duration::from_millis(200));

    let latest = Client::join(exchange.orders, USERS[0], 0);
    assert_eq!(latest.sequence, 5);
    assert_eq!(latest.messages(1), all[4..]);

    let ahead = Client::join(exchange.orders, USERS[0], 99);
    assert_eq!(ahead.sequence, 6);
    asha.send(&enter(6, Side::Buy, 1, "AAPL", AT_200_02, DAY));
    let sixth = asha.messages(1);
    assert_eq!(ahead.messages(1), sixth);

    let feed = Client::join(exchange.feed, FEED, 1);
    let published = feed.messages(9);
    let again = Client::join(exchange.feed, FEED, 4);
    assert_eq!(again.sequence, 4);
    assert_eq!(again.messages(6), published[3..]);

    let ben = Client::join(exchange.orders, USERS[1], 0);
    assert_eq!(ben.sequence, 1, "one account never sees another's replies");
    ben.hears_nothing_for(std::time::Duration::from_millis(200));
}

#[test]
fn logins_are_checked_ignoring_case() {
    let home = Home::new();
    let exchange = home.start();
    let orders = exchange.orders;

    assert!(login(orders, ("ASHA", "Fake-ASHA"), b"", 1).is_ok());
    assert!(login(exchange.feed, ("Feed", "FAKE-feed"), b"", 1).is_ok());
    for (username, password) in [
        ("asha", "fake-ben"),
        ("asha", "fake-ash"),
        ("ash", "fake-asha"),
        ("nobody", "fake-asha"),
        FEED,
    ] {
        assert_eq!(
            login(orders, (username, password), b"", 1).unwrap_err(),
            RejectCode::NotAuthorized,
            "{username}"
        );
    }
    assert_eq!(
        login(exchange.feed, USERS[0], b"", 1).unwrap_err(),
        RejectCode::NotAuthorized
    );
    assert_eq!(
        login(orders, USERS[0], b"OB19700101", 1).unwrap_err(),
        RejectCode::SessionNotAvailable
    );
}
