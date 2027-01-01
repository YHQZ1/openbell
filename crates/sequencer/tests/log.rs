mod common;

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use common::{HEADER, append, read};
use openbell_sequencer::{Entry, Error, Header, Log, MAX_BATCH, MAX_ENTRY, OsDisk, Stamp};
use tempfile::TempDir;

const ENTRY_HEADER: usize = 12;

fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".new");
    name.into()
}

fn folder() -> TempDir {
    tempfile::tempdir().expect("a temporary folder")
}

fn checksum(parts: &[&[u8]]) -> [u8; 4] {
    crc32fast::hash(&parts.concat()).to_be_bytes()
}

fn file_header() -> Vec<u8> {
    let checked = [
        &b"OBELLLOG"[..],
        &[0, 1],
        &20_270_101_u32.to_be_bytes(),
        &3_u32.to_be_bytes(),
    ]
    .concat();
    [&checked[..], &checksum(&[&checked])].concat()
}

fn batch(offset: u64, first: u64, count: u32, body: &[u8], body_length: u32) -> Vec<u8> {
    let checked = [
        &b"BTCH"[..],
        &body_length.to_be_bytes(),
        &first.to_be_bytes(),
        &count.to_be_bytes(),
        &checksum(&[body]),
    ]
    .concat();
    let header = checksum(&[&file_header(), &offset.to_be_bytes(), &checked]);
    [&checked[..], &header, body].concat()
}

fn entry(time: u64, bytes: &[u8]) -> Vec<u8> {
    let length = bytes.len() as u32;
    [&time.to_be_bytes()[..], &length.to_be_bytes(), bytes].concat()
}

#[test]
fn the_file_is_laid_out_as_documented() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let mut log = Log::create(&path, HEADER).unwrap();
    append(&mut log, &[(5, b"one".to_vec()), (6, Vec::new())]).unwrap();
    append(&mut log, &[(7, b"two".to_vec())]).unwrap();

    let first = [entry(5, b"one"), entry(6, b"")].concat();
    let second = entry(7, b"two");
    let mut expected = file_header();
    expected.extend(batch(22, 1, 2, &first, first.len() as u32));
    let offset = expected.len() as u64;
    expected.extend(batch(offset, 3, 1, &second, second.len() as u32));
    assert_eq!(fs::read(&path).unwrap(), expected);
}

#[test]
fn entries_come_back_numbered_from_one_after_reopening() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let mut log = Log::create(&path, HEADER).unwrap();
    assert!(read(&log).is_empty());
    let mut written = append(&mut log, &[(10, b"a".to_vec()), (11, b"bb".to_vec())]).unwrap();
    written.extend(append(&mut log, &[(12, Vec::new())]).unwrap());
    assert_eq!(read(&log), written);
    drop(log);

    let mut log = Log::open(&path, HEADER).unwrap();
    assert_eq!(log.discarded_bytes(), 0);
    written.extend(append(&mut log, &[(13, b"c".to_vec())]).unwrap());
    let numbers: Vec<u64> = written.iter().map(|entry| entry.0).collect();
    assert_eq!(numbers, [1, 2, 3, 4]);
    assert_eq!(read(&log), written);
}

#[test]
fn times_never_go_backwards_even_after_reopening() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let mut log = Log::create(&path, HEADER).unwrap();
    let stamps = log
        .append(&[100, 90, 101].map(|time| Entry { time, bytes: b"x" }))
        .unwrap();
    let times: Vec<u64> = stamps.iter().map(|stamp| stamp.time).collect();
    assert_eq!(times, [100, 100, 101]);
    drop(log);

    let mut log = Log::open(&path, HEADER).unwrap();
    let stamps = log
        .append(&[Entry {
            time: 7,
            bytes: b"y",
        }])
        .unwrap();
    assert_eq!(
        stamps,
        [Stamp {
            number: 4,
            time: 101
        }]
    );
    let stored: Vec<u64> = read(&log).iter().map(|entry| entry.1).collect();
    assert_eq!(stored, [100, 100, 101, 101]);
}

#[test]
fn another_trading_day_or_rules_version_is_refused_and_left_alone() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let mut log = Log::create(&path, HEADER).unwrap();
    append(&mut log, &[(1, b"a".to_vec())]).unwrap();
    drop(log);
    let mut bytes = fs::read(&path).unwrap();
    bytes.extend_from_slice(b"unfinished");
    fs::write(&path, &bytes).unwrap();

    for other in [
        Header {
            trading_day: 20_270_102,
            ..HEADER
        },
        Header {
            rules_version: 4,
            ..HEADER
        },
    ] {
        let error = Log::open(&path, other).err().unwrap();
        assert!(matches!(error, Error::WrongHeader { found } if found == HEADER));
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn files_that_are_not_logs_are_refused_and_left_alone() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let mut newer = file_header()[..18].to_vec();
    newer[9] = 2;
    let trailer = checksum(&[&newer]);
    newer.extend(trailer);
    let mut other_magic = file_header()[..18].to_vec();
    other_magic[0] = b'X';
    let trailer = checksum(&[&other_magic]);
    other_magic.extend(trailer);

    for bytes in [Vec::new(), b"hello".to_vec(), vec![0; 100], other_magic] {
        fs::write(&path, &bytes).unwrap();
        let error = Log::open(&path, HEADER).err().unwrap();
        assert!(matches!(error, Error::NotALog));
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    fs::write(&path, &newer).unwrap();
    let error = Log::open(&path, HEADER).err().unwrap();
    assert!(matches!(error, Error::UnknownFormat(2)));
    assert_eq!(fs::read(&path).unwrap(), newer);
}

#[test]
fn a_missing_log_is_not_created_by_opening_it() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let error = Log::open(&path, HEADER).err().unwrap();
    assert!(matches!(error, Error::Io(error) if error.kind() == ErrorKind::NotFound));
    assert!(!path.exists());
}

#[test]
fn creating_never_replaces_a_log() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let mut log = Log::create(&path, HEADER).unwrap();
    append(&mut log, &[(1, b"kept".to_vec())]).unwrap();
    let exists = |result: Result<Log, Error>| matches!(result, Err(Error::Io(error)) if error.kind() == ErrorKind::AlreadyExists);
    assert!(exists(Log::create(&path, HEADER)));
    drop(log);
    let bytes = fs::read(&path).unwrap();
    assert!(exists(Log::create(&path, HEADER)));
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn what_an_unfinished_creation_left_behind_is_replaced() {
    let folder = folder();
    let path = folder.path().join("day.log");
    fs::write(temporary_path(&path), vec![9; 500]).unwrap();
    drop(Log::create(&path, HEADER).unwrap());
    assert_eq!(fs::read(&path).unwrap(), file_header());
    assert!(!temporary_path(&path).exists());
}

#[test]
fn only_one_handle_can_have_a_log_open() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let log = Log::create(&path, HEADER).unwrap();
    assert!(matches!(Log::open(&path, HEADER), Err(Error::Locked)));
    drop(log);
    let log = Log::open(&path, HEADER).unwrap();
    assert!(matches!(Log::open(&path, HEADER), Err(Error::Locked)));
    drop(log);
    Log::open(&path, HEADER).unwrap();
}

#[test]
fn entry_and_batch_limits_are_exact() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let mut log = Log::create(&path, HEADER).unwrap();
    let largest = vec![1; MAX_ENTRY];
    let too_large = vec![1; MAX_ENTRY + 1];
    assert!(matches!(
        log.append(&[Entry {
            time: 1,
            bytes: &too_large
        }]),
        Err(Error::EntryTooLarge)
    ));
    assert!(matches!(log.append(&[]), Err(Error::EmptyBatch)));

    let whole = MAX_BATCH / (MAX_ENTRY + ENTRY_HEADER);
    let rest = MAX_BATCH - whole * (MAX_ENTRY + ENTRY_HEADER) - ENTRY_HEADER;
    let mut batch = vec![
        Entry {
            time: 1,
            bytes: &largest
        };
        whole
    ];
    batch.push(Entry {
        time: 1,
        bytes: &largest[..rest + 1],
    });
    assert!(matches!(log.append(&batch), Err(Error::BatchTooLarge)));
    batch[whole].bytes = &largest[..rest];
    assert_eq!(log.append(&batch).unwrap().len(), whole + 1);
    assert_eq!(
        fs::metadata(&path).unwrap().len(),
        (22 + 28 + MAX_BATCH) as u64
    );
    drop(log);
    let log = Log::open(&path, HEADER).unwrap();
    assert_eq!(log.discarded_bytes(), 0);
    assert_eq!(read(&log).len(), whole + 1);
}

#[test]
fn an_intact_batch_that_breaks_the_rules_is_damage() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let good = entry(5, b"a");
    let length = good.len() as u32;
    let first = batch(22, 1, 1, &good, length);
    let next = 22 + first.len() as u64;
    let huge = vec![0; MAX_ENTRY + 1];
    let huge = entry(6, &huge);
    let cases = [
        batch(next, 5, 1, &entry(6, b"b"), 13),
        batch(next, 1, 1, &entry(6, b"b"), 13),
        batch(next, 2, 0, b"", 0),
        batch(next, 2, 2, &entry(6, b"b"), 13),
        batch(next, 2, 1, &[entry(6, b"b"), entry(6, b"c")].concat(), 26),
        batch(next, 2, 1, &entry(4, b"b"), 13),
        batch(next, 2, 1, &huge, huge.len() as u32),
        batch(next, 2, 1, b"", MAX_BATCH as u32 + 1),
        batch(next, 2, 1, b"", u32::MAX),
    ];
    for bad in cases {
        let bytes = [file_header(), first.clone(), bad].concat();
        fs::write(&path, &bytes).unwrap();
        let error = Log::open(&path, HEADER).err().unwrap();
        assert!(
            matches!(error, Error::Damaged { offset, number: 2 } if offset == next),
            "{error}"
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn a_log_can_be_created_with_an_opening_longer_than_one_batch() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let opening: Vec<Vec<u8>> = (0..200_u8).map(|byte| vec![byte; MAX_ENTRY]).collect();
    let entries: Vec<Entry<'_>> = opening
        .iter()
        .map(|bytes| Entry { time: 7, bytes })
        .collect();
    assert!(opening.len() * MAX_ENTRY > 2 * MAX_BATCH);

    let mut log = Log::create_with_on(&OsDisk, &path, HEADER, &entries).unwrap();
    let after = log
        .append(&[Entry {
            time: 1,
            bytes: b"x",
        }])
        .unwrap();
    assert_eq!(
        after,
        [Stamp {
            number: 201,
            time: 7
        }]
    );
    drop(log);

    let found = read(&Log::open(&path, HEADER).unwrap());
    assert_eq!(found.len(), 201);
    for ((number, (found_number, time, bytes)), given) in (1..).zip(&found).zip(&opening) {
        assert_eq!((*found_number, *time), (number, 7));
        assert_eq!(bytes, given);
    }
}

#[test]
fn an_opening_that_cannot_be_written_creates_no_log() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let too_long = vec![0; MAX_ENTRY + 1];
    let entries = [
        Entry {
            time: 1,
            bytes: b"a",
        },
        Entry {
            time: 1,
            bytes: &too_long,
        },
    ];
    let error = Log::create_with_on(&OsDisk, &path, HEADER, &entries)
        .err()
        .unwrap();
    assert!(matches!(error, Error::EntryTooLarge));
    assert!(!path.exists());
}
