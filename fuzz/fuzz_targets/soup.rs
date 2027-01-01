#![no_main]

use libfuzzer_sys::fuzz_target;
use openbell_protocol::soup::{BadLength, ClientPacket, PacketReader, ServerPacket};

const LIMIT: u16 = 64;

fuzz_target!(|input: &[u8]| {
    let Some((sizes, stream)) = input.split_first_chunk::<4>() else {
        return;
    };
    let whole = read(&[stream]);
    assert_eq!(whole, split(stream));

    let mut pieces = Vec::new();
    let mut rest = stream;
    for size in sizes.iter().cycle() {
        if rest.is_empty() {
            break;
        }
        let size = usize::from(*size).max(1).min(rest.len());
        let (piece, after) = rest.split_at(size);
        pieces.extend([piece, &[]]);
        rest = after;
    }
    assert_eq!(read(&pieces), whole);

    for packet in &whole.0 {
        client(packet);
        server(packet);
    }
    client(stream);
    server(stream);
});

type Packets = (Vec<Vec<u8>>, Option<BadLength>);

fn read(pieces: &[&[u8]]) -> Packets {
    let mut reader = PacketReader::new(LIMIT);
    let mut packets = Vec::new();
    for &piece in pieces {
        let mut input = piece;
        loop {
            match reader.read(&mut input) {
                Ok(Some(packet)) => packets.push(packet.to_vec()),
                Ok(None) => break,
                Err(error) => return (packets, Some(error)),
            }
        }
        assert!(input.is_empty());
    }
    (packets, None)
}

fn split(mut rest: &[u8]) -> Packets {
    let mut packets = Vec::new();
    while let [high, low, tail @ ..] = rest {
        let length = u16::from(*high) * 256 + u16::from(*low);
        if length == 0 || length > LIMIT {
            return (packets, Some(BadLength(length)));
        }
        let Some((packet, after)) = tail.split_at_checked(usize::from(length)) else {
            break;
        };
        packets.push(packet.to_vec());
        rest = after;
    }
    (packets, None)
}

fn client(bytes: &[u8]) {
    if let Ok(packet) = ClientPacket::decode(bytes) {
        let mut encoded = Vec::new();
        if packet.encode(&mut encoded).is_ok() {
            assert_eq!(ClientPacket::decode(&encoded[2..]), Ok(packet));
        } else {
            assert!(bytes.len() > usize::from(u16::MAX));
        }
    }
}

fn server(bytes: &[u8]) {
    if let Ok(packet) = ServerPacket::decode(bytes) {
        let mut encoded = Vec::new();
        if packet.encode(&mut encoded).is_ok() {
            assert_eq!(ServerPacket::decode(&encoded[2..]), Ok(packet));
        } else {
            assert!(bytes.len() > usize::from(u16::MAX));
        }
    }
}
