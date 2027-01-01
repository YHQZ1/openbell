use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use crate::disk::{Disk, DiskFile, OsDisk};
use crate::format::{
    BATCH_HEADER, BATCH_MAGIC, BatchHeader, ENTRY_HEADER, FILE_HEADER, FORMAT_VERSION, Header,
    MAX_BATCH, MAX_ENTRY, push_entry, split_entry,
};

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Locked,
    NotALog,
    UnknownFormat(u16),
    WrongHeader { found: Header },
    Damaged { offset: u64, number: u64 },
    Unusable,
    EmptyBatch,
    EntryTooLarge,
    BatchTooLarge,
    OutOfNumbers,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "disk error: {error}"),
            Self::Locked => f.write_str("another process has the log open"),
            Self::NotALog => f.write_str("not a log file, or its header is damaged"),
            Self::UnknownFormat(version) => write!(f, "unknown log format {version}"),
            Self::WrongHeader { found } => write!(
                f,
                "the log is for trading day {} and rules version {}",
                found.trading_day, found.rules_version
            ),
            Self::Damaged { offset, number } => write!(
                f,
                "the log is damaged at byte {offset}, in the batch that starts with message {number}"
            ),
            Self::Unusable => f.write_str("the log is unusable after a disk error"),
            Self::EmptyBatch => f.write_str("a batch needs at least one entry"),
            Self::EntryTooLarge => write!(f, "an entry is larger than {MAX_ENTRY} bytes"),
            Self::BatchTooLarge => write!(f, "a batch is larger than {MAX_BATCH} bytes"),
            Self::OutOfNumbers => f.write_str("no message numbers are left"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub time: u64,
    pub bytes: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub number: u64,
    pub time: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stored<'a> {
    pub number: u64,
    pub time: u64,
    pub bytes: &'a [u8],
}

#[derive(Debug, Clone, Copy)]
struct Position {
    offset: u64,
    next_number: u64,
    last_time: u64,
}

impl Position {
    const START: Self = Self {
        offset: FILE_HEADER as u64,
        next_number: 1,
        last_time: 0,
    };

    fn damaged(self) -> Error {
        Error::Damaged {
            offset: self.offset,
            number: self.next_number,
        }
    }
}

pub struct Log<F: DiskFile = File> {
    file: F,
    header: Header,
    end: Position,
    discarded: u64,
    unusable: bool,
    buffer: Vec<u8>,
}

impl Log {
    pub fn create(path: &Path, header: Header) -> Result<Self, Error> {
        Self::create_on(&OsDisk, path, header)
    }

    pub fn open(path: &Path, header: Header) -> Result<Self, Error> {
        Self::open_on(&OsDisk, path, header)
    }
}

impl<F: DiskFile> Log<F> {
    pub fn create_on<D: Disk<File = F>>(
        disk: &D,
        path: &Path,
        header: Header,
    ) -> Result<Self, Error> {
        Self::create_with_on(disk, path, header, &[])
    }

    pub fn create_with_on<D: Disk<File = F>>(
        disk: &D,
        path: &Path,
        header: Header,
        opening: &[Entry<'_>],
    ) -> Result<Self, Error> {
        refuse_existing(disk, path)?;
        let temporary = temporary_path(path);
        let mut file = disk.open_or_create(&temporary)?;
        if !file.try_lock()? {
            return Err(Error::Locked);
        }
        refuse_existing(disk, path)?;
        file.truncate(0)?;
        file.write_at(&header.encode(), 0)?;
        file.sync()?;
        let mut log = Self::new(file, header, Position::START, 0);
        let mut rest = opening;
        while !rest.is_empty() {
            let (batch, later) = rest.split_at(batch_length(rest));
            log.append(batch)?;
            rest = later;
        }
        disk.rename(&temporary, path)?;
        disk.sync_directory(path)?;
        Ok(log)
    }

    pub fn open_on<D: Disk<File = F>>(
        disk: &D,
        path: &Path,
        header: Header,
    ) -> Result<Self, Error> {
        let mut file = disk.open(path)?;
        if !file.try_lock()? {
            return Err(Error::Locked);
        }
        check_header(&file, header)?;
        let length = file.length()?;
        let mut end = Position::START;
        let mut last_batch = None;
        let mut buffer = Vec::new();
        while let Some(next) = read_batch(&file, header, end, length, &mut buffer)? {
            last_batch = Some(end.offset);
            end = next;
        }
        file.truncate(end.offset)?;
        if let Some(start) = last_batch {
            buffer.resize((end.offset - start) as usize, 0);
            file.read_at(&mut buffer, start)?;
            file.write_at(&buffer, start)?;
        }
        file.sync()?;
        disk.sync_directory(path)?;
        Ok(Self::new(file, header, end, length - end.offset))
    }

    fn new(file: F, header: Header, end: Position, discarded: u64) -> Self {
        Self {
            file,
            header,
            end,
            discarded,
            unusable: false,
            buffer: Vec::new(),
        }
    }

    pub fn discarded_bytes(&self) -> u64 {
        self.discarded
    }

    pub fn append(&mut self, entries: &[Entry<'_>]) -> Result<Vec<Stamp>, Error> {
        if self.unusable {
            return Err(Error::Unusable);
        }
        let count = check_sizes(entries)?;
        let next_number = self
            .end
            .next_number
            .checked_add(u64::from(count))
            .ok_or(Error::OutOfNumbers)?;

        let mut time = self.end.last_time;
        let mut stamps = Vec::with_capacity(entries.len());
        self.buffer.clear();
        self.buffer.resize(BATCH_HEADER, 0);
        for (entry, number) in entries.iter().zip(self.end.next_number..) {
            time = time.max(entry.time);
            push_entry(&mut self.buffer, time, entry.bytes);
            stamps.push(Stamp { number, time });
        }
        let body = &self.buffer[BATCH_HEADER..];
        let batch = BatchHeader {
            body_length: body.len() as u32,
            first_number: self.end.next_number,
            count,
            body_checksum: crc32fast::hash(body),
        };
        let bytes = batch.encode(self.header, self.end.offset);
        self.buffer[..BATCH_HEADER].copy_from_slice(&bytes);

        let written = self
            .file
            .write_at(&self.buffer, self.end.offset)
            .and_then(|()| self.file.sync());
        if let Err(error) = written {
            self.unusable = true;
            return Err(Error::Io(error));
        }
        self.end = Position {
            offset: self.end.offset + self.buffer.len() as u64,
            next_number,
            last_time: time,
        };
        Ok(stamps)
    }

    pub fn entries(&self) -> Entries<'_, F> {
        Entries {
            log: self,
            position: Position::START,
            next: Position::START,
            number: 0,
            body: Vec::new(),
            used: 0,
        }
    }
}

pub struct Entries<'a, F: DiskFile = File> {
    log: &'a Log<F>,
    position: Position,
    next: Position,
    number: u64,
    body: Vec<u8>,
    used: usize,
}

impl<F: DiskFile> Entries<'_, F> {
    pub fn next_entry(&mut self) -> Result<Option<Stored<'_>>, Error> {
        if self.used == self.body.len() {
            if self.next.offset == self.log.end.offset {
                return Ok(None);
            }
            self.position = self.next;
            self.used = 0;
            let read = read_batch(
                &self.log.file,
                self.log.header,
                self.position,
                self.log.end.offset,
                &mut self.body,
            )
            .and_then(|next| next.ok_or_else(|| self.position.damaged()));
            self.next = match read {
                Ok(next) => next,
                Err(error) => {
                    self.next = self.position;
                    self.body.clear();
                    return Err(error);
                }
            };
            self.number = self.position.next_number;
        }
        let (time, bytes, rest) =
            split_entry(&self.body[self.used..]).ok_or_else(|| self.position.damaged())?;
        let number = self.number;
        self.number += 1;
        self.used = self.body.len() - rest.len();
        Ok(Some(Stored {
            number,
            time,
            bytes,
        }))
    }
}

fn refuse_existing<D: Disk>(disk: &D, path: &Path) -> Result<(), Error> {
    if disk.exists(path)? {
        return Err(Error::Io(io::ErrorKind::AlreadyExists.into()));
    }
    Ok(())
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(".new");
    PathBuf::from(name)
}

fn check_header<F: DiskFile>(file: &F, expected: Header) -> Result<(), Error> {
    if file.length()? < FILE_HEADER as u64 {
        return Err(Error::NotALog);
    }
    let mut bytes = [0; FILE_HEADER];
    file.read_at(&mut bytes, 0)?;
    let (version, found) = Header::decode(&bytes).ok_or(Error::NotALog)?;
    if version != FORMAT_VERSION {
        return Err(Error::UnknownFormat(version));
    }
    if found != expected {
        return Err(Error::WrongHeader { found });
    }
    Ok(())
}

fn batch_length(entries: &[Entry<'_>]) -> usize {
    let mut size = 0;
    let fitting = entries
        .iter()
        .take_while(|entry| {
            size += ENTRY_HEADER + entry.bytes.len();
            size <= MAX_BATCH
        })
        .count();
    fitting.max(1)
}

fn check_sizes(entries: &[Entry<'_>]) -> Result<u32, Error> {
    if entries.is_empty() {
        return Err(Error::EmptyBatch);
    }
    let mut size = 0;
    for entry in entries {
        if entry.bytes.len() > MAX_ENTRY {
            return Err(Error::EntryTooLarge);
        }
        size += ENTRY_HEADER + entry.bytes.len();
        if size > MAX_BATCH {
            return Err(Error::BatchTooLarge);
        }
    }
    Ok(entries.len() as u32)
}

fn read_batch<F: DiskFile>(
    file: &F,
    header: Header,
    at: Position,
    length: u64,
    body: &mut Vec<u8>,
) -> Result<Option<Position>, Error> {
    let remaining = length - at.offset;
    if remaining < BATCH_HEADER as u64 {
        return Ok(None);
    }
    let mut bytes = [0; BATCH_HEADER];
    file.read_at(&mut bytes, at.offset)?;
    let Some(batch) = BatchHeader::decode(&bytes, header, at.offset) else {
        refuse_later_batch(file, header, at, remaining)?;
        return Ok(None);
    };
    let size = batch.body_length as usize;
    if batch.first_number != at.next_number || batch.count == 0 || size > MAX_BATCH {
        return Err(at.damaged());
    }
    let total = (BATCH_HEADER + size) as u64;
    if total > remaining {
        return Ok(None);
    }
    body.resize(size, 0);
    file.read_at(body, at.offset + BATCH_HEADER as u64)?;
    if crc32fast::hash(body) != batch.body_checksum {
        return if total < remaining {
            Err(at.damaged())
        } else {
            Ok(None)
        };
    }
    let last_time = check_body(body, batch.count, at.last_time).ok_or_else(|| at.damaged())?;
    let next_number = at
        .next_number
        .checked_add(u64::from(batch.count))
        .ok_or_else(|| at.damaged())?;
    Ok(Some(Position {
        offset: at.offset + total,
        next_number,
        last_time,
    }))
}

fn check_body(mut body: &[u8], count: u32, mut last_time: u64) -> Option<u64> {
    for _ in 0..count {
        let (time, _, rest) = split_entry(body)?;
        if time < last_time {
            return None;
        }
        last_time = time;
        body = rest;
    }
    body.is_empty().then_some(last_time)
}

fn refuse_later_batch<F: DiskFile>(
    file: &F,
    header: Header,
    at: Position,
    remaining: u64,
) -> Result<(), Error> {
    if remaining > (BATCH_HEADER + MAX_BATCH) as u64 {
        return Err(at.damaged());
    }
    let mut tail = vec![0; remaining as usize];
    file.read_at(&mut tail, at.offset)?;
    let later = tail
        .windows(BATCH_HEADER)
        .zip(at.offset..)
        .skip(1)
        .any(|(window, offset)| {
            window.starts_with(&BATCH_MAGIC)
                && BatchHeader::decode(window, header, offset)
                    .is_some_and(|batch| batch.first_number > at.next_number)
        });
    if later {
        return Err(at.damaged());
    }
    Ok(())
}
