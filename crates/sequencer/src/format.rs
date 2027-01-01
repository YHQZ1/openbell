use crc32fast::Hasher;

pub const MAX_ENTRY: usize = 64 * 1024;
pub const MAX_BATCH: usize = 4 * 1024 * 1024;

pub(crate) const FILE_MAGIC: [u8; 8] = *b"OBELLLOG";
pub(crate) const VERSION_ONE: u16 = 1;
pub(crate) const VERSION_TWO: u16 = 2;
pub(crate) const PREFIX: usize = 10;
pub(crate) const VERSION_ONE_FILE_HEADER: usize = 22;
pub(crate) const VERSION_ONE_BATCH_HEADER: usize = 28;
pub(crate) const FILE_HEADER: usize = 46;
pub(crate) const BATCH_MAGIC: [u8; 4] = *b"BTCH";
pub(crate) const BATCH_HEADER: usize = 40;
pub(crate) const ENTRY_HEADER: usize = 12;
pub(crate) const VERSION_ONE_TERM: u64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub trading_day: u32,
    pub rules_version: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Mark {
    pub term: u64,
    pub number: u64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FileHeader {
    pub(crate) header: Header,
    pub(crate) previous: Mark,
    pub(crate) opening_bytes: u64,
}

impl FileHeader {
    pub(crate) fn encode(self) -> [u8; FILE_HEADER] {
        let mut bytes = [0; FILE_HEADER];
        bytes[..8].copy_from_slice(&FILE_MAGIC);
        bytes[8..10].copy_from_slice(&VERSION_TWO.to_be_bytes());
        bytes[10..14].copy_from_slice(&self.header.trading_day.to_be_bytes());
        bytes[14..18].copy_from_slice(&self.header.rules_version.to_be_bytes());
        bytes[18..26].copy_from_slice(&self.previous.term.to_be_bytes());
        bytes[26..34].copy_from_slice(&self.previous.number.to_be_bytes());
        bytes[34..42].copy_from_slice(&self.opening_bytes.to_be_bytes());
        seal(&mut bytes);
        bytes
    }

    pub(crate) fn decode(bytes: &[u8; FILE_HEADER]) -> Option<(u16, Self)> {
        if !sealed(bytes) || field(bytes, 0) != FILE_MAGIC {
            return None;
        }
        let file = Self {
            header: Header {
                trading_day: u32::from_be_bytes(field(bytes, 10)),
                rules_version: u32::from_be_bytes(field(bytes, 14)),
            },
            previous: Mark {
                term: u64::from_be_bytes(field(bytes, 18)),
                number: u64::from_be_bytes(field(bytes, 26)),
            },
            opening_bytes: u64::from_be_bytes(field(bytes, 34)),
        };
        Some((u16::from_be_bytes(field(bytes, 8)), file))
    }
}

pub(crate) fn decode_version_one(bytes: &[u8; VERSION_ONE_FILE_HEADER]) -> Option<Header> {
    if !sealed(bytes) || field(bytes, 0) != FILE_MAGIC {
        return None;
    }
    Some(Header {
        trading_day: u32::from_be_bytes(field(bytes, 10)),
        rules_version: u32::from_be_bytes(field(bytes, 14)),
    })
}

pub(crate) fn seal(bytes: &mut [u8]) {
    let checked = bytes.len() - 4;
    let checksum = crc32fast::hash(&bytes[..checked]);
    bytes[checked..].copy_from_slice(&checksum.to_be_bytes());
}

pub(crate) fn sealed(bytes: &[u8]) -> bool {
    let checked = bytes.len() - 4;
    crc32fast::hash(&bytes[..checked]) == u32::from_be_bytes(field(bytes, checked))
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Layout {
    One([u8; VERSION_ONE_FILE_HEADER]),
    Two([u8; FILE_HEADER]),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct BatchHeader {
    pub(crate) body_length: u32,
    pub(crate) first_number: u64,
    pub(crate) count: u32,
    pub(crate) term: u64,
    pub(crate) previous: u32,
    pub(crate) body_checksum: u32,
}

impl Layout {
    pub(crate) fn batch_header(&self) -> usize {
        match self {
            Self::One(_) => VERSION_ONE_BATCH_HEADER,
            Self::Two(_) => BATCH_HEADER,
        }
    }

    fn file_header(&self) -> &[u8] {
        match self {
            Self::One(bytes) => bytes,
            Self::Two(bytes) => bytes,
        }
    }

    fn checksum(&self, offset: u64, checked: &[u8]) -> u32 {
        let mut hasher = Hasher::new();
        hasher.update(self.file_header());
        hasher.update(&offset.to_be_bytes());
        hasher.update(checked);
        hasher.finalize()
    }

    pub(crate) fn link_of_file_header(&self) -> u32 {
        crc32fast::hash(self.file_header())
    }

    pub(crate) fn encode(&self, batch: BatchHeader, offset: u64) -> [u8; BATCH_HEADER] {
        let mut bytes = [0; BATCH_HEADER];
        bytes[..4].copy_from_slice(&BATCH_MAGIC);
        bytes[4..8].copy_from_slice(&batch.body_length.to_be_bytes());
        bytes[8..16].copy_from_slice(&batch.first_number.to_be_bytes());
        bytes[16..20].copy_from_slice(&batch.count.to_be_bytes());
        bytes[20..28].copy_from_slice(&batch.term.to_be_bytes());
        bytes[28..32].copy_from_slice(&batch.previous.to_be_bytes());
        bytes[32..36].copy_from_slice(&batch.body_checksum.to_be_bytes());
        let checksum = self.checksum(offset, &bytes[..36]);
        bytes[36..].copy_from_slice(&checksum.to_be_bytes());
        bytes
    }

    pub(crate) fn decode(&self, bytes: &[u8], offset: u64) -> Option<(BatchHeader, u32)> {
        let size = self.batch_header();
        if bytes.len() < size || field(bytes, 0) != BATCH_MAGIC {
            return None;
        }
        let checksum = u32::from_be_bytes(field(bytes, size - 4));
        if self.checksum(offset, &bytes[..size - 4]) != checksum {
            return None;
        }
        let (term, previous, body_checksum) = match self {
            Self::One(_) => (VERSION_ONE_TERM, 0, 20),
            Self::Two(_) => (
                u64::from_be_bytes(field(bytes, 20)),
                u32::from_be_bytes(field(bytes, 28)),
                32,
            ),
        };
        let batch = BatchHeader {
            body_length: u32::from_be_bytes(field(bytes, 4)),
            first_number: u64::from_be_bytes(field(bytes, 8)),
            count: u32::from_be_bytes(field(bytes, 16)),
            term,
            previous,
            body_checksum: u32::from_be_bytes(field(bytes, body_checksum)),
        };
        Some((batch, checksum))
    }

    pub(crate) fn follows(&self, batch: BatchHeader, link: u32) -> bool {
        matches!(self, Self::One(_)) || batch.previous == link
    }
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
