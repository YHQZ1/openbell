mod common;

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use common::{HEADER, append, read, read_opening};
use openbell_sequencer::{Entry, Error, Header, Log, MAX_BATCH, MAX_ENTRY, Mark, OsDisk, Stamp};
use tempfile::TempDir;

const ENTRY_HEADER: usize = 12;
const FILE_HEADER: usize = 46;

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

fn sealed(checked: Vec<u8>) -> Vec<u8> {
    let trailer = checksum(&[&checked]);
    [&checked[..], &trailer].concat()
}

fn entry(time: u64, bytes: &[u8]) -> Vec<u8> {
    let length = bytes.len() as u32;
    [&time.to_be_bytes()[..], &length.to_be_bytes(), bytes].concat()
}

fn file_header_for(previous_term: u64, previous_number: u64, opening_bytes: u64) -> Vec<u8> {
    sealed(
        [
            &b"OBELLLOG"[..],
            &[0, 2],
            &20_270_101_u32.to_be_bytes(),
            &3_u32.to_be_bytes(),
            &previous_term.to_be_bytes(),
            &previous_number.to_be_bytes(),
            &opening_bytes.to_be_bytes(),
        ]
        .concat(),
    )
}

fn file_header() -> Vec<u8> {
    file_header_for(0, 0, 0)
}

struct Block<'a> {
    first: u64,
    count: u32,
    term: u64,
    body: &'a [u8],
    body_length: u32,
}

impl<'a> Block<'a> {
    fn new(first: u64, count: u32, term: u64, body: &'a [u8]) -> Self {
        Self {
            first,
            count,
            term,
            body,
            body_length: body.len() as u32,
        }
    }

    fn after(&self, file: &[u8], file_header: usize) -> Vec<u8> {
        let mut link = checksum(&[&file[..file_header]]);
        let mut at = file_header;
        while at < file.len() {
            link.copy_from_slice(&file[at + 36..at + 40]);
            let length = u32::from_be_bytes(file[at + 4..at + 8].try_into().unwrap());
            at += 40 + length as usize;
        }
        let checked = [
            &b"BTCH"[..],
            &self.body_length.to_be_bytes(),
            &self.first.to_be_bytes(),
            &self.count.to_be_bytes(),
            &self.term.to_be_bytes(),
            &link,
            &checksum(&[self.body]),
        ]
        .concat();
        let offset = (file.len() as u64).to_be_bytes();
        let header = checksum(&[&file[..file_header], &offset, &checked]);
        [&checked[..], &header, self.body].concat()
    }

    fn append_to(&self, file: &mut Vec<u8>) {
        let block = self.after(file, FILE_HEADER);
        file.extend(block);
    }
}

#[test]
fn the_file_is_laid_out_as_documented() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let previous = Mark {
        term: 7,
        number: 90,
    };
    let opening = [
        Entry {
            time: 3,
            bytes: b"open",
        },
        Entry {
            time: 4,
            bytes: b"",
        },
    ];
    let mut log = Log::create_with_on(&OsDisk, &path, HEADER, previous, &opening).unwrap();
    log.append(
        8,
        &[(5, &b"one"[..]), (6, b"")].map(|(time, bytes)| Entry { time, bytes }),
    )
    .unwrap();
    log.append(
        9,
        &[Entry {
            time: 7,
            bytes: b"two",
        }],
    )
    .unwrap();

    let opened = [entry(3, b"open"), entry(4, b"")].concat();
    let first = [entry(5, b"one"), entry(6, b"")].concat();
    let second = entry(7, b"two");
    let mut expected = file_header_for(7, 90, 40 + opened.len() as u64);
    Block::new(0, 2, 0, &opened).append_to(&mut expected);
    Block::new(91, 2, 8, &first).append_to(&mut expected);
    Block::new(93, 1, 9, &second).append_to(&mut expected);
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
        .append(1, &[100, 90, 101].map(|time| Entry { time, bytes: b"x" }))
        .unwrap();
    let times: Vec<u64> = stamps.iter().map(|stamp| stamp.time).collect();
    assert_eq!(times, [100, 100, 101]);
    drop(log);

    let mut log = Log::open(&path, HEADER).unwrap();
    let stamps = log
        .append(
            1,
            &[Entry {
                time: 7,
                bytes: b"y",
            }],
        )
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
    let mut newer = file_header()[..42].to_vec();
    newer[9] = 3;
    let newer = sealed(newer);
    let mut other_magic = file_header()[..42].to_vec();
    other_magic[0] = b'X';
    let other_magic = sealed(other_magic);

    for bytes in [Vec::new(), b"hello".to_vec(), vec![0; 100], other_magic] {
        fs::write(&path, &bytes).unwrap();
        let error = Log::open(&path, HEADER).err().unwrap();
        assert!(matches!(error, Error::NotALog));
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    fs::write(&path, &newer).unwrap();
    let error = Log::open(&path, HEADER).err().unwrap();
    assert!(matches!(error, Error::UnknownFormat(3)));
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
        log.append(
            1,
            &[Entry {
                time: 1,
                bytes: &too_large
            }]
        ),
        Err(Error::EntryTooLarge)
    ));
    assert!(matches!(log.append(1, &[]), Err(Error::EmptyBatch)));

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
    assert!(matches!(log.append(1, &batch), Err(Error::BatchTooLarge)));
    batch[whole].bytes = &largest[..rest];
    assert_eq!(log.append(1, &batch).unwrap().len(), whole + 1);
    assert_eq!(
        fs::metadata(&path).unwrap().len(),
        (FILE_HEADER + 40 + MAX_BATCH) as u64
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
    let mut first = file_header();
    Block::new(1, 1, 4, &good).append_to(&mut first);
    let next = first.len() as u64;
    let huge = vec![0; MAX_ENTRY + 1];
    let huge = entry(6, &huge);
    let one = entry(6, b"b");
    let two = [entry(6, b"b"), entry(6, b"c")].concat();
    let earlier = entry(4, b"b");
    let claiming = |body_length| Block {
        body_length,
        ..Block::new(2, 1, 4, b"")
    };
    let cases = [
        Block::new(5, 1, 4, &one),
        Block::new(1, 1, 4, &one),
        Block::new(2, 0, 4, b""),
        Block::new(2, 2, 4, &one),
        Block::new(2, 1, 4, &two),
        Block::new(2, 1, 4, &earlier),
        Block::new(2, 1, 3, &one),
        Block::new(2, 1, 0, &one),
        Block::new(2, 1, 4, &huge),
        claiming(MAX_BATCH as u32 + 1),
        claiming(u32::MAX),
    ];
    for bad in cases {
        let mut bytes = first.clone();
        bad.append_to(&mut bytes);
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
fn a_first_batch_with_no_term_is_damage() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let mut bytes = file_header();
    Block::new(1, 1, 0, &entry(5, b"a")).append_to(&mut bytes);
    fs::write(&path, &bytes).unwrap();
    assert!(matches!(
        Log::open(&path, HEADER),
        Err(Error::Damaged { number: 1, .. })
    ));
}

#[test]
fn a_batch_left_over_from_before_a_removal_is_not_taken_back() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let mut log = Log::create(&path, HEADER).unwrap();
    append(&mut log, &[(1, b"kept".to_vec())]).unwrap();
    append(&mut log, &[(2, b"removed".to_vec())]).unwrap();
    append(&mut log, &[(3, b"stale!!".to_vec())]).unwrap();
    let old = fs::read(&path).unwrap();
    let stale = old.len() - (40 + 12 + 7);
    log.remove_from(2).unwrap();
    log.append(
        2,
        &[Entry {
            time: 4,
            bytes: b"written",
        }],
    )
    .unwrap();
    drop(log);
    let mut bytes = fs::read(&path).unwrap();
    assert_eq!(bytes.len(), stale);
    bytes.extend_from_slice(&old[stale..]);
    fs::write(&path, &bytes).unwrap();

    let log = Log::open(&path, HEADER).unwrap();
    assert_eq!(log.end(), Mark { term: 2, number: 2 });
    assert_eq!(log.discarded_bytes(), (old.len() - stale) as u64);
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

    let mut log = Log::create_with_on(&OsDisk, &path, HEADER, Mark::default(), &entries).unwrap();
    let after = log
        .append(
            1,
            &[Entry {
                time: 1,
                bytes: b"x",
            }],
        )
        .unwrap();
    assert_eq!(after, [Stamp { number: 1, time: 7 }]);
    drop(log);

    let log = Log::open(&path, HEADER).unwrap();
    assert_eq!(read(&log), [(1, 7, b"x".to_vec())]);
    let found = read_opening(&log);
    assert_eq!(found.len(), 200);
    for ((time, bytes), given) in found.iter().zip(&opening) {
        assert_eq!(*time, 7);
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
    let error = Log::create_with_on(&OsDisk, &path, HEADER, Mark::default(), &entries)
        .err()
        .unwrap();
    assert!(matches!(error, Error::EntryTooLarge));
    assert!(!path.exists());
}

type Saved = (u64, u64, Vec<(u64, Vec<u8>)>);

fn batches(log: &Log, from: u64) -> Vec<Saved> {
    let mut batches = log.batches_from(from).unwrap();
    let mut all = Vec::new();
    while let Some(batch) = batches.next_batch().unwrap() {
        let entries = batch
            .entries()
            .map(|entry| (entry.time, entry.bytes.to_vec()))
            .collect();
        all.push((batch.number, batch.term, entries));
    }
    all
}

fn three_terms(path: &Path) -> Log {
    let previous = Mark {
        term: 2,
        number: 10,
    };
    let opening = [Entry {
        time: 50,
        bytes: b"opening",
    }];
    let mut log = Log::create_with_on(&OsDisk, path, HEADER, previous, &opening).unwrap();
    for (term, time) in [(2, 60), (4, 70), (4, 80)] {
        let entries = [Entry { time, bytes: b"x" }; 2];
        log.append(term, &entries).unwrap();
    }
    log
}

#[test]
fn a_new_file_carries_on_from_the_mark_before_it_and_the_opening_has_no_numbers() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let previous = Mark {
        term: 3,
        number: 41,
    };
    let opening = [Entry {
        time: 9,
        bytes: b"o",
    }];
    let log = Log::create_with_on(&OsDisk, &path, HEADER, previous, &opening).unwrap();
    assert_eq!((log.previous(), log.end()), (previous, previous));
    drop(log);

    let mut log = Log::open(&path, HEADER).unwrap();
    assert_eq!((log.previous(), log.end()), (previous, previous));
    assert_eq!(read_opening(&log), [(9, b"o".to_vec())]);
    let stamps = log
        .append(
            3,
            &[Entry {
                time: 1,
                bytes: b"m",
            }],
        )
        .unwrap();
    assert_eq!(
        stamps,
        [Stamp {
            number: 42,
            time: 9
        }]
    );
    assert_eq!(read(&log), [(42, 9, b"m".to_vec())]);
}

#[test]
fn the_last_mark_and_the_term_of_any_number_in_the_file_are_known() {
    let folder = folder();
    let log = three_terms(&folder.path().join("day.log"));
    assert_eq!(
        log.end(),
        Mark {
            term: 4,
            number: 16
        }
    );
    let terms: Vec<Option<u64>> = (9..=17).map(|number| log.term_at(number)).collect();
    let expected = [
        None,
        Some(2),
        Some(2),
        Some(2),
        Some(4),
        Some(4),
        Some(4),
        Some(4),
        None,
    ];
    assert_eq!(terms, expected);
}

#[test]
fn batches_are_given_whole_from_the_one_that_holds_the_number() {
    let folder = folder();
    let log = three_terms(&folder.path().join("day.log"));
    assert!(log.batches_from(10).is_none());
    let all = batches(&log, 11);
    let numbers: Vec<(u64, u64)> = all.iter().map(|batch| (batch.0, batch.1)).collect();
    assert_eq!(numbers, [(11, 2), (13, 4), (15, 4)]);
    assert_eq!(all[0].2, [(60, b"x".to_vec()), (60, b"x".to_vec())]);
    assert_eq!(batches(&log, 12), all);
    assert_eq!(batches(&log, 13), all[1..]);
    assert_eq!(batches(&log, 16), all[2..]);
    assert!(batches(&log, 17).is_empty());
    assert!(batches(&log, 99).is_empty());
}

#[test]
fn removing_takes_whole_batches_and_numbers_and_times_carry_on_from_what_is_left() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let mut log = three_terms(&path);
    let bytes = fs::read(&path).unwrap();
    for inside in [10, 12, 14, 16, 18, 0] {
        assert!(
            matches!(log.remove_from(inside), Err(Error::NotABatchStart)),
            "{inside}"
        );
    }
    log.remove_from(17).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);

    log.remove_from(13).unwrap();
    assert_eq!(
        log.end(),
        Mark {
            term: 2,
            number: 12
        }
    );
    assert_eq!(read(&log).len(), 2);
    assert_eq!(log.term_at(13), None);
    let stamps = log
        .append(
            3,
            &[Entry {
                time: 1,
                bytes: b"y",
            }],
        )
        .unwrap();
    assert_eq!(
        stamps,
        [Stamp {
            number: 13,
            time: 60
        }]
    );
    drop(log);

    let mut log = Log::open(&path, HEADER).unwrap();
    assert_eq!(log.discarded_bytes(), 0);
    assert_eq!(
        log.end(),
        Mark {
            term: 3,
            number: 13
        }
    );
    log.remove_from(11).unwrap();
    assert_eq!(
        log.end(),
        Mark {
            term: 2,
            number: 10
        }
    );
    assert!(read(&log).is_empty());
    assert_eq!(read_opening(&log), [(50, b"opening".to_vec())]);
    let stamps = log
        .append(
            2,
            &[Entry {
                time: 1,
                bytes: b"z",
            }],
        )
        .unwrap();
    assert_eq!(
        stamps,
        [Stamp {
            number: 11,
            time: 50
        }]
    );
    drop(log);
    assert_eq!(Log::open(&path, HEADER).unwrap().end().number, 11);
}

#[test]
fn a_follower_saves_a_batch_exactly_as_the_leader_made_it() {
    let folder = folder();
    let leader = three_terms(&folder.path().join("leader.log"));
    let path = folder.path().join("follower.log");
    let opening = [Entry {
        time: 50,
        bytes: b"opening",
    }];
    let mut follower =
        Log::create_with_on(&OsDisk, &path, HEADER, leader.previous(), &opening).unwrap();
    let mut sent = leader.batches_from(11).unwrap();
    while let Some(batch) = sent.next_batch().unwrap() {
        let entries: Vec<Entry<'_>> = batch.entries().collect();
        follower.save(batch.number, batch.term, &entries).unwrap();
    }
    assert_eq!(follower.end(), leader.end());
    assert_eq!(
        fs::read(&path).unwrap(),
        fs::read(folder.path().join("leader.log")).unwrap()
    );
}

#[test]
fn a_batch_that_does_not_follow_on_from_the_end_is_refused() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let mut log = three_terms(&path);
    let bytes = fs::read(&path).unwrap();
    let later = [Entry {
        time: 90,
        bytes: b"x",
    }];
    let earlier = [Entry {
        time: 79,
        bytes: b"x",
    }];
    let backwards = [later[0], earlier[0]];
    for number in [16, 18, 0] {
        assert!(matches!(
            log.save(number, 4, &later),
            Err(Error::NotNext { next: 17 })
        ));
    }
    assert!(matches!(
        log.save(17, 3, &later),
        Err(Error::StaleTerm { end: 4 })
    ));
    assert!(matches!(
        log.append(3, &later),
        Err(Error::StaleTerm { end: 4 })
    ));
    assert!(matches!(
        log.save(17, 4, &earlier),
        Err(Error::TimeWentBack)
    ));
    assert!(matches!(
        log.save(17, 4, &backwards),
        Err(Error::TimeWentBack)
    ));
    assert!(matches!(log.save(17, 4, &[]), Err(Error::EmptyBatch)));
    assert_eq!(fs::read(&path).unwrap(), bytes);
    log.save(
        17,
        4,
        &[earlier[0], later[0]].map(|entry| Entry {
            time: entry.time.max(80),
            ..entry
        }),
    )
    .unwrap();
    assert_eq!(
        log.end(),
        Mark {
            term: 4,
            number: 18
        }
    );
}

#[test]
fn a_term_of_zero_is_never_written() {
    let folder = folder();
    let mut log = Log::create(&folder.path().join("day.log"), HEADER).unwrap();
    let entries = [Entry {
        time: 1,
        bytes: b"x",
    }];
    assert!(matches!(
        log.append(0, &entries),
        Err(Error::StaleTerm { end: 0 })
    ));
    assert!(matches!(
        log.save(1, 0, &entries),
        Err(Error::StaleTerm { end: 0 })
    ));
}

#[test]
fn numbers_run_out_rather_than_wrap() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let end = Mark {
        term: 1,
        number: u64::MAX,
    };
    assert!(matches!(
        Log::create_with_on(&OsDisk, &path, HEADER, end, &[]),
        Err(Error::OutOfNumbers)
    ));
    let nearly = Mark {
        term: 1,
        number: u64::MAX - 2,
    };
    let mut log = Log::create_with_on(&OsDisk, &path, HEADER, nearly, &[]).unwrap();
    let entry = Entry {
        time: 1,
        bytes: b"x",
    };
    assert!(matches!(
        log.append(1, &[entry, entry]),
        Err(Error::OutOfNumbers)
    ));
    log.append(1, &[entry]).unwrap();
    assert_eq!(log.end().number, u64::MAX - 1);
}

#[test]
fn a_damaged_or_shortened_opening_is_refused_and_never_cut() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let opening = [Entry {
        time: 1,
        bytes: b"opening",
    }];
    let previous = Mark { term: 1, number: 5 };
    drop(Log::create_with_on(&OsDisk, &path, HEADER, previous, &opening).unwrap());
    let whole = fs::read(&path).unwrap();
    let mut in_the_body = whole.clone();
    *in_the_body.last_mut().unwrap() ^= 1;
    let mut in_the_header = whole.clone();
    in_the_header[FILE_HEADER] ^= 1;
    let shortened = whole[..whole.len() - 1].to_vec();
    let header_only = whole[..FILE_HEADER].to_vec();
    for bytes in [in_the_body, in_the_header, shortened, header_only] {
        fs::write(&path, &bytes).unwrap();
        let error = Log::open(&path, HEADER).err().unwrap();
        assert!(
            matches!(error, Error::Damaged { offset, number: 6 } if offset == FILE_HEADER as u64),
            "{error}"
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn the_caller_hears_of_a_cut_before_it_and_can_stop_it() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let mut log = Log::create(&path, HEADER).unwrap();
    let written = append(&mut log, &[(1, b"a".to_vec())]).unwrap();
    drop(log);
    let whole = fs::read(&path).unwrap();
    let torn = [&whole[..], b"torn"].concat();
    fs::write(&path, &torn).unwrap();

    let refused = Log::open_on(&OsDisk, &path, HEADER, |bytes| {
        assert_eq!(bytes, 4);
        assert_eq!(fs::read(&path).unwrap(), torn);
        Err(std::io::Error::other("cannot save unsure"))
    });
    assert!(matches!(refused, Err(Error::Io(_))));
    assert_eq!(fs::read(&path).unwrap(), torn);

    let mut told = Vec::new();
    let log = Log::open_on(&OsDisk, &path, HEADER, |bytes| {
        told.push(bytes);
        Ok(())
    })
    .unwrap();
    assert_eq!((told, read(&log)), (vec![4], written));
    assert_eq!(fs::read(&path).unwrap(), whole);
    drop(log);
    drop(
        Log::open_on(&OsDisk, &path, HEADER, |_| {
            panic!("there is nothing to cut")
        })
        .unwrap(),
    );
}

#[test]
fn a_follower_whose_opening_is_stamped_later_than_the_leaders_first_message_cannot_save_it() {
    let folder = folder();
    let previous = Mark { term: 1, number: 9 };
    let first_message = [Entry {
        time: 100,
        bytes: b"order",
    }];
    for (opened_at, accepted) in [(100, true), (101, false)] {
        let path = folder.path().join(format!("{opened_at}.log"));
        let opening = [Entry {
            time: opened_at,
            bytes: b"opening",
        }];
        let mut follower = Log::create_with_on(&OsDisk, &path, HEADER, previous, &opening).unwrap();
        let saved = follower.save(10, 1, &first_message);
        match saved {
            Ok(()) => assert!(accepted),
            Err(Error::TimeWentBack) => assert!(!accepted),
            Err(error) => panic!("{error}"),
        }
    }
}

#[test]
fn opening_times_never_go_backwards() {
    let folder = folder();
    let path = folder.path().join("day.log");
    let opening = [5, 3].map(|time| Entry { time, bytes: b"o" });
    drop(Log::create_with_on(&OsDisk, &path, HEADER, Mark::default(), &opening).unwrap());
    let log = Log::open(&path, HEADER).unwrap();
    let times: Vec<u64> = read_opening(&log).iter().map(|entry| entry.0).collect();
    assert_eq!(times, [5, 5]);
}

#[test]
fn the_next_file_begins_after_a_number_and_takes_along_what_was_saved_beyond_it() {
    let folder = folder();
    let mut old = three_terms(&folder.path().join("one.log"));
    let end = old.end();
    let kept = batches(&old, 13);
    let opening = vec![(25, b"opening".to_vec())];

    let next = old
        .next_file_on(
            &OsDisk,
            &folder.path().join("two.log"),
            HEADER,
            12,
            &common::entries_of(&opening),
        )
        .unwrap();

    assert_eq!(
        next.previous(),
        Mark {
            term: 2,
            number: 12
        }
    );
    assert_eq!(next.end(), end);
    assert_eq!(read_opening(&next), opening);
    assert_eq!(batches(&next, 13), kept);
    drop(next);
    let reopened = Log::open(&folder.path().join("two.log"), HEADER).unwrap();
    assert_eq!(
        reopened.previous(),
        Mark {
            term: 2,
            number: 12
        }
    );
    assert_eq!(batches(&reopened, 13), kept);
    assert_eq!(reopened.discarded_bytes(), 0);
    assert_eq!(old.end(), end);
    old.append(
        4,
        &[Entry {
            time: 90,
            bytes: b"old goes on",
        }],
    )
    .unwrap();
}

#[test]
fn a_next_file_after_the_last_message_is_empty_and_carries_on_the_numbers() {
    let folder = folder();
    let old = three_terms(&folder.path().join("one.log"));
    let end = old.end();

    let mut next = old
        .next_file_on(
            &OsDisk,
            &folder.path().join("two.log"),
            HEADER,
            end.number,
            &[],
        )
        .unwrap();

    assert_eq!(next.previous(), end);
    assert_eq!(next.end(), end);
    let stamps = next
        .append(
            end.term,
            &[Entry {
                time: 100,
                bytes: b"first",
            }],
        )
        .unwrap();
    assert_eq!(stamps[0].number, end.number + 1);
}

#[test]
fn a_next_file_cannot_begin_inside_a_batch_or_after_the_end() {
    let folder = folder();
    let old = three_terms(&folder.path().join("one.log"));
    let path = folder.path().join("two.log");

    for after in [11, old.end().number + 1, u64::MAX] {
        let refused = old.next_file_on(&OsDisk, &path, HEADER, after, &[]);
        assert!(matches!(refused, Err(Error::NotABatchStart)), "{after}");
    }
    assert!(!path.exists());
}

#[test]
fn a_next_file_whose_opening_is_later_than_what_it_carries_is_not_made() {
    let folder = folder();
    let old = three_terms(&folder.path().join("one.log"));
    let path = folder.path().join("two.log");
    let opening = vec![(u64::MAX, b"late".to_vec())];

    let refused = old.next_file_on(&OsDisk, &path, HEADER, 12, &common::entries_of(&opening));

    assert!(matches!(refused, Err(Error::TimeWentBack)));
    assert!(!path.exists());
}
