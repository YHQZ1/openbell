use openbell_engine::{Account, Command, DecodeError, TimeInForce};
use openbell_protocol::itch::{Side, Symbol};
use proptest::prelude::*;

use crate::common::{AAA, ASHA, client};

fn encode(command: Command) -> Vec<u8> {
    let mut bytes = Vec::new();
    command.encode(&mut bytes);
    bytes
}

fn one_of_each() -> [Command; 11] {
    let account = Account(0x0102_0304);
    [
        Command::AddStock { symbol: AAA },
        Command::OpenAccount { account },
        Command::Join {
            account,
            amount: 0x0102_0304_0506_0708,
        },
        Command::DepositCash {
            account,
            amount: 0x0102_0304_0506_0708,
        },
        Command::DepositShares {
            account,
            symbol: AAA,
            shares: 5,
        },
        Command::OpenMarket,
        Command::CloseMarket,
        Command::Enter {
            account,
            request: 2,
            side: Side::Sell,
            shares: 3,
            symbol: AAA,
            price: 4,
            time_in_force: TimeInForce::ImmediateOrCancel,
            client_order_id: client(b'c'),
        },
        Command::Replace {
            account,
            original: 2,
            request: 3,
            shares: 4,
            price: 5,
            time_in_force: TimeInForce::Day,
            client_order_id: client(b'd'),
        },
        Command::Cancel {
            account,
            request: 2,
            shares: 3,
        },
        Command::Refuse {
            account,
            request: 2,
            reason: 0x0506,
            client_order_id: client(b'e'),
        },
    ]
}

#[test]
fn the_bytes_of_an_order_are_big_endian_and_fixed() {
    let command = Command::Enter {
        account: Account(0x0102_0304),
        request: 0x0506_0708,
        side: Side::Buy,
        shares: 0x090a_0b0c,
        symbol: AAA,
        price: 0x1112_1314_1516_1718,
        time_in_force: TimeInForce::Day,
        client_order_id: client(b'z'),
    };
    let mut expected = vec![b'E', 1, 2, 3, 4, 5, 6, 7, 8, b'B', 9, 10, 11, 12];
    expected.extend(b"AAA     ");
    expected.extend([0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, b'D']);
    expected.extend([b'z'; 14]);
    assert_eq!(encode(command), expected);
}

#[test]
fn every_command_has_a_fixed_length_and_reads_back() {
    let lengths = [9, 5, 13, 13, 21, 1, 1, 45, 40, 13, 25];
    for (command, length) in one_of_each().into_iter().zip(lengths) {
        let bytes = encode(command);
        assert_eq!(bytes.len(), length, "{command:?}");
        assert_eq!(Command::decode(&bytes), Ok(command));
        for end in 0..length {
            assert_eq!(Command::decode(&bytes[..end]), Err(DecodeError::TooShort));
        }
        let longer = [bytes, vec![0]].concat();
        assert_eq!(Command::decode(&longer), Err(DecodeError::TooLong));
    }
}

#[test]
fn the_bytes_of_a_join_are_fixed() {
    let command = Command::Join {
        account: Account(0x0102_0304),
        amount: 0x1112_1314_1516_1718,
    };
    let expected = [b'N', 1, 2, 3, 4, 17, 18, 19, 20, 21, 22, 23, 24];
    assert_eq!(encode(command), expected);
}

#[test]
fn unknown_letters_are_named() {
    assert_eq!(
        Command::decode(b"?"),
        Err(DecodeError::UnknownCommand(b'?'))
    );
    let mut bytes = encode(Command::Enter {
        account: ASHA,
        request: 1,
        side: Side::Buy,
        shares: 1,
        symbol: Symbol(*b"AAA     "),
        price: 1,
        time_in_force: TimeInForce::Day,
        client_order_id: client(b'a'),
    });
    bytes[9] = b'X';
    assert_eq!(Command::decode(&bytes), Err(DecodeError::UnknownSide(b'X')));
    bytes[9] = b'B';
    bytes[30] = b'G';
    assert_eq!(
        Command::decode(&bytes),
        Err(DecodeError::UnknownTimeInForce(b'G'))
    );
}

proptest! {
    #[test]
    fn any_bytes_decode_or_fail_without_panic(
        kind in prop::sample::select(b"SANCHOZERXJ?".to_vec()),
        rest in prop::collection::vec(any::<u8>(), 0..50),
    ) {
        let bytes = [vec![kind], rest].concat();
        if let Ok(command) = Command::decode(&bytes) {
            prop_assert_eq!(encode(command), bytes);
        }
    }
}
