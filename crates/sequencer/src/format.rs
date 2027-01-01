use crc32fast::Hasher;

pub const MAX_ENTRY: usize = 64 * 1024;
pub const MAX_BATCH: usize = 4 * 1024 * 1024;

pub(crate) const FILE_MAGIC: [u8; 8] = *b"OBELLLOG";
pub(crate) const FORMAT_VERSION: u16 = 1;
pub(crate) const FILE_HEADER: usize = 22;
pub(crate) const BATCH_MAGIC: [u8; 4] = *b"BTCH";
pub(crate) const BATCH_HEADER: usize = 28;
pub(crate) const ENTRY_HEADER: usize = 12;

const FILE_CHECKED: usize = FILE_HEADER - 4;
const BATCH_CHECKED: usize = BATCH_HEADER - 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub trading_day: u32,
    pub rules_version: u32,
}

impl Header {
    pub(crate) fn encode(self) -> [u8; FILE_HEADER] {
        let mut bytes = [0; FILE_HEADER];
        bytes[..8].copy_from_slice(&FILE_MAGIC);
        bytes[8..10].copy_from_slice(&FORMAT_VERSION.to_be_bytes());
        bytes[10..14].copy_from_slice(&self.trading_day.to_be_bytes());
        bytes[14..18].copy_from_slice(&self.rules_version.to_be_bytes());
        let checksum = crc32fast::hash(&bytes[..FILE_CHECKED]);
        bytes[FILE_CHECKED..].copy_from_slice(&checksum.to_be_bytes());
        bytes
    }

    pub(crate) fn decode(bytes: &[u8; FILE_HEADER]) -> Option<(u16, Self)> {
        let checksum = u32::from_be_bytes(field(bytes, FILE_CHECKED));
        if field(bytes, 0) != FILE_MAGIC || crc32fast::hash(&bytes[..FILE_CHECKED]) != checksum {
            return None;
        }
        let header = Self {
            trading_day: u32::from_be_bytes(field(bytes, 10)),
            rules_version: u32::from_be_bytes(field(bytes, 14)),
        };
        Some((u16::from_be_bytes(field(bytes, 8)), header))
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct BatchHeader {
    pub(crate) body_length: u32,
    pub(crate) first_number: u64,
    pub(crate) count: u32,
    pub(crate) body_checksum: u32,
}

impl BatchHeader {
    pub(crate) fn encode(self, file: Header, offset: u64) -> [u8; BATCH_HEADER] {
        let mut bytes = [0; BATCH_HEADER];
        bytes[..4].copy_from_slice(&BATCH_MAGIC);
        bytes[4..8].copy_from_slice(&self.body_length.to_be_bytes());
        bytes[8..16].copy_from_slice(&self.first_number.to_be_bytes());
        bytes[16..20].copy_from_slice(&self.count.to_be_bytes());
        bytes[20..24].copy_from_slice(&self.body_checksum.to_be_bytes());
        let checksum = header_checksum(file, offset, &bytes[..BATCH_CHECKED]);
        bytes[BATCH_CHECKED..].copy_from_slice(&checksum.to_be_bytes());
        bytes
    }

    pub(crate) fn decode(bytes: &[u8], file: Header, offset: u64) -> Option<Self> {
        if bytes.len() < BATCH_HEADER || field(bytes, 0) != BATCH_MAGIC {
            return None;
        }
        let checksum = u32::from_be_bytes(field(bytes, BATCH_CHECKED));
        if header_checksum(file, offset, &bytes[..BATCH_CHECKED]) != checksum {
            return None;
        }
        Some(Self {
            body_length: u32::from_be_bytes(field(bytes, 4)),
            first_number: u64::from_be_bytes(field(bytes, 8)),
            count: u32::from_be_bytes(field(bytes, 16)),
            body_checksum: u32::from_be_bytes(field(bytes, 20)),
        })
    }
}

fn header_checksum(file: Header, offset: u64, checked: &[u8]) -> u32 {
    let mut hasher = Hasher::new();
    hasher.update(&file.encode());
    hasher.update(&offset.to_be_bytes());
    hasher.update(checked);
    hasher.finalize()
}

pub(crate) fn field<const N: usize>(bytes: &[u8], at: usize) -> [u8; N] {
    let mut out = [0; N];
    out.copy_from_slice(&bytes[at..at + N]);
    out
}

pub(crate) fn push_entry(body: &mut Vec<u8>, time: u64, bytes: &[u8]) {
    body.extend_from_slice(&time.to_be_bytes());
    body.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    body.extend_from_slice(bytes);
}

pub(crate) fn split_entry(body: &[u8]) -> Option<(u64, &[u8], &[u8])> {
    let (header, rest) = body.split_at_checked(ENTRY_HEADER)?;
    let time = u64::from_be_bytes(field(header, 0));
    let length = u32::from_be_bytes(field(header, 8)) as usize;
    if length > MAX_ENTRY {
        return None;
    }
    let (bytes, rest) = rest.split_at_checked(length)?;
    Some((time, bytes, rest))
}
