mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{HEADER, Written, append, entries_of, read, read_opening};
use openbell_sequencer::{Disk, DiskFile, Error, Log, MAX_BATCH, Mark, OsDisk};
use tempfile::TempDir;

const FILE_HEADER: usize = 46;
const BATCH_HEADER: usize = 40;
const PREVIOUS: Mark = Mark {
    term: 1,
    number: 70,
};

#[derive(Default)]
struct Unsynced;

struct UnsyncedFile(std::fs::File);

impl Disk for Unsynced {
    type File = UnsyncedFile;

    fn open(&self, path: &Path) -> std::io::Result<UnsyncedFile> {
        OsDisk.open(path).map(UnsyncedFile)
    }

    fn open_or_create(&self, path: &Path) -> std::io::Result<UnsyncedFile> {
        OsDisk.open_or_create(path).map(UnsyncedFile)
    }

    fn exists(&self, path: &Path) -> std::io::Result<bool> {
        OsDisk.exists(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        OsDisk.rename(from, to)
    }

    fn sync_directory(&self, _path: &Path) -> std::io::Result<()> {
        Ok(())
    }
}

impl DiskFile for UnsyncedFile {
    fn try_lock(&self) -> std::io::Result<bool> {
        DiskFile::try_lock(&self.0)
    }

    fn length(&self) -> std::io::Result<u64> {
        self.0.length()
    }

    fn read_at(&self, buffer: &mut [u8], offset: u64) -> std::io::Result<()> {
        DiskFile::read_at(&self.0, buffer, offset)
    }

    fn write_at(&mut self, bytes: &[u8], offset: u64) -> std::io::Result<()> {
        DiskFile::write_at(&mut self.0, bytes, offset)
    }

    fn truncate(&mut self, length: u64) -> std::io::Result<()> {
        self.0.truncate(length)
    }

    fn sync(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Sample {
    _folder: TempDir,
    path: PathBuf,
    bytes: Vec<u8>,
    ends: Vec<usize>,
    batches: Vec<Vec<Written>>,
}

impl Sample {
    fn new(batches: &[Vec<(u64, Vec<u8>)>]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("day.log");
        let opening = opening();
        let mut log =
            Log::create_with_on(&Unsynced, &path, HEADER, PREVIOUS, &entries_of(&opening)).unwrap();
        let mut ends = vec![fs::metadata(&path).unwrap().len() as usize];
        let mut written = Vec::new();
        for batch in batches {
            written.push(append(&mut log, batch).unwrap());
            ends.push(fs::metadata(&path).unwrap().len() as usize);
        }
        let bytes = fs::read(&path).unwrap();
        Self {
            _folder: folder,
            path,
            bytes,
            ends,
            batches: written,
        }
    }

    fn small() -> Self {
        Self::new(&[
            vec![(1, b"first".to_vec())],
            vec![(2, b"second".to_vec()), (3, Vec::new())],
            vec![(4, b"third".to_vec())],
        ])
    }

    fn first(&self, batches: usize) -> Vec<Written> {
        self.batches[..batches].concat()
    }

    fn assert_cut(&self, bytes: &[u8], kept: usize, what: &str) {
        fs::write(&self.path, bytes).unwrap();
        let log = open(&self.path).unwrap_or_else(|error| panic!("{what}: {error}"));
        assert_eq!(read(&log), self.first(kept), "{what}");
        assert_eq!(read_opening(&log), opening(), "{what}");
        assert_eq!(
            log.discarded_bytes(),
            (bytes.len() - self.ends[kept]) as u64,
            "{what}"
        );
        assert_eq!(
            fs::read(&self.path).unwrap(),
            self.bytes[..self.ends[kept]],
            "{what}"
        );
    }

    fn assert_refused(&self, bytes: &[u8], batch: usize, what: &str) {
        let number = PREVIOUS.number + self.first(batch).len() as u64 + 1;
        self.assert_damaged(bytes, self.ends[batch], number, what);
    }

    fn assert_damaged(&self, bytes: &[u8], at: usize, expected_number: u64, what: &str) {
        fs::write(&self.path, bytes).unwrap();
        let expected_offset = at as u64;
        match open(&self.path).err() {
            Some(Error::Damaged { offset, number }) => {
                assert_eq!(
                    (offset, number),
                    (expected_offset, expected_number),
                    "{what}"
                );
            }
            other => panic!("{what}: {other:?}"),
        }
        assert_eq!(fs::read(&self.path).unwrap(), bytes, "{what}");
    }
}

fn opening() -> Vec<(u64, Vec<u8>)> {
    vec![(1, b"opening".to_vec()), (1, b"of the day".to_vec())]
}

fn open(path: &Path) -> Result<Log<UnsyncedFile>, Error> {
    Log::open_on(&Unsynced, path, HEADER, |_| Ok(()))
}

#[test]
fn a_file_cut_at_any_byte_keeps_every_whole_batch_before_the_cut() {
    let sample = Sample::small();
    for length in 0..=sample.bytes.len() {
        let bytes = &sample.bytes[..length];
        let what = format!("cut to {length}");
        if length < FILE_HEADER {
            fs::write(&sample.path, bytes).unwrap();
            assert!(matches!(open(&sample.path), Err(Error::NotALog)), "{what}");
        } else if length < sample.ends[0] {
            sample.assert_damaged(bytes, FILE_HEADER, PREVIOUS.number + 1, &what);
        } else {
            let kept = sample.ends.iter().filter(|end| **end <= length).count() - 1;
            sample.assert_cut(bytes, kept, &what);
        }
    }
}

#[test]
fn any_flipped_bit_is_cut_only_in_the_final_batch_and_refused_before_it() {
    let sample = Sample::small();
    let last = sample.batches.len() - 1;
    for bit in 0..sample.bytes.len() * 8 {
        let mut bytes = sample.bytes.clone();
        bytes[bit / 8] ^= 1 << (bit % 8);
        let what = format!("bit {bit}");
        if bit / 8 < FILE_HEADER {
            fs::write(&sample.path, &bytes).unwrap();
            assert!(matches!(open(&sample.path), Err(Error::NotALog)), "{what}");
        } else if bit / 8 < sample.ends[0] {
            sample.assert_damaged(&bytes, FILE_HEADER, PREVIOUS.number + 1, &what);
        } else {
            let batch = sample.ends.iter().filter(|end| **end <= bit / 8).count() - 1;
            if batch == last {
                sample.assert_cut(&bytes, last, &what);
            } else {
                sample.assert_refused(&bytes, batch, &what);
            }
        }
    }
}

#[test]
fn a_damaged_length_never_hides_a_later_batch() {
    let sample = Sample::small();
    let to_the_end = (sample.bytes.len() - sample.ends[1] - BATCH_HEADER) as u32;
    for length in [0, 1, to_the_end, to_the_end + 1, MAX_BATCH as u32, u32::MAX] {
        let mut bytes = sample.bytes.clone();
        bytes[sample.ends[1] + 4..][..4].copy_from_slice(&length.to_be_bytes());
        sample.assert_refused(&bytes, 1, &format!("length {length}"));
    }
}

#[test]
fn an_intact_header_after_the_damage_is_enough_to_refuse() {
    let sample = Sample::small();
    let mut bytes = sample.bytes.clone();
    bytes[sample.ends[1]..][..BATCH_HEADER].fill(0);
    bytes[sample.ends[2] + BATCH_HEADER] ^= 1;
    sample.assert_refused(&bytes, 1, "the next batch's body is damaged too");
    sample.assert_refused(
        &bytes[..sample.ends[2] + BATCH_HEADER],
        1,
        "the next batch is only a header",
    );
}

#[test]
fn one_later_batch_right_after_a_damaged_single_message_is_enough_to_refuse() {
    let sample = Sample::new(&[vec![(1, b"first".to_vec())], vec![(2, b"second".to_vec())]]);
    let mut bytes = sample.bytes.clone();
    bytes[sample.ends[0]] ^= 1;
    sample.assert_refused(&bytes, 0, "only one later batch");
}

#[test]
fn bytes_after_a_damaged_body_mean_something_was_written_later() {
    let sample = Sample::small();
    let mut bytes = sample.bytes.clone();
    bytes[sample.ends[1] + BATCH_HEADER] ^= 1;
    bytes[sample.ends[2]..].fill(0);
    sample.assert_refused(&bytes, 1, "the next batch is all zeros");
}

#[test]
fn damage_to_every_later_header_looks_like_one_unfinished_batch() {
    let sample = Sample::small();
    let mut bytes = sample.bytes.clone();
    bytes[sample.ends[1]] ^= 1;
    bytes[sample.ends[2]] ^= 1;
    sample.assert_cut(&bytes, 1, "both headers damaged");
}

#[test]
fn a_tail_longer_than_any_batch_is_not_cut() {
    let sample = Sample::small();
    let longest = BATCH_HEADER + MAX_BATCH;
    let mut bytes = sample.bytes.clone();
    bytes.resize(sample.bytes.len() + longest, 0);
    sample.assert_cut(&bytes, 3, "as long as one batch");
    bytes.push(0);
    sample.assert_refused(&bytes, 3, "longer than one batch");
}

#[test]
fn a_copy_of_a_later_batch_inside_an_entry_is_not_a_later_batch() {
    let source = Sample::small();
    let copy = source.bytes[source.ends[2]..].to_vec();
    let sample = Sample::new(&[vec![(1, b"a".to_vec())], vec![(2, copy)]]);
    let mut bytes = sample.bytes.clone();
    bytes[sample.ends[1]] ^= 1;
    sample.assert_cut(&bytes, 1, "damaged header before the copy");
}

#[test]
fn damage_after_opening_is_reported_and_never_returned() {
    let sample = Sample::small();
    let log = open(&sample.path).unwrap();
    let mut bytes = sample.bytes.clone();
    bytes[sample.ends[1] + BATCH_HEADER + 12] ^= 1;
    fs::write(&sample.path, &bytes).unwrap();

    let mut entries = log.entries();
    assert_eq!(entries.next_entry().unwrap().unwrap().bytes, b"first");
    for _ in 0..2 {
        assert!(matches!(
            entries.next_entry(),
            Err(Error::Damaged { number: 72, .. })
        ));
    }
}

#[test]
fn an_old_header_of_the_very_batch_that_is_missing_does_not_make_it_damage() {
    let old = Sample::new(&[vec![(1, vec![1; 100])], vec![(2, b"old".to_vec())]]);
    let new = Sample::new(&[vec![(1, vec![1; 10])]]);
    let stale = old.ends[1];
    let mut bytes = new.bytes.clone();
    bytes.resize(stale, 0);
    bytes.extend_from_slice(&old.bytes[stale..]);
    new.assert_cut(&bytes, 1, "the same number, later in the file");
}
