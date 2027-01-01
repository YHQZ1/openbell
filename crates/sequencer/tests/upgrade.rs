mod bytes;
mod common;

use std::cell::Cell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use bytes::one_log;
use common::{HEADER, Written, append, read, read_opening};
use openbell_sequencer::{Disk, Error, Header, Log, Mark, OsDisk};
use tempfile::TempDir;

const ONE_FILE_HEADER: usize = 22;
const ONE_BATCH_HEADER: usize = 28;

fn batches() -> Vec<Vec<(u64, Vec<u8>)>> {
    vec![
        vec![(5, b"setup".to_vec()), (5, b"more".to_vec())],
        vec![(8, b"order".to_vec())],
        vec![(9, Vec::new()), (12, b"last".to_vec())],
    ]
}

fn one_log_of(batches: &[Vec<(u64, Vec<u8>)>]) -> Vec<u8> {
    one_log(HEADER.trading_day, HEADER.rules_version, batches)
}

fn written(count: usize) -> Vec<Written> {
    (1..)
        .zip(batches()[..count].concat())
        .map(|(number, (time, bytes))| (number, time, bytes))
        .collect()
}

struct Home {
    folder: TempDir,
}

impl Home {
    fn with(bytes: &[u8]) -> Self {
        let home = Self {
            folder: tempfile::tempdir().expect("a temporary folder"),
        };
        fs::write(home.path(), bytes).unwrap();
        home
    }

    fn path(&self) -> PathBuf {
        self.folder.path().join("day.log")
    }

    fn kept(&self) -> PathBuf {
        self.folder.path().join("day.log.v1")
    }

    fn assert_upgraded(&self, original: &[u8], batch_count: usize) {
        let expected = written(batch_count);
        let log = Log::open(&self.path(), HEADER).unwrap();
        assert_eq!(read(&log), expected);
        assert!(read_opening(&log).is_empty());
        assert_eq!(log.previous(), Mark::default());
        assert_eq!(
            log.end(),
            Mark {
                term: u64::from(batch_count > 0),
                number: expected.len() as u64
            }
        );
        assert_eq!(fs::read(self.kept()).unwrap(), original);
        assert_eq!(fs::read(self.path()).unwrap()[8..10], [0, 2]);
    }

    fn assert_refused(&self, original: &[u8], what: &str) -> Error {
        let error = Log::open(&self.path(), HEADER).err().unwrap();
        assert_eq!(fs::read(self.path()).unwrap(), original, "{what}");
        assert!(!self.kept().exists(), "{what}");
        error
    }
}

#[test]
fn a_version_one_log_becomes_version_two_and_the_original_is_kept() {
    let original = one_log_of(&batches());
    let home = Home::with(&original);
    let mut log = Log::open(&home.path(), HEADER).unwrap();
    assert_eq!(log.discarded_bytes(), 0);
    assert_eq!(read(&log), written(3));
    assert_eq!(
        log.batches_from(3)
            .unwrap()
            .next_batch()
            .unwrap()
            .unwrap()
            .number,
        3
    );
    let added = append(&mut log, &[(13, b"after".to_vec())]).unwrap();
    assert_eq!(added, [(6, 13, b"after".to_vec())]);
    assert!(matches!(
        Log::open(&home.path(), HEADER),
        Err(Error::Locked)
    ));
    log.remove_from(6).unwrap();
    drop(log);
    home.assert_upgraded(&original, 3);
}

#[test]
fn a_version_one_log_longer_than_one_piece_of_copying_is_kept_whole() {
    let long: Vec<Vec<(u64, Vec<u8>)>> = (0..60_u8)
        .map(|number| vec![(u64::from(number), vec![number; 60_000])])
        .collect();
    let original = one_log_of(&long);
    assert!(original.len() > 3 * 1024 * 1024);
    let home = Home::with(&original);
    let log = Log::open(&home.path(), HEADER).unwrap();
    assert_eq!(read(&log).len(), 60);
    assert_eq!(fs::read(home.kept()).unwrap(), original);
}

#[test]
fn a_version_one_log_cut_at_any_byte_keeps_every_whole_batch() {
    let whole = one_log_of(&batches());
    let ends: Vec<usize> = (0..=3)
        .map(|count| one_log_of(&batches()[..count]).len())
        .collect();
    for length in 0..=whole.len() {
        let original = &whole[..length];
        let home = Home::with(original);
        if length < ONE_FILE_HEADER {
            assert!(matches!(
                home.assert_refused(original, "header"),
                Error::NotALog
            ));
            continue;
        }
        let kept = ends.iter().filter(|end| **end <= length).count() - 1;
        let log = Log::open(&home.path(), HEADER).unwrap();
        assert_eq!(log.discarded_bytes(), (length - ends[kept]) as u64);
        assert_eq!(read(&log), written(kept), "cut to {length}");
        drop(log);
        home.assert_upgraded(original, kept);
    }
}

#[test]
fn a_damaged_version_one_log_is_refused_untouched_or_cut_only_at_its_end() {
    let whole = one_log_of(&batches());
    let last = one_log_of(&batches()[..2]).len();
    for bit in 0..whole.len() * 8 {
        let mut bytes = whole.clone();
        bytes[bit / 8] ^= 1 << (bit % 8);
        let home = Home::with(&bytes);
        let what = format!("bit {bit}");
        if bit / 8 < ONE_FILE_HEADER {
            assert!(matches!(home.assert_refused(&bytes, &what), Error::NotALog));
        } else if bit / 8 < last {
            assert!(matches!(
                home.assert_refused(&bytes, &what),
                Error::Damaged { .. }
            ));
        } else {
            drop(Log::open(&home.path(), HEADER).unwrap());
            home.assert_upgraded(&bytes, 2);
        }
    }
}

#[test]
fn a_version_one_log_of_another_day_is_refused_untouched() {
    let original = one_log_of(&batches());
    let home = Home::with(&original);
    let other = Header {
        trading_day: 20_270_102,
        ..HEADER
    };
    let error = Log::open(&home.path(), other).err().unwrap();
    assert!(matches!(error, Error::WrongHeader { found } if found == HEADER));
    assert_eq!(fs::read(home.path()).unwrap(), original);
    assert!(!home.kept().exists());
}

#[test]
fn a_cut_of_a_version_one_log_is_heard_of_before_anything_is_done() {
    let original = [&one_log_of(&batches())[..], &[7; ONE_BATCH_HEADER]].concat();
    let home = Home::with(&original);
    let refused = Log::open_on(&OsDisk, &home.path(), HEADER, |bytes| {
        assert_eq!(bytes, ONE_BATCH_HEADER as u64);
        Err(io::Error::other("cannot save unsure"))
    });
    assert!(matches!(refused, Err(Error::Io(_))));
    assert_eq!(fs::read(home.path()).unwrap(), original);
    assert!(!home.kept().exists());
}

struct Overtaken {
    old: PathBuf,
    first: Cell<bool>,
}

impl Disk for Overtaken {
    type File = fs::File;

    fn open(&self, path: &Path) -> io::Result<fs::File> {
        if self.first.replace(false) {
            OsDisk.open(&self.old)
        } else {
            OsDisk.open(path)
        }
    }

    fn open_or_create(&self, path: &Path) -> io::Result<fs::File> {
        OsDisk.open_or_create(path)
    }

    fn exists(&self, path: &Path) -> io::Result<bool> {
        OsDisk.exists(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        OsDisk.rename(from, to)
    }

    fn sync_directory(&self, path: &Path) -> io::Result<()> {
        OsDisk.sync_directory(path)
    }
}

#[test]
fn a_second_program_that_opened_the_old_file_cannot_replace_the_new_one() {
    let original = one_log_of(&batches());
    let home = Home::with(&original);
    let old = home.folder.path().join("old");
    fs::write(&old, &original).unwrap();
    let mut log = Log::open(&home.path(), HEADER).unwrap();
    append(&mut log, &[(13, b"after".to_vec())]).unwrap();
    drop(log);
    let upgraded = fs::read(home.path()).unwrap();

    let late = Overtaken {
        old,
        first: Cell::new(true),
    };
    let opened = Log::open_on(&late, &home.path(), HEADER, |_| Ok(()));
    assert!(matches!(opened, Err(Error::Locked)));
    assert_eq!(fs::read(home.path()).unwrap(), upgraded);
}

#[test]
fn what_an_interrupted_upgrade_left_behind_is_replaced_whole() {
    let original = one_log_of(&batches());
    let home = Home::with(&original);
    let temporary = home.folder.path().join("day.log.new");
    fs::write(home.kept(), vec![9; 5_000]).unwrap();
    fs::write(temporary, vec![9; 5_000]).unwrap();
    let log = Log::open(&home.path(), HEADER).unwrap();
    assert_eq!(log.discarded_bytes(), 0);
    drop(log);
    home.assert_upgraded(&original, 3);
}
