#![no_main]

use libfuzzer_sys::fuzz_target;
use openbell_protocol::itch::{Body, EncodeError, Message, ParseError, Side, message_len, parse};

fuzz_target!(|input: &[u8]| {
    match parse(input) {
        Ok(message) => {
            check_message(input, &message);
            check_encoding(&message);
        }
        Err(error) => check_error(input, error),
    }
});

fn check_encoding(message: &Message) {
    let mut encoded = Vec::new();
    match message.encode(&mut encoded) {
        Ok(()) => assert_eq!(parse(&encoded), Ok(*message)),
        Err(error) => {
            assert_eq!(error, EncodeError::NotPublished);
            assert!(matches!(
                message.body,
                Body::HiddenTrade { .. } | Body::Other { .. }
            ));
        }
    }
}

fn check_message(input: &[u8], message: &Message) {
    let kind = input[0];
    assert_eq!(message_len(kind), Some(input.len()));
    field(input, 1, &message.locate.to_be_bytes());
    field(input, 3, &message.tracking.to_be_bytes());
    assert!(message.timestamp < 1 << 48);
    field(input, 5, &message.timestamp.to_be_bytes()[2..]);

    match message.body {
        Body::SystemEvent { code } => {
            assert_eq!(kind, b'S');
            field(input, 11, &[code]);
        }
        Body::StockDirectory { symbol, round_lot } => {
            assert_eq!(kind, b'R');
            field(input, 11, &symbol.0);
            field(input, 21, &round_lot.to_be_bytes());
        }
        Body::TradingAction { symbol, state } => {
            assert_eq!(kind, b'H');
            field(input, 11, &symbol.0);
            field(input, 19, &[state]);
        }
        Body::AddOrder {
            order,
            side,
            shares,
            symbol,
            price,
            firm,
        } => {
            assert_eq!(kind, if firm.is_some() { b'F' } else { b'A' });
            field(input, 11, &order.to_be_bytes());
            let side = match side {
                Side::Buy => b'B',
                Side::Sell => b'S',
            };
            field(input, 19, &[side]);
            field(input, 20, &shares.to_be_bytes());
            field(input, 24, &symbol.0);
            field(input, 32, &price.0.to_be_bytes());
            if let Some(firm) = firm {
                field(input, 36, &firm);
            }
        }
        Body::OrderExecuted {
            order,
            shares,
            match_number,
            price,
            printable,
        } => {
            assert_eq!(kind, if price.is_some() { b'C' } else { b'E' });
            field(input, 11, &order.to_be_bytes());
            field(input, 19, &shares.to_be_bytes());
            field(input, 23, &match_number.to_be_bytes());
            match price {
                Some(price) => {
                    field(input, 31, if printable { b"Y" } else { b"N" });
                    field(input, 32, &price.0.to_be_bytes());
                }
                None => assert!(printable),
            }
        }
        Body::OrderCancelled { order, shares } => {
            assert_eq!(kind, b'X');
            field(input, 11, &order.to_be_bytes());
            field(input, 19, &shares.to_be_bytes());
        }
        Body::OrderDeleted { order } => {
            assert_eq!(kind, b'D');
            field(input, 11, &order.to_be_bytes());
        }
        Body::OrderReplaced {
            old,
            new,
            shares,
            price,
        } => {
            assert_eq!(kind, b'U');
            field(input, 11, &old.to_be_bytes());
            field(input, 19, &new.to_be_bytes());
            field(input, 27, &shares.to_be_bytes());
            field(input, 31, &price.0.to_be_bytes());
        }
        Body::HiddenTrade {
            shares,
            symbol,
            price,
            match_number,
        } => {
            assert_eq!(kind, b'P');
            field(input, 20, &shares.to_be_bytes());
            field(input, 24, &symbol.0);
            field(input, 32, &price.0.to_be_bytes());
            field(input, 36, &match_number.to_be_bytes());
        }
        Body::Other { kind: other } => {
            assert_eq!(kind, other);
            assert!(!b"SRHAFECXDUP".contains(&kind));
        }
    }
}

fn field(input: &[u8], at: usize, expected: &[u8]) {
    assert_eq!(&input[at..at + expected.len()], expected, "offset {at}");
}

fn check_error(input: &[u8], error: ParseError) {
    match error {
        ParseError::Empty => assert!(input.is_empty()),
        ParseError::UnknownType(kind) => {
            assert_eq!(input.first(), Some(&kind));
            assert_eq!(message_len(kind), None);
        }
        ParseError::WrongLength {
            kind,
            expected,
            actual,
        } => {
            assert_eq!(input.first(), Some(&kind));
            assert_eq!(message_len(kind), Some(expected));
            assert_eq!(actual, input.len());
            assert_ne!(actual, expected);
        }
        ParseError::InvalidField { kind, field, value } => {
            assert_eq!(input.first(), Some(&kind));
            assert_eq!(message_len(kind), Some(input.len()));
            let (at, allowed): (usize, &[u8]) = match (kind, field) {
                (b'A' | b'F', "side") => (19, b"BS"),
                (b'C', "printable") => (31, b"YN"),
                _ => panic!("message type {kind} has no checked field called {field}"),
            };
            assert_eq!(input[at], value);
            assert!(!allowed.contains(&value));
        }
    }
}
