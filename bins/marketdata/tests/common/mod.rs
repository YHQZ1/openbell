pub(crate) const MILLI: u64 = 1_000_000;
pub(crate) const SECOND: u64 = 1_000 * MILLI;
pub(crate) const FOUR: u64 = 4 * 3_600 * SECOND;

fn message(kind: u8, len: usize, locate: u16, time: u64, fields: &[(usize, &[u8])]) -> Vec<u8> {
    let mut m = vec![0; len];
    m[0] = kind;
    m[1..3].copy_from_slice(&locate.to_be_bytes());
    m[5..11].copy_from_slice(&time.to_be_bytes()[2..]);
    for &(at, field) in fields {
        m[at..at + field.len()].copy_from_slice(field);
    }
    m
}

pub(crate) fn directory(locate: u16, time: u64, symbol: &str) -> Vec<u8> {
    let symbol = format!("{symbol:<8}");
    message(b'R', 39, locate, time, &[(11, symbol.as_bytes())])
}

pub(crate) fn add(
    locate: u16,
    time: u64,
    order: u64,
    side: u8,
    shares: u32,
    price: u32,
) -> Vec<u8> {
    message(
        b'A',
        36,
        locate,
        time,
        &[
            (11, &order.to_be_bytes()),
            (19, &[side]),
            (20, &shares.to_be_bytes()),
            (32, &price.to_be_bytes()),
        ],
    )
}

pub(crate) fn execute(locate: u16, time: u64, order: u64, shares: u32) -> Vec<u8> {
    message(
        b'E',
        31,
        locate,
        time,
        &[(11, &order.to_be_bytes()), (19, &shares.to_be_bytes())],
    )
}

pub(crate) fn execute_at(
    locate: u16,
    time: u64,
    order: u64,
    shares: u32,
    price: u32,
    printable: u8,
) -> Vec<u8> {
    message(
        b'C',
        36,
        locate,
        time,
        &[
            (11, &order.to_be_bytes()),
            (19, &shares.to_be_bytes()),
            (31, &[printable]),
            (32, &price.to_be_bytes()),
        ],
    )
}

pub(crate) fn hidden(locate: u16, time: u64, shares: u32, price: u32) -> Vec<u8> {
    message(
        b'P',
        44,
        locate,
        time,
        &[(20, &shares.to_be_bytes()), (32, &price.to_be_bytes())],
    )
}

pub(crate) fn framed(messages: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for m in messages {
        bytes.extend(u16::try_from(m.len()).unwrap().to_be_bytes());
        bytes.extend(m);
    }
    bytes
}
