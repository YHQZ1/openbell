use std::io;
use std::path::Path;

use crate::disk::{Disk, DiskFile, beside};
use crate::error::Error;
use crate::format::{
    BATCH_HEADER, FileHeader, Header, Layout, Mark, VERSION_ONE_FILE_HEADER, VERSION_ONE_TERM,
};
use crate::log::{
    Found, Log, Record, finish_block, messages_start, opening_start, read_file_header,
};
use crate::read::{Position, Walk, read_batch};

const COPIED_AT_ONCE: u64 = 1024 * 1024;

pub(crate) fn upgrade<D: Disk>(
    disk: &D,
    path: &Path,
    old: &D::File,
    old_header: [u8; VERSION_ONE_FILE_HEADER],
    header: Header,
    before_cut: impl FnOnce(u64) -> io::Result<()>,
) -> Result<Log<D::File>, Error> {
    if !matches!(read_file_header(&disk.open(path)?)?, Found::One(..)) {
        return Err(Error::Locked);
    }
    let old_layout = Layout::One(old_header);
    let length = old.length()?;
    let old_start = Position {
        offset: VERSION_ONE_FILE_HEADER as u64,
        next_number: 1,
        last_time: 0,
        term: VERSION_ONE_TERM,
        link: 0,
    };
    let mut old_end = old_start;
    let mut body = Vec::new();
    while let Some((next, _)) = read_batch(old, &old_layout, old_end, length, &mut body)? {
        old_end = next;
    }
    let discarded = length - old_end.offset;
    if discarded > 0 {
        before_cut(discarded)?;
    }
    keep_original(disk, path, old, length)?;

    let previous = Mark::default();
    let file_header = FileHeader {
        header,
        previous,
        opening_bytes: 0,
    }
    .encode();
    let layout = Layout::Two(file_header);
    let temporary = beside(path, ".new");
    let mut file = disk.open_or_create(&temporary)?;
    if !file.try_lock()? {
        return Err(Error::Locked);
    }
    file.truncate(0)?;
    file.write_at(&file_header, 0)?;
    let first = messages_start(opening_start(&layout), previous, 1);
    let mut end = first;
    let mut batches = Vec::new();
    let mut walk = Walk::new(old, old_layout, old_start, old_end.offset);
    let mut block = Vec::new();
    while let Some(batch) = walk.next_block()? {
        block.clear();
        block.resize(BATCH_HEADER, 0);
        block.extend_from_slice(&walk.body);
        let next = finish_block(
            &layout,
            end,
            batch.term,
            batch.count,
            walk.at.last_time,
            &mut block,
        );
        file.write_at(&block, end.offset)?;
        batches.push(Record {
            start: end,
            term: batch.term,
        });
        end = next;
    }
    file.sync()?;
    disk.rename(&temporary, path)?;
    disk.sync_directory(path)?;
    let mut log = Log::new(file, layout, previous, first, batches, end);
    log.set_discarded(discarded);
    Ok(log)
}

fn keep_original<D: Disk>(disk: &D, path: &Path, old: &D::File, length: u64) -> Result<(), Error> {
    let kept = beside(path, ".v1");
    let temporary = beside(path, ".v1.new");
    let mut copy = disk.open_or_create(&temporary)?;
    if !copy.try_lock()? {
        return Err(Error::Locked);
    }
    copy.truncate(0)?;
    let mut piece = Vec::new();
    let mut copied = 0;
    while copied < length {
        piece.resize(COPIED_AT_ONCE.min(length - copied) as usize, 0);
        old.read_at(&mut piece, copied)?;
        copy.write_at(&piece, copied)?;
        copied += piece.len() as u64;
    }
    copy.sync()?;
    disk.rename(&temporary, &kept)?;
    disk.sync_directory(&kept)?;
    Ok(())
}
