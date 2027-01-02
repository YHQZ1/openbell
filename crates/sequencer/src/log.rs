use std::fs::File;
use std::io;
use std::path::Path;

use crate::disk::{Disk, DiskFile, OsDisk, beside};
use crate::error::Error;
use crate::format::{
    BATCH_HEADER, BatchHeader, ENTRY_HEADER, FILE_HEADER, FILE_MAGIC, FileHeader, Header, Layout,
    MAX_BATCH, MAX_ENTRY, Mark, PREFIX, VERSION_ONE, VERSION_ONE_FILE_HEADER, VERSION_TWO,
    decode_version_one, field, push_entry, split_entry,
};
use crate::read::{Batches, Entries, Entry, Opening, Position, Walk, read_batch};
use crate::upgrade::upgrade;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub number: u64,
    pub time: u64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Record {
    pub(crate) start: Position,
    pub(crate) term: u64,
}

pub(crate) enum Found {
    One(Header, [u8; VERSION_ONE_FILE_HEADER]),
    Two(FileHeader),
}

pub struct Log<F: DiskFile = File> {
    file: F,
    layout: Layout,
    previous: Mark,
    first: Position,
    batches: Vec<Record>,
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
        Self::open_on(&OsDisk, path, header, |_| Ok(()))
    }
}

pub fn needs_upgrade_on<D: Disk>(disk: &D, path: &Path) -> Result<bool, Error> {
    Ok(matches!(
        read_file_header(&disk.open(path)?)?,
        Found::One(..)
    ))
}

impl<F: DiskFile> Log<F> {
    pub fn create_on<D: Disk<File = F>>(
        disk: &D,
        path: &Path,
        header: Header,
    ) -> Result<Self, Error> {
        Self::create_with_on(disk, path, header, Mark::default(), &[])
    }

    pub fn create_with_on<D: Disk<File = F>>(
        disk: &D,
        path: &Path,
        header: Header,
        previous: Mark,
        opening: &[Entry<'_>],
    ) -> Result<Self, Error> {
        Self::build(disk, path, header, previous, opening, None)
    }

    pub fn next_file_on<D: Disk<File = F>>(
        &self,
        disk: &D,
        path: &Path,
        header: Header,
        after: u64,
        opening: &[Entry<'_>],
    ) -> Result<Self, Error> {
        let carried = match after.checked_add(1) {
            Some(next) if next < self.end.next_number => {
                let index = self
                    .batches
                    .binary_search_by_key(&next, |record| record.start.next_number)
                    .map_err(|_| Error::NotABatchStart)?;
                Some(self.batches[index].start)
            }
            Some(next) if next == self.end.next_number => None,
            _ => return Err(Error::NotABatchStart),
        };
        let term = self.term_at(after).ok_or(Error::NotABatchStart)?;
        let previous = Mark {
            term,
            number: after,
        };
        let carried = carried.map(|from| Walk::new(&self.file, self.layout, from, self.end.offset));
        Self::build(disk, path, header, previous, opening, carried)
    }

    fn build<D: Disk<File = F>>(
        disk: &D,
        path: &Path,
        header: Header,
        previous: Mark,
        opening: &[Entry<'_>],
        carried: Option<Walk<'_, F>>,
    ) -> Result<Self, Error> {
        refuse_existing(disk, path)?;
        if opening.iter().any(|entry| entry.bytes.len() > MAX_ENTRY) {
            return Err(Error::EntryTooLarge);
        }
        let next_number = previous.number.checked_add(1).ok_or(Error::OutOfNumbers)?;
        let mut blocks = Vec::new();
        let mut rest = opening;
        while !rest.is_empty() {
            let (block, later) = rest.split_at(batch_length(rest));
            blocks.push(block);
            rest = later;
        }
        let bytes_of = |block: &&[Entry<'_>]| {
            let body: usize = block
                .iter()
                .map(|entry| ENTRY_HEADER + entry.bytes.len())
                .sum();
            (BATCH_HEADER + body) as u64
        };
        let file_header = FileHeader {
            header,
            previous,
            opening_bytes: blocks.iter().map(bytes_of).sum(),
        }
        .encode();
        let layout = Layout::Two(file_header);

        let temporary = beside(path, ".new");
        let mut file = disk.open_or_create(&temporary)?;
        if !file.try_lock()? {
            return Err(Error::Locked);
        }
        refuse_existing(disk, path)?;
        file.truncate(0)?;
        file.write_at(&file_header, 0)?;
        let mut at = opening_start(&layout);
        let mut buffer = Vec::new();
        for block in blocks {
            let mut time = at.last_time;
            buffer.clear();
            buffer.resize(BATCH_HEADER, 0);
            for entry in block {
                time = time.max(entry.time);
                push_entry(&mut buffer, time, entry.bytes);
            }
            let next = finish_block(&layout, at, 0, block.len() as u32, time, &mut buffer);
            file.write_at(&buffer, at.offset)?;
            at = next;
        }
        let first = messages_start(at, previous, next_number);
        let mut end = first;
        let mut batches = Vec::new();
        if let Some(mut walk) = carried {
            while let Some(batch) = walk.next_block()? {
                buffer.clear();
                buffer.resize(BATCH_HEADER, 0);
                buffer.extend_from_slice(&walk.body);
                let starts = split_entry(&walk.body).map(|(time, ..)| time);
                if starts.is_none_or(|time| time < end.last_time) {
                    return Err(Error::TimeWentBack);
                }
                let time = walk.at.last_time;
                let next = finish_block(&layout, end, batch.term, batch.count, time, &mut buffer);
                file.write_at(&buffer, end.offset)?;
                batches.push(Record {
                    start: end,
                    term: batch.term,
                });
                end = next;
            }
        }
        file.sync()?;
        disk.rename(&temporary, path)?;
        disk.sync_directory(path)?;
        Ok(Self::new(file, layout, previous, first, batches, end))
    }

    pub fn open_on<D: Disk<File = F>>(
        disk: &D,
        path: &Path,
        header: Header,
        before_cut: impl FnOnce(u64) -> io::Result<()>,
    ) -> Result<Self, Error> {
        let mut file = disk.open(path)?;
        if !file.try_lock()? {
            return Err(Error::Locked);
        }
        let found = match read_file_header(&file)? {
            Found::One(found, _) if found != header => Err(Error::WrongHeader { found }),
            Found::Two(found) if found.header != header => Err(Error::WrongHeader {
                found: found.header,
            }),
            found => Ok(found),
        }?;
        let file_header = match found {
            Found::One(_, bytes) => {
                return upgrade(disk, path, &file, bytes, header, before_cut);
            }
            Found::Two(file_header) => file_header,
        };
        let layout = Layout::Two(file_header.encode());
        let previous = file_header.previous;
        let length = file.length()?;
        let start = opening_start(&layout);
        let damaged_opening = |offset| Error::Damaged {
            offset,
            number: previous.number.saturating_add(1),
        };
        let opening_end = start
            .offset
            .checked_add(file_header.opening_bytes)
            .filter(|&end| end <= length)
            .ok_or_else(|| damaged_opening(start.offset))?;
        let mut opening = Walk::new(&file, layout, start, opening_end);
        loop {
            match opening.next_block() {
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(Error::Damaged { offset, .. }) => return Err(damaged_opening(offset)),
                Err(error) => return Err(error),
            }
        }
        let next_number = previous
            .number
            .checked_add(1)
            .ok_or_else(|| damaged_opening(start.offset))?;
        let first = messages_start(opening.at, previous, next_number);

        let mut end = first;
        let mut batches = Vec::new();
        let mut body = Vec::new();
        while let Some((next, batch)) = read_batch(&file, &layout, end, length, &mut body)? {
            if batch.term == 0 {
                return Err(end.damaged());
            }
            batches.push(Record {
                start: end,
                term: batch.term,
            });
            end = next;
        }
        let discarded = length - end.offset;
        if discarded > 0 {
            before_cut(discarded)?;
        }
        file.truncate(end.offset)?;
        if let Some(last) = batches.last() {
            let start = last.start.offset;
            body.resize((end.offset - start) as usize, 0);
            file.read_at(&mut body, start)?;
            file.write_at(&body, start)?;
        }
        file.sync()?;
        disk.sync_directory(path)?;
        let mut log = Self::new(file, layout, previous, first, batches, end);
        log.discarded = discarded;
        Ok(log)
    }

    pub(crate) fn new(
        file: F,
        layout: Layout,
        previous: Mark,
        first: Position,
        batches: Vec<Record>,
        end: Position,
    ) -> Self {
        Self {
            file,
            layout,
            previous,
            first,
            batches,
            end,
            discarded: 0,
            unusable: false,
            buffer: Vec::new(),
        }
    }

    pub(crate) fn set_discarded(&mut self, discarded: u64) {
        self.discarded = discarded;
    }

    pub fn discarded_bytes(&self) -> u64 {
        self.discarded
    }

    pub fn previous(&self) -> Mark {
        self.previous
    }

    pub fn end(&self) -> Mark {
        Mark {
            term: self.end.term,
            number: self.end.next_number - 1,
        }
    }

    pub fn term_at(&self, number: u64) -> Option<u64> {
        if number == self.previous.number {
            return Some(self.previous.term);
        }
        if number >= self.end.next_number {
            return None;
        }
        self.batch_holding(number)
            .map(|index| self.batches[index].term)
    }

    pub fn append(&mut self, term: u64, entries: &[Entry<'_>]) -> Result<Vec<Stamp>, Error> {
        let mut time = self.end.last_time;
        let stamped: Vec<Entry<'_>> = entries
            .iter()
            .map(|entry| {
                time = time.max(entry.time);
                Entry {
                    time,
                    bytes: entry.bytes,
                }
            })
            .collect();
        let first = self.end.next_number;
        self.write(term, &stamped)?;
        Ok((first..)
            .zip(stamped)
            .map(|(number, entry)| Stamp {
                number,
                time: entry.time,
            })
            .collect())
    }

    pub fn save(&mut self, number: u64, term: u64, entries: &[Entry<'_>]) -> Result<(), Error> {
        if number != self.end.next_number {
            return Err(Error::NotNext {
                next: self.end.next_number,
            });
        }
        let mut time = self.end.last_time;
        for entry in entries {
            if entry.time < time {
                return Err(Error::TimeWentBack);
            }
            time = entry.time;
        }
        self.write(term, entries)
    }

    pub fn remove_from(&mut self, number: u64) -> Result<(), Error> {
        if self.unusable {
            return Err(Error::Unusable);
        }
        if number == self.end.next_number {
            return Ok(());
        }
        let index = self
            .batches
            .binary_search_by_key(&number, |record| record.start.next_number)
            .map_err(|_| Error::NotABatchStart)?;
        let start = self.batches[index].start;
        let removed = self
            .file
            .truncate(start.offset)
            .and_then(|()| self.file.sync());
        if let Err(error) = removed {
            self.unusable = true;
            return Err(Error::Io(error));
        }
        self.batches.truncate(index);
        self.end = start;
        Ok(())
    }

    pub fn opening(&self) -> Opening<'_, F> {
        let start = opening_start(&self.layout);
        Opening::new(Walk::new(&self.file, self.layout, start, self.first.offset))
    }

    pub fn entries(&self) -> Entries<'_, F> {
        Entries::new(Walk::new(
            &self.file,
            self.layout,
            self.first,
            self.end.offset,
        ))
    }

    pub fn batches_from(&self, number: u64) -> Option<Batches<'_, F>> {
        if number <= self.previous.number {
            return None;
        }
        let start = match self.batch_holding(number) {
            Some(index) if number < self.end.next_number => self.batches[index].start,
            _ => self.end,
        };
        Some(Batches::new(Walk::new(
            &self.file,
            self.layout,
            start,
            self.end.offset,
        )))
    }

    fn batch_holding(&self, number: u64) -> Option<usize> {
        self.batches
            .partition_point(|record| record.start.next_number <= number)
            .checked_sub(1)
    }

    fn write(&mut self, term: u64, entries: &[Entry<'_>]) -> Result<(), Error> {
        if self.unusable {
            return Err(Error::Unusable);
        }
        if term == 0 || term < self.end.term {
            return Err(Error::StaleTerm { end: self.end.term });
        }
        let count = check_sizes(entries)?;
        self.end
            .next_number
            .checked_add(u64::from(count))
            .ok_or(Error::OutOfNumbers)?;
        self.buffer.clear();
        self.buffer.resize(BATCH_HEADER, 0);
        let mut time = self.end.last_time;
        for entry in entries {
            time = entry.time;
            push_entry(&mut self.buffer, entry.time, entry.bytes);
        }
        let next = finish_block(&self.layout, self.end, term, count, time, &mut self.buffer);

        let written = self
            .file
            .write_at(&self.buffer, self.end.offset)
            .and_then(|()| self.file.sync());
        if let Err(error) = written {
            self.unusable = true;
            return Err(Error::Io(error));
        }
        self.batches.push(Record {
            start: self.end,
            term,
        });
        self.end = next;
        Ok(())
    }
}

pub(crate) fn opening_start(layout: &Layout) -> Position {
    Position {
        offset: FILE_HEADER as u64,
        next_number: 0,
        last_time: 0,
        term: 0,
        link: layout.link_of_file_header(),
    }
}

pub(crate) fn messages_start(opening_end: Position, previous: Mark, next_number: u64) -> Position {
    Position {
        next_number,
        term: previous.term,
        ..opening_end
    }
}

pub(crate) fn finish_block(
    layout: &Layout,
    at: Position,
    term: u64,
    count: u32,
    last_time: u64,
    block: &mut [u8],
) -> Position {
    let body = &block[BATCH_HEADER..];
    let batch = BatchHeader {
        body_length: body.len() as u32,
        first_number: at.next_number,
        count,
        term,
        previous: at.link,
        body_checksum: crc32fast::hash(body),
    };
    let header = layout.encode(batch, at.offset);
    block[..BATCH_HEADER].copy_from_slice(&header);
    Position {
        offset: at.offset + block.len() as u64,
        next_number: at.next_number + u64::from(count),
        last_time,
        term,
        link: u32::from_be_bytes(field(&header, BATCH_HEADER - 4)),
    }
}

fn refuse_existing<D: Disk>(disk: &D, path: &Path) -> Result<(), Error> {
    if disk.exists(path)? {
        return Err(Error::Io(io::ErrorKind::AlreadyExists.into()));
    }
    Ok(())
}

pub(crate) fn read_file_header<F: DiskFile>(file: &F) -> Result<Found, Error> {
    let length = file.length()?;
    if length < PREFIX as u64 {
        return Err(Error::NotALog);
    }
    let mut prefix = [0; PREFIX];
    file.read_at(&mut prefix, 0)?;
    if field(&prefix, 0) != FILE_MAGIC {
        return Err(Error::NotALog);
    }
    let version = u16::from_be_bytes(field(&prefix, 8));
    if version == VERSION_ONE {
        if length < VERSION_ONE_FILE_HEADER as u64 {
            return Err(Error::NotALog);
        }
        let mut bytes = [0; VERSION_ONE_FILE_HEADER];
        file.read_at(&mut bytes, 0)?;
        let header = decode_version_one(&bytes).ok_or(Error::NotALog)?;
        return Ok(Found::One(header, bytes));
    }
    if length < FILE_HEADER as u64 {
        return Err(Error::NotALog);
    }
    let mut bytes = [0; FILE_HEADER];
    file.read_at(&mut bytes, 0)?;
    let (version, header) = FileHeader::decode(&bytes).ok_or(Error::NotALog)?;
    if version != VERSION_TWO {
        return Err(Error::UnknownFormat(version));
    }
    Ok(Found::Two(header))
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
