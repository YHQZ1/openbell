use openbell_protocol::door::{DecodeError, Reply, Request};
use openbell_protocol::itch::Symbol;
use proptest::prelude::*;

const ACCOUNT: u32 = 0x0102_0304;
const AMOUNT: u64 = 0x1112_1314_1516_1718;
const AMOUNT_BYTES: &[u8] = b"\x11\x12\x13\x14\x15\x16\x17\x18";

fn with_account(kind: u8, rest: &[u8]) -> Vec<u8> {
    [&[kind, 1, 2, 3, 4], rest].concat()
}

fn requests() -> Vec<(Request<'static>, Vec<u8>)> {
    let (account, cash) = (ACCOUNT, AMOUNT);
    vec![
        (
            Request::Join { account, cash },
            with_account(b'J', AMOUNT_BYTES),
        ),
        (
            Request::Order {
                account,
                message: b"order",
            },
            with_account(b'O', b"order"),
        ),
        (
            Request::Key {
                account,
                hash: [7; 32],
            },
            with_account(b'K', &[7; 32]),
        ),
        (Request::KeyOff { account }, with_account(b'X', b"")),
        (Request::KeysReady, b"R".to_vec()),
    ]
}

fn replies() -> Vec<(Reply<'static>, Vec<u8>)> {
    let account = ACCOUNT;
    vec![
        (
            Reply::Joined {
                account,
                cash: AMOUNT,
            },
            with_account(b'J', AMOUNT_BYTES),
        ),
        (
            Reply::Holds {
                account,
                symbol: Symbol(*b"QUILLFOX"),
                shares: AMOUNT,
            },
            with_account(b'H', &[b"QUILLFOX", AMOUNT_BYTES].concat()),
        ),
        (Reply::JoinRefused { account }, with_account(b'F', b"")),
        (
            Reply::Order {
                account,
                message: b"reply",
            },
            with_account(b'O', b"reply"),
        ),
    ]
}

#[test]
fn every_request_has_its_exact_bytes() {
    for (request, bytes) in requests() {
        let mut encoded = Vec::new();
        request.encode(&mut encoded);
        assert_eq!(encoded, bytes, "{request:?}");
        assert_eq!(Request::decode(&bytes), Ok(request));
    }
}

#[test]
fn every_reply_has_its_exact_bytes() {
    for (reply, bytes) in replies() {
        let mut encoded = Vec::new();
        reply.encode(&mut encoded);
        assert_eq!(encoded, bytes, "{reply:?}");
        assert_eq!(Reply::decode(&bytes), Ok(reply));
    }
}

#[test]
fn a_message_of_the_wrong_length_is_refused() {
    let wrong = |bytes: &[u8]| DecodeError::WrongLength {
        kind: bytes[0],
        actual: bytes.len(),
    };
    for (request, mut bytes) in requests() {
        let order = matches!(request, Request::Order { .. });
        if !order {
            bytes.push(0);
            assert_eq!(Request::decode(&bytes), Err(wrong(&bytes)));
            bytes.pop();
        }
        for length in 1..if order { 6 } else { bytes.len() } {
            let cut = &bytes[..length];
            assert_eq!(Request::decode(cut), Err(wrong(cut)));
        }
    }
    for (reply, mut bytes) in replies() {
        let order = matches!(reply, Reply::Order { .. });
        if !order {
            bytes.push(0);
            assert_eq!(Reply::decode(&bytes), Err(wrong(&bytes)));
            bytes.pop();
        }
        for length in 1..if order { 6 } else { bytes.len() } {
            let cut = &bytes[..length];
            assert_eq!(Reply::decode(cut), Err(wrong(cut)));
        }
    }
}

#[test]
fn refusals_say_what_is_wrong() {
    assert_eq!(Request::decode(b""), Err(DecodeError::Empty));
    assert_eq!(Reply::decode(b""), Err(DecodeError::Empty));
    assert_eq!(Request::decode(b"H"), Err(DecodeError::UnknownType(b'H')));
    assert_eq!(Reply::decode(b"K"), Err(DecodeError::UnknownType(b'K')));
    assert_eq!(DecodeError::Empty.to_string(), "empty message");
    assert_eq!(
        DecodeError::UnknownType(b'K').to_string(),
        "unknown message type 'K'"
    );
    assert_eq!(
        DecodeError::WrongLength {
            kind: b'X',
            actual: 9
        }
        .to_string(),
        "message 'X' cannot be 9 bytes long"
    );
}

proptest! {
    #[test]
    fn whatever_is_read_is_written_back_the_same(
        kind in prop::sample::select(b"JOKXRHF".to_vec()),
        rest in prop::collection::vec(any::<u8>(), 0..48),
    ) {
        let bytes = [&[kind], &rest[..]].concat();
        if let Ok(request) = Request::decode(&bytes) {
            let mut encoded = Vec::new();
            request.encode(&mut encoded);
            prop_assert_eq!(&encoded, &bytes);
        }
        if let Ok(reply) = Reply::decode(&bytes) {
            let mut encoded = Vec::new();
            reply.encode(&mut encoded);
            prop_assert_eq!(&encoded, &bytes);
        }
    }
}
