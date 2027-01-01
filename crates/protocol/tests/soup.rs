use openbell_protocol::soup::{
    BadLength, ClientPacket, DecodeError, EncodeError, PacketReader, RejectCode, ServerPacket,
};
use proptest::prelude::*;

fn framed(kind: u8, payload: &[&[u8]]) -> Vec<u8> {
    let payload = payload.concat();
    let length = u16::try_from(payload.len() + 1).unwrap();
    [&length.to_be_bytes()[..], &[kind], &payload].concat()
}

#[track_caller]
fn check_client(bytes: &[u8], packet: ClientPacket) {
    let mut out = Vec::new();
    packet.encode(&mut out).unwrap();
    assert_eq!(out, bytes);
    assert_eq!(ClientPacket::decode(&bytes[2..]), Ok(packet));
}

#[track_caller]
fn check_server(bytes: &[u8], packet: ServerPacket) {
    let mut out = Vec::new();
    packet.encode(&mut out).unwrap();
    assert_eq!(out, bytes);
    assert_eq!(ServerPacket::decode(&bytes[2..]), Ok(packet));
}

const LOGIN: ClientPacket = ClientPacket::LoginRequest {
    username: b"ab",
    password: b"secret",
    session: b"S1",
    sequence: 42,
};

const LOGIN_BYTES: &[u8] = b"\x00\x2fLab    secret            S1                  42";

#[test]
fn login_request_layout() {
    assert_eq!(LOGIN_BYTES.len(), 2 + 47);
    assert_eq!(&LOGIN_BYTES[3..9], b"ab    ");
    assert_eq!(&LOGIN_BYTES[9..19], b"secret    ");
    assert_eq!(&LOGIN_BYTES[19..29], b"        S1");
    assert_eq!(&LOGIN_BYTES[29..49], b"                  42");
    check_client(LOGIN_BYTES, LOGIN);
}

#[test]
fn login_fields_may_be_blank_or_full() {
    check_client(
        &framed(
            b'L',
            &[
                b"abcdef",
                b"0123456789",
                b"          ",
                b"                   0",
            ],
        ),
        ClientPacket::LoginRequest {
            username: b"abcdef",
            password: b"0123456789",
            session: b"",
            sequence: 0,
        },
    );
    check_server(
        &framed(b'A', &[b"ABCDEFGHIJ", b"18446744073709551615"]),
        ServerPacket::LoginAccepted {
            session: b"ABCDEFGHIJ",
            sequence: u64::MAX,
        },
    );
}

#[test]
fn a_requested_session_and_number_may_be_padded_on_either_side() {
    let packet = framed(
        b'L',
        &[
            b"ab    ",
            b"secret    ",
            b"S1        ",
            b"42                  ",
        ],
    );
    assert_eq!(ClientPacket::decode(&packet[2..]), Ok(LOGIN));
}

#[test]
fn client_packets() {
    check_client(&[0, 3, b'+', b'h', b'i'], ClientPacket::Debug(b"hi"));
    check_client(
        &[0, 3, b'U', 0, 10],
        ClientPacket::UnsequencedData(&[0, 10]),
    );
    check_client(&[0, 1, b'U'], ClientPacket::UnsequencedData(b""));
    check_client(&[0, 1, b'R'], ClientPacket::Heartbeat);
    check_client(&[0, 1, b'O'], ClientPacket::LogoutRequest);
}

#[test]
fn server_packets() {
    check_server(
        &framed(b'A', &[b"        S1", b"                   7"]),
        ServerPacket::LoginAccepted {
            session: b"S1",
            sequence: 7,
        },
    );
    check_server(
        &[0, 2, b'J', b'A'],
        ServerPacket::LoginRejected(RejectCode::NotAuthorized),
    );
    check_server(
        &[0, 2, b'J', b'S'],
        ServerPacket::LoginRejected(RejectCode::SessionNotAvailable),
    );
    check_server(&[0, 3, b'+', b'h', b'i'], ServerPacket::Debug(b"hi"));
    check_server(&[0, 3, b'S', 0, 10], ServerPacket::SequencedData(&[0, 10]));
    check_server(&[0, 1, b'H'], ServerPacket::Heartbeat);
    check_server(&[0, 1, b'Z'], ServerPacket::EndOfSession);
}

#[test]
fn bad_packets() {
    assert_eq!(ClientPacket::decode(b""), Err(DecodeError::Empty));
    assert_eq!(ServerPacket::decode(b""), Err(DecodeError::Empty));
    for kind in *b"SHAJZ?" {
        assert_eq!(
            ClientPacket::decode(&[kind]),
            Err(DecodeError::UnknownType(kind))
        );
    }
    for kind in *b"LURO?" {
        assert_eq!(
            ServerPacket::decode(&[kind]),
            Err(DecodeError::UnknownType(kind))
        );
    }
    for kind in *b"RO" {
        assert_eq!(
            ClientPacket::decode(&[kind, 0]),
            Err(DecodeError::WrongLength { kind, actual: 2 })
        );
    }
    for kind in *b"HZ" {
        assert_eq!(
            ServerPacket::decode(&[kind, 0]),
            Err(DecodeError::WrongLength { kind, actual: 2 })
        );
    }
    let login = &LOGIN_BYTES[2..];
    let accepted = framed(b'A', &[b"        S1", b"                   7"]);
    for bad in [&login[..46], &[login, &b" "[..]].concat()] {
        assert_eq!(
            ClientPacket::decode(bad),
            Err(DecodeError::WrongLength {
                kind: b'L',
                actual: bad.len()
            })
        );
    }
    for bad in [&accepted[2..32], &[&accepted[2..], &b" "[..]].concat()] {
        assert_eq!(
            ServerPacket::decode(bad),
            Err(DecodeError::WrongLength {
                kind: b'A',
                actual: bad.len()
            })
        );
    }
    for bad in [&b"J"[..], b"JAA"] {
        assert!(matches!(
            ServerPacket::decode(bad),
            Err(DecodeError::WrongLength { kind: b'J', .. })
        ));
    }
    assert_eq!(
        ServerPacket::decode(b"JX"),
        Err(DecodeError::InvalidField {
            kind: b'J',
            field: "reason"
        })
    );
}

#[test]
fn bad_login_fields() {
    let good: [&[u8]; 4] = [
        b"ab    ",
        b"secret    ",
        b"          ",
        b"                   1",
    ];
    let cases: [(usize, &[u8], &str); 13] = [
        (0, b" ab   ", "username"),
        (0, b"a\0    ", "username"),
        (1, b"    secret", "password"),
        (1, b"secr\xc3\xa9    ", "password"),
        (2, b"        \n1", "session"),
        (2, b"        1\n", "session"),
        (3, b"                    ", "sequence number"),
        (3, b"                  1\n", "sequence number"),
        (3, b"                  +1", "sequence number"),
        (3, b"                  -1", "sequence number"),
        (3, b"                 1 2", "sequence number"),
        (3, b"                  1x", "sequence number"),
        (3, b"99999999999999999999", "sequence number"),
    ];
    for (at, value, field) in cases {
        let mut parts = good;
        parts[at] = value;
        let packet = framed(b'L', &parts);
        assert_eq!(
            ClientPacket::decode(&packet[2..]),
            Err(DecodeError::InvalidField { kind: b'L', field }),
            "{value:?}"
        );
    }
}

#[test]
fn values_that_cannot_be_sent() {
    let login = |username, password, session| ClientPacket::LoginRequest {
        username,
        password,
        session,
        sequence: 1,
    };
    for (packet, field) in [
        (login(b"abcdefg", b"p", b""), "username"),
        (login(b"u ", b"p", b""), "username"),
        (login(b"u", b"01234567890", b""), "password"),
        (login(b"u", b" p", b""), "password"),
        (login(b"u", b"p", b"ABCDEFGHIJK"), "session"),
        (login(b"u", b"p", b"\t"), "session"),
    ] {
        let mut out = Vec::new();
        assert_eq!(
            packet.encode(&mut out),
            Err(EncodeError::InvalidField(field))
        );
        assert!(out.is_empty());
    }
    let mut out = Vec::new();
    let accepted = ServerPacket::LoginAccepted {
        session: b"ABCDEFGHIJK",
        sequence: 1,
    };
    assert_eq!(
        accepted.encode(&mut out),
        Err(EncodeError::InvalidField("session"))
    );

    let largest = vec![7; usize::from(u16::MAX) - 1];
    ServerPacket::SequencedData(&largest)
        .encode(&mut out)
        .unwrap();
    assert_eq!(out[..3], [0xff, 0xff, b'S']);
    let too_large = vec![7; usize::from(u16::MAX)];
    out.clear();
    assert_eq!(
        ClientPacket::UnsequencedData(&too_large).encode(&mut out),
        Err(EncodeError::TooLong)
    );
    assert!(out.is_empty());
}

fn read_all(reader: &mut PacketReader, mut input: &[u8]) -> Vec<Vec<u8>> {
    let mut packets = Vec::new();
    while let Some(packet) = reader.read(&mut input).unwrap() {
        packets.push(packet.to_vec());
    }
    assert!(input.is_empty());
    packets
}

#[test]
fn the_reader_waits_for_a_whole_packet() {
    let mut reader = PacketReader::new(3);
    for byte in [0, 3, b'U', 1] {
        assert!(read_all(&mut reader, &[byte]).is_empty());
    }
    assert_eq!(
        read_all(&mut reader, &[2, 0, 1, b'R', 0]),
        [&[b'U', 1, 2][..], b"R"]
    );
    assert_eq!(read_all(&mut reader, &[1, b'O']), [b"O"]);
    assert!(read_all(&mut reader, b"").is_empty());
}

#[test]
fn the_reader_takes_only_what_it_returns() {
    let mut reader = PacketReader::new(8);
    let mut input: &[u8] = &[0, 1, b'R', 0, 1, b'O'];
    assert_eq!(reader.read(&mut input), Ok(Some(&b"R"[..])));
    assert_eq!(input, [0, 1, b'O']);
}

#[test]
fn a_length_over_the_limit_is_refused_before_the_packet_arrives() {
    for (bytes, length) in [([0, 4], 4), ([1, 0], 256), ([0, 0], 0)] {
        let mut reader = PacketReader::new(3);
        let mut input: &[u8] = &bytes;
        assert_eq!(reader.read(&mut input), Err(BadLength(length)));
        let mut more: &[u8] = &[0, 1, b'R'];
        assert_eq!(reader.read(&mut more), Err(BadLength(length)));
        assert_eq!(more.len(), 3);
    }
}

#[test]
fn errors_say_what_is_wrong() {
    for (error, text) in [
        (BadLength(0).to_string(), "packet length 0 is not allowed"),
        (DecodeError::Empty.to_string(), "empty packet"),
        (
            DecodeError::UnknownType(b'q').to_string(),
            "unknown packet type 'q'",
        ),
        (
            DecodeError::WrongLength {
                kind: b'H',
                actual: 2,
            }
            .to_string(),
            "packet 'H' cannot be 2 bytes long",
        ),
        (
            DecodeError::InvalidField {
                kind: b'L',
                field: "username",
            }
            .to_string(),
            "packet 'L' has invalid username",
        ),
        (
            EncodeError::TooLong.to_string(),
            "data does not fit in one packet",
        ),
        (
            EncodeError::InvalidField("session").to_string(),
            "session cannot be sent",
        ),
    ] {
        assert_eq!(error, text);
    }
}

fn client_packet() -> impl Strategy<Value = (u8, Vec<u8>, u64)> {
    (
        0..5u8,
        prop::collection::vec(any::<u8>(), 0..40),
        any::<u64>(),
    )
}

proptest! {
    #[test]
    fn login_round_trips(
        username in "([!-~]([ -~]{0,4}[!-~])?)?",
        password in "([!-~]([ -~]{0,8}[!-~])?)?",
        session in "([!-~]([ -~]{0,8}[!-~])?)?",
        sequence in any::<u64>(),
    ) {
        let request = ClientPacket::LoginRequest {
            username: username.as_bytes(),
            password: password.as_bytes(),
            session: session.as_bytes(),
            sequence,
        };
        let accepted = ServerPacket::LoginAccepted { session: session.as_bytes(), sequence };
        let mut out = Vec::new();
        request.encode(&mut out).unwrap();
        prop_assert_eq!(ClientPacket::decode(&out[2..]), Ok(request));
        out.clear();
        accepted.encode(&mut out).unwrap();
        prop_assert_eq!(ServerPacket::decode(&out[2..]), Ok(accepted));
    }

    #[test]
    fn packets_survive_any_cutting(
        packets in prop::collection::vec(client_packet(), 0..8),
        sizes in prop::collection::vec(0..20usize, 1..8),
    ) {
        let mut stream = Vec::new();
        for (kind, data, _) in &packets {
            let packet = match kind {
                0 => ClientPacket::Debug(data),
                1 => ClientPacket::UnsequencedData(data),
                2 => ClientPacket::Heartbeat,
                3 => ClientPacket::LogoutRequest,
                _ => LOGIN,
            };
            packet.encode(&mut stream).unwrap();
        }
        let whole = read_all(&mut PacketReader::new(64), &stream);
        prop_assert_eq!(whole.len(), packets.len());

        let mut reader = PacketReader::new(64);
        let mut pieces = Vec::new();
        let mut rest = &stream[..];
        for turn in 0.. {
            if rest.is_empty() {
                break;
            }
            let size = (sizes[turn % sizes.len()] + usize::from(turn % sizes.len() == 0))
                .min(rest.len());
            let (piece, after) = rest.split_at(size);
            pieces.extend(read_all(&mut reader, piece));
            rest = after;
        }
        prop_assert_eq!(pieces, whole);
    }

    #[test]
    fn random_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..80)) {
        let _ = ClientPacket::decode(&bytes);
        let _ = ServerPacket::decode(&bytes);
        let mut reader = PacketReader::new(16);
        let mut input = &bytes[..];
        while let Ok(Some(packet)) = reader.read(&mut input) {
            prop_assert!(packet.len() <= 16);
        }
    }
}
