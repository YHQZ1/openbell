pub(crate) fn bytes<const N: usize>(msg: &[u8], at: usize) -> [u8; N] {
    let mut out = [0; N];
    out.copy_from_slice(&msg[at..at + N]);
    out
}

pub(crate) fn u16_at(msg: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(bytes(msg, at))
}

pub(crate) fn u32_at(msg: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes(msg, at))
}

pub(crate) fn u64_at(msg: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(bytes(msg, at))
}
