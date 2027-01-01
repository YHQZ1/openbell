use openbell_protocol::itch::{Body, Message, ParseError, Price, Side, Symbol, message_len, parse};
use proptest::prelude::*;

const TIME: u64 = 0x0102_0304_0506;
const AAPL: Symbol = Symbol(*b"AAPL    ");

fn msg(kind: u8, fields: &[&[u8]]) -> Vec<u8> {
    let mut m = vec![kind, 0, 7, 0, 9, 1, 2, 3, 4, 5, 6];
    m.extend(fields.concat());
    m
}

#[track_caller]
fn check(bytes: &[u8], body: Body) {
    let want = Message {
        locate: 7,
        tracking: 9,
        timestamp: TIME,
        body,
    };
    assert_eq!(parse(bytes), Ok(want));
}

fn add_order(kind: u8, side: u8, extra: &[u8]) -> Vec<u8> {
    let (order, shares, price) = (42u64, 300u32, 2_000_200u32);
    msg(
        kind,
        &[
            &order.to_be_bytes(),
            &[side],
            &shares.to_be_bytes(),
            &AAPL.0,
            &price.to_be_bytes(),
            extra,
        ],
    )
}

#[test]
fn reference_data() {
    check(&msg(b'S', &[b"Q"]), Body::SystemEvent { code: b'Q' });
    check(
        &msg(
            b'R',
            &[
                &AAPL.0,
                b"QN",
                &100u32.to_be_bytes(),
                b"NCZ PNN1N",
                &[0; 4],
                b"N",
            ],
        ),
        Body::StockDirectory {
            symbol: AAPL,
            round_lot: 100,
        },
    );
    check(
        &msg(b'H', &[&AAPL.0, b"T", b" ", b"    "]),
        Body::TradingAction {
            symbol: AAPL,
            state: b'T',
        },
    );
}

#[test]
fn add_orders() {
    let want = |side, firm| Body::AddOrder {
        order: 42,
        side,
        shares: 300,
        symbol: AAPL,
        price: Price(2_000_200),
        firm,
    };
    check(&add_order(b'A', b'B', b""), want(Side::Buy, None));
    check(&add_order(b'A', b'S', b""), want(Side::Sell, None));
    check(
        &add_order(b'F', b'S', b"ABCD"),
        want(Side::Sell, Some(*b"ABCD")),
    );
}

#[test]
fn executions() {
    let common = [
        &42u64.to_be_bytes()[..],
        &100u32.to_be_bytes(),
        &77u64.to_be_bytes(),
    ]
    .concat();
    let want = |price, printable| Body::OrderExecuted {
        order: 42,
        shares: 100,
        match_number: 77,
        price,
        printable,
    };
    check(&msg(b'E', &[&common]), want(None, true));
    for (flag, printable) in [(b"Y", true), (b"N", false)] {
        check(
            &msg(b'C', &[&common, flag, &5_000u32.to_be_bytes()]),
            want(Some(Price(5_000)), printable),
        );
    }
}

#[test]
fn cancel_delete_replace() {
    let old = 42u64.to_be_bytes();
    check(
        &msg(b'X', &[&old, &50u32.to_be_bytes()]),
        Body::OrderCancelled {
            order: 42,
            shares: 50,
        },
    );
    check(&msg(b'D', &[&old]), Body::OrderDeleted { order: 42 });
    check(
        &msg(
            b'U',
            &[
                &old,
                &43u64.to_be_bytes(),
                &200u32.to_be_bytes(),
                &10_000u32.to_be_bytes(),
            ],
        ),
        Body::OrderReplaced {
            old: 42,
            new: 43,
            shares: 200,
            price: Price(10_000),
        },
    );
}

#[test]
fn hidden_trade() {
    check(
        &add_order(b'P', b'B', &77u64.to_be_bytes()),
        Body::HiddenTrade {
            shares: 300,
            symbol: AAPL,
            price: Price(2_000_200),
            match_number: 77,
        },
    );
}

#[test]
fn bad_input_is_an_error() {
    assert_eq!(parse(b""), Err(ParseError::Empty));
    assert_eq!(parse(b"z"), Err(ParseError::UnknownType(b'z')));
    assert_eq!(
        parse(b"D123"),
        Err(ParseError::WrongLength {
            kind: b'D',
            expected: 19,
            actual: 4
        })
    );
    assert_eq!(
        parse(&add_order(b'A', b'?', b"")),
        Err(ParseError::InvalidField {
            kind: b'A',
            field: "side",
            value: b'?'
        })
    );
    let mut execution = vec![0; 36];
    execution[0] = b'C';
    execution[31] = b'?';
    assert_eq!(
        parse(&execution),
        Err(ParseError::InvalidField {
            kind: b'C',
            field: "printable",
            value: b'?'
        })
    );
}

#[test]
fn display() {
    assert_eq!(Price(2_000_200).to_string(), "200.0200");
    assert_eq!(Price(5).to_string(), "0.0005");
    assert_eq!(AAPL.to_string(), "AAPL");
}

proptest! {
    #[test]
    fn random_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        let _ = parse(&bytes);
    }

    #[test]
    fn right_length_never_panics(kind in any::<u8>(), mut bytes in prop::collection::vec(any::<u8>(), 50)) {
        if let Some(len) = message_len(kind) {
            bytes.truncate(len);
            bytes[0] = kind;
            match parse(&bytes) {
                Ok(_) | Err(ParseError::InvalidField { .. }) => {}
                Err(e) => prop_assert!(false, "{e}"),
            }
        }
    }
}
