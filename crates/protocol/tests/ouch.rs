use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::ouch::{
    CancelOrder, CancelReason, ClOrdId, DecodeError, Decoded, EnterOrder, EventCode, Inbound,
    Liquidity, OrderDetails, OrderState, Outbound, RejectReason, ReplaceOrder, TimeInForce,
};
use proptest::prelude::*;

const TIME: u64 = 0x0102_0304_0506_0708;
const REF: u32 = 0x1112_1314;
const NEW_REF: u32 = 0x2122_2324;
const QTY: u32 = 0x3132_3334;
const OTHER_QTY: u32 = 0x4142_4344;
const PRICE: u64 = 0x5152_5354_5556_5758;
const NUMBER: u64 = 0x6162_6364_6566_6768;
const AAPL: Symbol = Symbol(*b"AAPL    ");
const ID: ClOrdId = ClOrdId(*b"order-000000-1");

#[track_caller]
fn layout(len: usize, fields: &[(usize, &[u8])]) -> Vec<u8> {
    let mut out = vec![0; len];
    let mut next = 0;
    for &(at, field) in fields {
        assert_eq!(at, next, "a gap or an overlap");
        out[at..at + field.len()].copy_from_slice(field);
        next = at + field.len();
    }
    assert_eq!(next, len);
    out
}

fn enter_bytes() -> Vec<u8> {
    layout(
        47,
        &[
            (0, b"O"),
            (1, &REF.to_be_bytes()),
            (5, b"B"),
            (6, &QTY.to_be_bytes()),
            (10, b"AAPL    "),
            (18, &PRICE.to_be_bytes()),
            (26, b"0"),
            (27, b"Y"),
            (28, b"O"),
            (29, b"N"),
            (30, b"N"),
            (31, b"order-000000-1"),
            (45, &[0, 0]),
        ],
    )
}

fn enter() -> EnterOrder {
    EnterOrder {
        user_ref: REF,
        side: Side::Buy,
        quantity: QTY,
        symbol: AAPL,
        price: PRICE,
        time_in_force: TimeInForce::Day,
        cl_ord_id: ID,
    }
}

fn replace_bytes() -> Vec<u8> {
    layout(
        40,
        &[
            (0, b"U"),
            (1, &REF.to_be_bytes()),
            (5, &NEW_REF.to_be_bytes()),
            (9, &QTY.to_be_bytes()),
            (13, &PRICE.to_be_bytes()),
            (21, b"3"),
            (22, b"Y"),
            (23, b"N"),
            (24, b"order-000000-1"),
            (38, &[0, 0]),
        ],
    )
}

fn replace() -> ReplaceOrder {
    ReplaceOrder {
        orig_user_ref: REF,
        user_ref: NEW_REF,
        quantity: QTY,
        price: PRICE,
        time_in_force: TimeInForce::Ioc,
        cl_ord_id: ID,
    }
}

fn cancel_bytes() -> Vec<u8> {
    layout(
        11,
        &[
            (0, b"X"),
            (1, &REF.to_be_bytes()),
            (5, &QTY.to_be_bytes()),
            (9, &[0, 0]),
        ],
    )
}

const CANCEL: Inbound = Inbound::Cancel(CancelOrder {
    user_ref: REF,
    quantity: QTY,
});

fn with_options(mut msg: Vec<u8>, options: &[u8]) -> Vec<u8> {
    let at = msg.len() - 2;
    msg[at..].copy_from_slice(&u16::try_from(options.len()).unwrap().to_be_bytes());
    msg.extend_from_slice(options);
    msg
}

fn patched(mut msg: Vec<u8>, at: usize, value: u8) -> Vec<u8> {
    msg[at] = value;
    msg
}

fn inbound_bytes(message: Inbound) -> Vec<u8> {
    let mut out = Vec::new();
    message.encode(&mut out);
    out
}

fn outbound_bytes(message: Outbound) -> Vec<u8> {
    let mut out = Vec::new();
    message.encode(&mut out);
    out
}

#[track_caller]
fn check_inbound(bytes: &[u8], message: Inbound) {
    assert_eq!(Inbound::decode(bytes), Ok(Decoded::Supported(message)));
    assert_eq!(inbound_bytes(message), bytes);
}

#[test]
fn inbound_messages_follow_the_layout() {
    check_inbound(&enter_bytes(), Inbound::Enter(enter()));
    check_inbound(
        &patched(patched(enter_bytes(), 5, b'S'), 26, b'3'),
        Inbound::Enter(EnterOrder {
            side: Side::Sell,
            time_in_force: TimeInForce::Ioc,
            ..enter()
        }),
    );
    check_inbound(&replace_bytes(), Inbound::Replace(replace()));
    check_inbound(
        &patched(replace_bytes(), 21, b'0'),
        Inbound::Replace(ReplaceOrder {
            time_in_force: TimeInForce::Day,
            ..replace()
        }),
    );
    check_inbound(&cancel_bytes(), CANCEL);
}

#[test]
fn encoding_appends() {
    let mut out = vec![9];
    CANCEL.encode(&mut out);
    assert_eq!(out[0], 9);
    assert_eq!(out[1..], cancel_bytes());
}

#[test]
fn every_capacity_is_accepted() {
    for capacity in *b"APRO" {
        assert_eq!(
            Inbound::decode(&patched(enter_bytes(), 28, capacity)),
            Ok(Decoded::Supported(Inbound::Enter(enter())))
        );
    }
}

#[test]
fn unsupported_requests_keep_their_numbers() {
    use RejectReason::{InvalidDisplay, InvalidSide, Other};
    let enters: &[(usize, &[u8], RejectReason)] = &[
        (5, b"TE", InvalidSide),
        (26, b"56E", Other),
        (27, b"NA", InvalidDisplay),
        (29, b"Y", Other),
        (30, b"OCHSREA", Other),
    ];
    for &(at, values, reason) in enters {
        for &value in values {
            assert_eq!(
                Inbound::decode(&patched(enter_bytes(), at, value)),
                Ok(Decoded::Unsupported {
                    user_ref: REF,
                    cl_ord_id: ID,
                    reason
                }),
                "offset {at} value {value}"
            );
        }
    }
    let replaces: &[(usize, &[u8], RejectReason)] = &[
        (21, b"56E", Other),
        (22, b"NA", InvalidDisplay),
        (23, b"Y", Other),
    ];
    for &(at, values, reason) in replaces {
        for &value in values {
            assert_eq!(
                Inbound::decode(&patched(replace_bytes(), at, value)),
                Ok(Decoded::Unsupported {
                    user_ref: NEW_REF,
                    cl_ord_id: ID,
                    reason
                }),
                "offset {at} value {value}"
            );
        }
    }
}

#[test]
fn any_option_is_unsupported() {
    let firm = [5, 2, b'A', b'B', b'C', b'D'];
    let two = [2, 28, 1, 2, 12, b'P'];
    for options in [&firm[..], &two, &[1, 200]] {
        for (msg, user_ref) in [(enter_bytes(), REF), (replace_bytes(), NEW_REF)] {
            assert_eq!(
                Inbound::decode(&with_options(msg, options)),
                Ok(Decoded::Unsupported {
                    user_ref,
                    cl_ord_id: ID,
                    reason: RejectReason::Other
                })
            );
        }
        assert_eq!(
            Inbound::decode(&with_options(cancel_bytes(), options)),
            Ok(Decoded::UnsupportedCancel { user_ref: REF })
        );
    }
}

#[test]
fn a_cancel_may_leave_out_the_appendage() {
    assert_eq!(
        Inbound::decode(&cancel_bytes()[..9]),
        Ok(Decoded::Supported(CANCEL))
    );
}

#[test]
fn malformed_options_are_invalid() {
    for options in [&[0][..], &[2, 28], &[1, 28, 3, 2, 1], &[255, 1]] {
        for msg in [enter_bytes(), replace_bytes(), cancel_bytes()] {
            let kind = msg[0];
            assert_eq!(
                Inbound::decode(&with_options(msg, options)),
                Err(DecodeError::BadAppendage { kind }),
                "{options:?}"
            );
        }
    }
}

#[test]
fn inbound_lengths_must_match() {
    for msg in [enter_bytes(), replace_bytes(), cancel_bytes()] {
        let kind = msg[0];
        let longer = [&msg[..], &[0]].concat();
        let mut claims_more = msg.clone();
        *claims_more.last_mut().unwrap() = 1;
        for bad in [&msg[..msg.len() - 1], &longer, &claims_more, &msg[..1]] {
            assert_eq!(
                Inbound::decode(bad),
                Err(DecodeError::WrongLength {
                    kind,
                    actual: bad.len()
                })
            );
        }
    }
    assert_eq!(Inbound::decode(b""), Err(DecodeError::Empty));
    for kind in *b"MCDEQ?" {
        assert_eq!(
            Inbound::decode(&[kind]),
            Err(DecodeError::UnknownType(kind))
        );
    }
}

#[test]
fn values_outside_the_spec_are_invalid() {
    for (msg, at, field) in [
        (enter_bytes(), 5, "side"),
        (enter_bytes(), 26, "time in force"),
        (enter_bytes(), 27, "display"),
        (enter_bytes(), 28, "capacity"),
        (enter_bytes(), 29, "intermarket sweep"),
        (enter_bytes(), 30, "cross type"),
        (replace_bytes(), 21, "time in force"),
        (replace_bytes(), 22, "display"),
        (replace_bytes(), 23, "intermarket sweep"),
    ] {
        let kind = msg[0];
        assert_eq!(
            Inbound::decode(&patched(msg, at, b'?')),
            Err(DecodeError::InvalidField {
                kind,
                field,
                value: u16::from(b'?')
            })
        );
    }
    let hidden_and_broken = patched(patched(enter_bytes(), 5, b'T'), 30, b'?');
    assert!(matches!(
        Inbound::decode(&hidden_and_broken),
        Err(DecodeError::InvalidField { .. })
    ));
}

fn details() -> OrderDetails {
    OrderDetails {
        user_ref: REF,
        side: Side::Sell,
        quantity: QTY,
        symbol: AAPL,
        price: PRICE,
        time_in_force: TimeInForce::Ioc,
        order_number: NUMBER,
        state: OrderState::Live,
        cl_ord_id: ID,
    }
}

fn accepted_bytes() -> Vec<u8> {
    layout(
        64,
        &[
            (0, b"A"),
            (1, &TIME.to_be_bytes()),
            (9, &REF.to_be_bytes()),
            (13, b"S"),
            (14, &QTY.to_be_bytes()),
            (18, b"AAPL    "),
            (26, &PRICE.to_be_bytes()),
            (34, b"3"),
            (35, b"Y"),
            (36, &NUMBER.to_be_bytes()),
            (44, b"O"),
            (45, b"N"),
            (46, b"N"),
            (47, b"L"),
            (48, b"order-000000-1"),
            (62, &[0, 0]),
        ],
    )
}

fn replaced_bytes() -> Vec<u8> {
    layout(
        68,
        &[
            (0, b"U"),
            (1, &TIME.to_be_bytes()),
            (9, &NEW_REF.to_be_bytes()),
            (13, &REF.to_be_bytes()),
            (17, b"S"),
            (18, &QTY.to_be_bytes()),
            (22, b"AAPL    "),
            (30, &PRICE.to_be_bytes()),
            (38, b"3"),
            (39, b"Y"),
            (40, &NUMBER.to_be_bytes()),
            (48, b"O"),
            (49, b"N"),
            (50, b"N"),
            (51, b"D"),
            (52, b"order-000000-1"),
            (66, &[0, 0]),
        ],
    )
}

fn canceled_bytes(reason: &[u8]) -> Vec<u8> {
    layout(
        18,
        &[
            (0, b"C"),
            (1, &TIME.to_be_bytes()),
            (9, &REF.to_be_bytes()),
            (13, &QTY.to_be_bytes()),
            (17, reason),
        ],
    )
}

fn aiq_bytes() -> Vec<u8> {
    layout(
        32,
        &[
            (0, b"D"),
            (1, &TIME.to_be_bytes()),
            (9, &REF.to_be_bytes()),
            (13, &QTY.to_be_bytes()),
            (17, b"Q"),
            (18, &OTHER_QTY.to_be_bytes()),
            (22, &PRICE.to_be_bytes()),
            (30, b"A"),
            (31, b"O"),
        ],
    )
}

fn executed_bytes(liquidity: &[u8]) -> Vec<u8> {
    layout(
        36,
        &[
            (0, b"E"),
            (1, &TIME.to_be_bytes()),
            (9, &REF.to_be_bytes()),
            (13, &QTY.to_be_bytes()),
            (17, &PRICE.to_be_bytes()),
            (25, liquidity),
            (26, &NUMBER.to_be_bytes()),
            (34, &[0, 0]),
        ],
    )
}

fn rejected_bytes(reason: u16) -> Vec<u8> {
    layout(
        29,
        &[
            (0, b"J"),
            (1, &TIME.to_be_bytes()),
            (9, &REF.to_be_bytes()),
            (13, &reason.to_be_bytes()),
            (15, b"order-000000-1"),
        ],
    )
}

fn canceled(reason: CancelReason) -> Outbound {
    Outbound::Canceled {
        timestamp: TIME,
        user_ref: REF,
        quantity: QTY,
        reason,
    }
}

fn aiq() -> Outbound {
    Outbound::AiqCanceled {
        timestamp: TIME,
        user_ref: REF,
        decremented: QTY,
        prevented: OTHER_QTY,
        price: PRICE,
    }
}

fn executed(liquidity: Liquidity) -> Outbound {
    Outbound::Executed {
        timestamp: TIME,
        user_ref: REF,
        quantity: QTY,
        price: PRICE,
        liquidity,
        match_number: NUMBER,
    }
}

fn rejected(reason: RejectReason) -> Outbound {
    Outbound::Rejected {
        timestamp: TIME,
        user_ref: REF,
        reason,
        cl_ord_id: ID,
    }
}

#[track_caller]
fn check_outbound(bytes: &[u8], message: Outbound) {
    assert_eq!(Outbound::decode(bytes), Ok(message));
    assert_eq!(outbound_bytes(message), bytes);
}

#[test]
fn outbound_messages_follow_the_layout() {
    for (code, event) in [(b"S", EventCode::StartOfDay), (b"E", EventCode::EndOfDay)] {
        check_outbound(
            &layout(10, &[(0, b"S"), (1, &TIME.to_be_bytes()), (9, code)]),
            Outbound::SystemEvent {
                timestamp: TIME,
                event,
            },
        );
    }
    check_outbound(
        &accepted_bytes(),
        Outbound::Accepted {
            timestamp: TIME,
            order: details(),
        },
    );
    check_outbound(
        &replaced_bytes(),
        Outbound::Replaced {
            timestamp: TIME,
            orig_user_ref: NEW_REF,
            order: OrderDetails {
                state: OrderState::Dead,
                ..details()
            },
        },
    );
    check_outbound(&aiq_bytes(), aiq());
    check_outbound(&executed_bytes(b"A"), executed(Liquidity::Added));
    check_outbound(&executed_bytes(b"R"), executed(Liquidity::Removed));
}

#[test]
fn reason_codes() {
    for (code, reason) in [
        (b"E", CancelReason::Closed),
        (b"I", CancelReason::ImmediateOrCancel),
        (b"Q", CancelReason::SelfMatchPrevention),
        (b"U", CancelReason::UserRequested),
    ] {
        check_outbound(&canceled_bytes(code), canceled(reason));
    }
    for (code, reason) in [
        (0x0002, RejectReason::DestinationClosed),
        (0x0003, RejectReason::InvalidDisplay),
        (0x0009, RejectReason::InvalidSide),
        (0x000F, RejectReason::Other),
        (0x0013, RejectReason::InvalidQuantity),
        (0x0017, RejectReason::InvalidSymbol),
        (0x001D, RejectReason::InvalidPrice),
        (0x0020, RejectReason::InsufficientFunds),
    ] {
        check_outbound(&rejected_bytes(code), rejected(reason));
    }
}

fn optional_outbound() -> [(Vec<u8>, Outbound); 3] {
    [
        (canceled_bytes(b"U"), canceled(CancelReason::UserRequested)),
        (aiq_bytes(), aiq()),
        (rejected_bytes(0x000F), rejected(RejectReason::Other)),
    ]
}

fn required_outbound() -> [Vec<u8>; 3] {
    [accepted_bytes(), replaced_bytes(), executed_bytes(b"A")]
}

#[test]
fn outbound_appendages() {
    for (bytes, message) in optional_outbound() {
        for extra in [&[0, 0][..], &[0, 3, 2, 28, 1]] {
            assert_eq!(Outbound::decode(&[&bytes[..], extra].concat()), Ok(message));
        }
        for extra in [&[0][..], &[0, 1], &[0, 0, 0]] {
            let bad = [&bytes[..], extra].concat();
            assert_eq!(
                Outbound::decode(&bad),
                Err(DecodeError::WrongLength {
                    kind: bytes[0],
                    actual: bad.len()
                })
            );
        }
        let kind = bytes[0];
        assert_eq!(
            Outbound::decode(&[&bytes[..], &[0, 1, 0]].concat()),
            Err(DecodeError::BadAppendage { kind })
        );
    }
    for bytes in required_outbound() {
        let kind = bytes[0];
        let message = Outbound::decode(&bytes).unwrap();
        assert_eq!(
            Outbound::decode(&with_options(bytes.clone(), &[2, 28, 1])),
            Ok(message)
        );
        assert_eq!(
            Outbound::decode(&with_options(bytes.clone(), &[0])),
            Err(DecodeError::BadAppendage { kind })
        );
        let bare = &bytes[..bytes.len() - 2];
        assert_eq!(
            Outbound::decode(bare),
            Err(DecodeError::WrongLength {
                kind,
                actual: bare.len()
            })
        );
    }
}

#[test]
fn outbound_bytes_that_are_not_messages() {
    let system = outbound_bytes(Outbound::SystemEvent {
        timestamp: TIME,
        event: EventCode::StartOfDay,
    });
    let all = optional_outbound()
        .map(|(bytes, _)| bytes)
        .into_iter()
        .chain(required_outbound())
        .chain([system.clone()]);
    for bytes in all {
        for bad in [&bytes[..bytes.len() - 1], &bytes[..1]] {
            assert_eq!(
                Outbound::decode(bad),
                Err(DecodeError::WrongLength {
                    kind: bytes[0],
                    actual: bad.len()
                })
            );
        }
    }
    assert!(Outbound::decode(&[&system[..], &[0]].concat()).is_err());
    assert_eq!(Outbound::decode(b""), Err(DecodeError::Empty));
    assert_eq!(Outbound::decode(b"O"), Err(DecodeError::UnknownType(b'O')));

    for (bytes, at, field) in [
        (system, 9, "event code"),
        (accepted_bytes(), 13, "side"),
        (accepted_bytes(), 34, "time in force"),
        (accepted_bytes(), 47, "order state"),
        (replaced_bytes(), 17, "side"),
        (replaced_bytes(), 38, "time in force"),
        (replaced_bytes(), 51, "order state"),
        (canceled_bytes(b"U"), 17, "reason"),
        (aiq_bytes(), 17, "reason"),
        (executed_bytes(b"A"), 25, "liquidity flag"),
    ] {
        let kind = bytes[0];
        assert_eq!(
            Outbound::decode(&patched(bytes, at, b'?')),
            Err(DecodeError::InvalidField {
                kind,
                field,
                value: u16::from(b'?')
            })
        );
    }
    assert_eq!(
        Outbound::decode(&rejected_bytes(0x010F)),
        Err(DecodeError::InvalidField {
            kind: b'J',
            field: "reason",
            value: 0x010F
        })
    );
}

#[test]
fn errors_say_what_is_wrong() {
    for (error, text) in [
        (DecodeError::Empty, "empty message"),
        (DecodeError::UnknownType(b'q'), "unknown message type 'q'"),
        (
            DecodeError::WrongLength {
                kind: b'X',
                actual: 10,
            },
            "message 'X' cannot be 10 bytes long",
        ),
        (
            DecodeError::InvalidField {
                kind: b'J',
                field: "reason",
                value: 0x10F,
            },
            "message 'J' has invalid reason 0x10f",
        ),
        (
            DecodeError::BadAppendage { kind: b'O' },
            "message 'O' has a malformed option",
        ),
    ] {
        assert_eq!(error.to_string(), text);
    }
    assert_eq!(format!("{ID:?}"), "ClOrdId(order-000000-1)");
}

fn side() -> impl Strategy<Value = Side> {
    prop_oneof![Just(Side::Buy), Just(Side::Sell)]
}

fn tif() -> impl Strategy<Value = TimeInForce> {
    prop_oneof![Just(TimeInForce::Day), Just(TimeInForce::Ioc)]
}

fn inbound() -> impl Strategy<Value = Inbound> {
    let enter = (any::<(u32, u32, u64, [u8; 8], [u8; 14])>(), side(), tif()).prop_map(
        |((user_ref, quantity, price, symbol, id), side, time_in_force)| {
            Inbound::Enter(EnterOrder {
                user_ref,
                side,
                quantity,
                symbol: Symbol(symbol),
                price,
                time_in_force,
                cl_ord_id: ClOrdId(id),
            })
        },
    );
    let replace = (any::<(u32, u32, u32, u64, [u8; 14])>(), tif()).prop_map(
        |((orig_user_ref, user_ref, quantity, price, id), time_in_force)| {
            Inbound::Replace(ReplaceOrder {
                orig_user_ref,
                user_ref,
                quantity,
                price,
                time_in_force,
                cl_ord_id: ClOrdId(id),
            })
        },
    );
    let cancel = any::<(u32, u32)>()
        .prop_map(|(user_ref, quantity)| Inbound::Cancel(CancelOrder { user_ref, quantity }));
    prop_oneof![enter, replace, cancel]
}

fn order_details() -> impl Strategy<Value = OrderDetails> {
    (
        any::<(u32, u32, u64, u64, [u8; 8], [u8; 14], bool)>(),
        side(),
        tif(),
    )
        .prop_map(
            |((user_ref, quantity, price, order_number, symbol, id, live), side, time_in_force)| {
                OrderDetails {
                    user_ref,
                    side,
                    quantity,
                    symbol: Symbol(symbol),
                    price,
                    time_in_force,
                    order_number,
                    state: if live {
                        OrderState::Live
                    } else {
                        OrderState::Dead
                    },
                    cl_ord_id: ClOrdId(id),
                }
            },
        )
}

fn outbound() -> impl Strategy<Value = Outbound> {
    let numbers = any::<(u64, u32, u32, u32, u64, u64, [u8; 14])>();
    (0..7, numbers, order_details()).prop_map(
        |(kind, (timestamp, user_ref, quantity, other, price, match_number, id), order)| match kind
        {
            0 => Outbound::SystemEvent {
                timestamp,
                event: EventCode::EndOfDay,
            },
            1 => Outbound::Accepted { timestamp, order },
            2 => Outbound::Replaced {
                timestamp,
                orig_user_ref: other,
                order,
            },
            3 => Outbound::Canceled {
                timestamp,
                user_ref,
                quantity,
                reason: CancelReason::Closed,
            },
            4 => Outbound::AiqCanceled {
                timestamp,
                user_ref,
                decremented: quantity,
                prevented: other,
                price,
            },
            5 => Outbound::Executed {
                timestamp,
                user_ref,
                quantity,
                price,
                liquidity: Liquidity::Removed,
                match_number,
            },
            _ => Outbound::Rejected {
                timestamp,
                user_ref,
                reason: RejectReason::InsufficientFunds,
                cl_ord_id: ClOrdId(id),
            },
        },
    )
}

proptest! {
    #[test]
    fn inbound_round_trips(message in inbound()) {
        let bytes = inbound_bytes(message);
        prop_assert_eq!(Inbound::decode(&bytes), Ok(Decoded::Supported(message)));
    }

    #[test]
    fn outbound_round_trips(message in outbound()) {
        prop_assert_eq!(Outbound::decode(&outbound_bytes(message)), Ok(message));
    }

    #[test]
    fn random_bytes_never_panic(
        kind in prop::sample::select(b"OUXSACDEJ".to_vec()),
        mut bytes in prop::collection::vec(any::<u8>(), 0..90),
    ) {
        let _ = Inbound::decode(&bytes);
        let _ = Outbound::decode(&bytes);
        if let Some(first) = bytes.first_mut() {
            *first = kind;
        }
        let _ = Inbound::decode(&bytes);
        let _ = Outbound::decode(&bytes);
    }

    #[test]
    fn damaged_messages_never_panic(
        message in inbound(),
        reply in outbound(),
        at in any::<prop::sample::Index>(),
        value in any::<u8>(),
    ) {
        for mut bytes in [inbound_bytes(message), outbound_bytes(reply)] {
            let at = at.index(bytes.len());
            bytes[at] = value;
            let _ = Inbound::decode(&bytes);
            let _ = Outbound::decode(&bytes);
        }
    }
}
