use std::fs::File;

use crate::disk::DiskFile;
use crate::error::Error;
use crate::format::{BATCH_MAGIC, BatchHeader, Layout, MAX_BATCH, split_entry};

#[derive(Debug, Clone, Copy)]
pub(crate) struct Position {
    pub(crate) offset: u64,
    pub(crate) next_number: u64,
    pub(crate) last_time: u64,
    pub(crate) term: u64,
    pub(crate) link: u32,
}

impl Position {
    pub(crate) fn damaged(self) -> Error {
        Error::Damaged {
            offset: self.offset,
            number: self.next_number,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub time: u64,
    pub bytes: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stored<'a> {
    pub number: u64,
    pub time: u64,
    pub bytes: &'a [u8],
}

#[derive(Debug, Clone, Copy)]
pub struct Batch<'a> {
    pub number: u64,
    pub term: u64,
    body: &'a [u8],
}

impl<'a> Batch<'a> {
    pub fn entries(&self) -> impl Iterator<Item = Entry<'a>> + use<'a> {
        let mut rest = self.body;
        std::iter::from_fn(move || {
            let (time, bytes, later) = split_entry(rest)?;
            rest = later;
            Some(Entry { time, bytes })
        })
    }
}

pub(crate) struct Walk<'a, F> {
    file: &'a F,
    layout: Layout,
    pub(crate) at: Position,
    stop: u64,
    pub(crate) body: Vec<u8>,
}

impl<'a, F: DiskFile> Walk<'a, F> {
    pub(crate) fn new(file: &'a F, layout: Layout, at: Position, stop: u64) -> Self {
        Self {
            file,
            layout,
            at,
            stop,
            body: Vec::new(),
        }
    }

    pub(crate) fn next_block(&mut self) -> Result<Option<BatchHeader>, Error> {
        if self.at.offset == self.stop {
            return Ok(None);
        }
        let read = read_batch(self.file, &self.layout, self.at, self.stop, &mut self.body)
            .and_then(|found| found.ok_or_else(|| self.at.damaged()));
        match read {
            Ok((next, batch)) => {
                self.at = next;
                Ok(Some(batch))
            }
            Err(error) => {
                self.body.clear();
                Err(error)
            }
        }
    }
}

pub struct Batches<'a, F: DiskFile = File> {
    walk: Walk<'a, F>,
}

impl<'a, F: DiskFile> Batches<'a, F> {
    pub(crate) fn new(walk: Walk<'a, F>) -> Self {
        Self { walk }
    }

    pub fn next_batch(&mut self) -> Result<Option<Batch<'_>>, Error> {
        Ok(self.walk.next_block()?.map(|batch| Batch {
            number: batch.first_number,
            term: batch.term,
            body: &self.walk.body,
        }))
    }
}

pub struct Entries<'a, F: DiskFile = File> {
    walk: Walk<'a, F>,
    number: u64,
    used: usize,
}

impl<'a, F: DiskFile> Entries<'a, F> {
    pub(crate) fn new(walk: Walk<'a, F>) -> Self {
        Self {
            walk,
            number: 0,
            used: 0,
        }
    }

    pub fn next_entry(&mut self) -> Result<Option<Stored<'_>>, Error> {
        if self.used == self.walk.body.len() {
            self.used = 0;
            match self.walk.next_block()? {
                Some(batch) => self.number = batch.first_number,
                None => {
                    self.used = self.walk.body.len();
                    return Ok(None);
                }
            }
        }
        let (time, bytes, rest) =
            split_entry(&self.walk.body[self.used..]).ok_or_else(|| self.walk.at.damaged())?;
        let number = self.number;
        self.number += 1;
        self.used = self.walk.body.len() - rest.len();
        Ok(Some(Stored {
            number,
            time,
            bytes,
        }))
    }
}

pub struct Opening<'a, F: DiskFile = File> {
    entries: Entries<'a, F>,
}

impl<'a, F: DiskFile> Opening<'a, F> {
    pub(crate) fn new(walk: Walk<'a, F>) -> Self {
        Self {
            entries: Entries::new(walk),
        }
    }

    pub fn next_entry(&mut self) -> Result<Option<Entry<'_>>, Error> {
        Ok(self.entries.next_entry()?.map(|stored| Entry {
            time: stored.time,
            bytes: stored.bytes,
        }))
    }
}

pub(crate) fn read_batch<F: DiskFile>(
    file: &F,
    layout: &Layout,
    at: Position,
    length: u64,
    body: &mut Vec<u8>,
) -> Result<Option<(Position, BatchHeader)>, Error> {
    let header = layout.batch_header();
    let remaining = length - at.offset;
    if remaining < header as u64 {
        return Ok(None);
    }
    let mut bytes = vec![0; header];
    file.read_at(&mut bytes, at.offset)?;
    let decoded = layout
        .decode(&bytes, at.offset)
        .filter(|&(batch, _)| layout.follows(batch, at.link));
    let Some((batch, link)) = decoded else {
        refuse_later_batch(file, layout, at, remaining)?;
        return Ok(None);
    };
    let size = batch.body_length as usize;
    if batch.first_number != at.next_number
        || batch.count == 0
        || size > MAX_BATCH
        || batch.term < at.term
    {
        return Err(at.damaged());
    }
    let total = (header + size) as u64;
    if total > remaining {
        return Ok(None);
    }
    body.resize(size, 0);
    file.read_at(body, at.offset + header as u64)?;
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
    let next = Position {
        offset: at.offset + total,
        next_number,
        last_time,
        term: batch.term,
        link,
    };
    Ok(Some((next, batch)))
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
    layout: &Layout,
    at: Position,
    remaining: u64,
) -> Result<(), Error> {
    let header = layout.batch_header();
    if remaining > (header + MAX_BATCH) as u64 {
        return Err(at.damaged());
    }
    let mut tail = vec![0; remaining as usize];
    file.read_at(&mut tail, at.offset)?;
    let later = tail
        .windows(header)
        .zip(at.offset..)
        .skip(1)
        .any(|(window, offset)| {
            window.starts_with(&BATCH_MAGIC)
                && layout
                    .decode(window, offset)
                    .is_some_and(|(batch, _)| batch.first_number > at.next_number)
        });
    if later {
        return Err(at.damaged());
    }
    Ok(())
}
