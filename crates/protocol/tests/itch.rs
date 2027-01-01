use openbell_protocol::itch::{
    Body, EncodeError, Message, ParseError, Price, Side, Symbol, message_len, parse,
};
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

fn message(body: Body) -> Message {
    Message {
        locate: 7,
        tracking: 9,
        timestamp: TIME,
        body,
    }
}

#[track_caller]
fn check_encoding(body: Body, bytes: &[u8]) {
    let mut out = Vec::new();
    message(body).encode(&mut out).unwrap();
    assert_eq!(out, bytes);
    check(bytes, body);
}

#[test]
fn published_messages_are_encoded_at_the_spec_offsets() {
    check_encoding(Body::SystemEvent { code: b'Q' }, &msg(b'S', &[b"Q"]));
    check_encoding(
        Body::StockDirectory {
            symbol: AAPL,
            round_lot: 0x0102_0304,
        },
        &msg(
            b'R',
            &[
                &AAPL.0,
                b" ",
                b" ",
                &[1, 2, 3, 4],
                b"N",
                b"C",
                b"Z ",
                b"P",
                b"N",
                b"N",
                b" ",
                b"N",
                &[0; 4],
                b"N",
            ],
        ),
    );
    check_encoding(
        Body::TradingAction {
            symbol: AAPL,
            state: b'H',
        },
        &msg(b'H', &[&AAPL.0, b"H", b" ", b"    "]),
    );
    for (kind, side, firm) in [(b'A', Side::Buy, None), (b'F', Side::Sell, Some(*b"ABCD"))] {
        let code = if side == Side::Buy { b'B' } else { b'S' };
        check_encoding(
            Body::AddOrder {
                order: 42,
                side,
                shares: 300,
                symbol: AAPL,
                price: Price(2_000_200),
                firm,
            },
            &add_order(kind, code, firm.as_ref().map_or(&[][..], |f| &f[..])),
        );
    }
    let common = [
        &42u64.to_be_bytes()[..],
        &100u32.to_be_bytes(),
        &77u64.to_be_bytes(),
    ]
    .concat();
    let executed = |price, printable| Body::OrderExecuted {
        order: 42,
        shares: 100,
        match_number: 77,
        price,
        printable,
    };
    check_encoding(executed(None, true), &msg(b'E', &[&common]));
    for (flag, printable) in [(b"Y", true), (b"N", false)] {
        check_encoding(
            executed(Some(Price(5_000)), printable),
            &msg(b'C', &[&common, flag, &5_000u32.to_be_bytes()]),
        );
    }
    let old = 42u64.to_be_bytes();
    check_encoding(
        Body::OrderCancelled {
            order: 42,
            shares: 50,
        },
        &msg(b'X', &[&old, &50u32.to_be_bytes()]),
    );
    check_encoding(Body::OrderDeleted { order: 42 }, &msg(b'D', &[&old]));
    check_encoding(
        Body::OrderReplaced {
            old: 42,
            new: 43,
            shares: 200,
            price: Price(10_000),
        },
        &msg(
            b'U',
            &[
                &old,
                &43u64.to_be_bytes(),
                &200u32.to_be_bytes(),
                &10_000u32.to_be_bytes(),
            ],
        ),
    );
}

#[test]
fn what_cannot_be_encoded() {
    let unprintable = Body::OrderExecuted {
        order: 1,
        shares: 1,
        match_number: 1,
        price: None,
        printable: false,
    };
    let hidden = Body::HiddenTrade {
        shares: 1,
        symbol: AAPL,
        price: Price(1),
        match_number: 1,
    };
    let late = Message {
        timestamp: 1 << 48,
        ..message(Body::SystemEvent { code: b'O' })
    };
    for (message, error) in [
        (message(unprintable), EncodeError::UnprintableWithoutPrice),
        (message(hidden), EncodeError::NotPublished),
        (
            message(Body::Other { kind: b'Y' }),
            EncodeError::NotPublished,
        ),
        (late, EncodeError::TimestampTooLarge),
    ] {
        let mut out = vec![9];
        assert_eq!(message.encode(&mut out), Err(error));
        assert_eq!(out, [9]);
    }

    let latest = Message {
        timestamp: (1 << 48) - 1,
        ..late
    };
    let mut out = Vec::new();
    latest.encode(&mut out).unwrap();
    assert_eq!(parse(&out), Ok(latest));
}

#[test]
fn encode_errors_say_what_is_wrong() {
    for (error, text) in [
        (
            EncodeError::NotPublished,
            "this message is read but never published",
        ),
        (
            EncodeError::TimestampTooLarge,
            "timestamp does not fit in 6 bytes",
        ),
        (
            EncodeError::UnprintableWithoutPrice,
            "an unprintable execution needs a price",
        ),
    ] {
        assert_eq!(error.to_string(), text);
    }
}

fn published_body() -> impl Strategy<Value = Body> {
    let values = any::<(u64, u64, u32, u32, [u8; 8], [u8; 4], u8, bool, bool)>();
    (0..8, values).prop_map(
        |(kind, (order, other, shares, price, symbol, firm, code, flag, second))| {
            let (symbol, price) = (Symbol(symbol), Price(price));
            match kind {
                0 => Body::SystemEvent { code },
                1 => Body::StockDirectory {
                    symbol,
                    round_lot: shares,
                },
                2 => Body::TradingAction {
                    symbol,
                    state: code,
                },
                3 => Body::AddOrder {
                    order,
                    side: if flag { Side::Buy } else { Side::Sell },
                    shares,
                    symbol,
                    price,
                    firm: second.then_some(firm),
                },
                4 => Body::OrderExecuted {
                    order,
                    shares,
                    match_number: other,
                    price: flag.then_some(price),
                    printable: second || !flag,
                },
                5 => Body::OrderCancelled { order, shares },
                6 => Body::OrderDeleted { order },
                _ => Body::OrderReplaced {
                    old: order,
                    new: other,
                    shares,
                    price,
                },
            }
        },
    )
}

proptest! {
    #[test]
    fn encoded_messages_decode_to_themselves(
        locate in any::<u16>(),
        tracking in any::<u16>(),
        timestamp in 0..1u64 << 48,
        body in published_body(),
    ) {
        let message = Message { locate, tracking, timestamp, body };
        let mut out = Vec::new();
        message.encode(&mut out).unwrap();
        prop_assert_eq!(parse(&out), Ok(message));
    }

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
