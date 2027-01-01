#[path = "../common/mod.rs"]
mod common;
mod pretend;
mod random;

use std::io::ErrorKind;
use std::path::Path;

use common::{HEADER, Written, append, read};
use openbell_sequencer::{Disk, DiskFile, Entry, Error, Log};
use pretend::{Fault, PretendDisk, PretendFile};
use proptest::prelude::*;
use random::Random;

const SEEDS: u64 = 40;

fn path() -> &'static Path {
    Path::new("logs/day.log")
}

fn open(disk: &PretendDisk) -> Result<Log<PretendFile>, Error> {
    Log::open_on(disk, path(), HEADER)
}

fn create(disk: &PretendDisk) -> Result<Log<PretendFile>, Error> {
    Log::create_on(disk, path(), HEADER)
}

fn entry(number: u8) -> Vec<(u64, Vec<u8>)> {
    vec![(u64::from(number), vec![number; 40])]
}

fn three_batches(disk: &PretendDisk) -> (Log<PretendFile>, Vec<Written>) {
    let mut log = create(disk).unwrap();
    let mut written = Vec::new();
    for number in 1..=3 {
        written.extend(append(&mut log, &entry(number)).unwrap());
    }
    (log, written)
}

fn operations_of(action: impl FnOnce(&PretendDisk), disk: &PretendDisk) -> u64 {
    let before = disk.operations();
    action(disk);
    disk.operations() - before
}

#[test]
fn a_confirmed_batch_survives_a_power_failure_straight_away() {
    for seed in 0..SEEDS {
        let disk = PretendDisk::default();
        let (log, written) = three_batches(&disk);
        drop(log);
        disk.power_failure(&mut Random::new(seed));
        assert_eq!(read(&open(&disk).unwrap()), written, "seed {seed}");
    }
}

#[test]
fn a_created_log_survives_a_power_failure_straight_away() {
    for seed in 0..SEEDS {
        let disk = PretendDisk::default();
        drop(create(&disk).unwrap());
        disk.power_failure(&mut Random::new(seed));
        assert!(read(&open(&disk).unwrap()).is_empty(), "seed {seed}");
    }
}

#[test]
fn a_failure_at_any_step_of_an_append_makes_the_log_unusable() {
    for step in 1..=2 {
        for seed in 0..SEEDS {
            let disk = PretendDisk::default();
            let (mut log, mut written) = three_batches(&disk);
            disk.fail_after(step, Fault::Error);
            assert!(matches!(append(&mut log, &entry(4)), Err(Error::Io(_))));
            let operations = disk.operations();
            for _ in 0..2 {
                assert!(matches!(append(&mut log, &entry(5)), Err(Error::Unusable)));
            }
            assert_eq!(disk.operations(), operations);
            assert_eq!(read(&log), written);
            drop(log);

            disk.power_failure(&mut Random::new(seed));
            let found = read(&open(&disk).unwrap());
            if found.len() > written.len() {
                written.push((4, 4, vec![4; 40]));
            }
            assert_eq!(found, written, "step {step} seed {seed}");
        }
    }
}

#[test]
fn what_is_replayed_after_a_failed_sync_is_then_made_durable() {
    for seed in 0..SEEDS {
        let disk = PretendDisk::default();
        let (mut log, _) = three_batches(&disk);
        disk.fail_after(2, Fault::Error);
        append(&mut log, &entry(4)).unwrap_err();
        drop(log);
        disk.restart(&mut Random::new(seed));

        let mut log = open(&disk).unwrap();
        let mut replayed = read(&log);
        assert_eq!(replayed.len(), 4);
        replayed.extend(append(&mut log, &entry(5)).unwrap());
        drop(log);
        disk.power_failure(&mut Random::new(seed));
        assert_eq!(read(&open(&disk).unwrap()), replayed, "seed {seed}");
    }
}

#[test]
fn what_is_replayed_after_the_process_dies_is_already_durable() {
    for seed in 0..SEEDS {
        let disk = PretendDisk::default();
        let (mut log, _) = three_batches(&disk);
        disk.fail_after(2, Fault::ProcessDies);
        append(&mut log, &entry(4)).unwrap_err();
        drop(log);
        disk.restart(&mut Random::new(seed));

        let replayed = read(&open(&disk).unwrap());
        assert_eq!(replayed.len(), 4);
        disk.power_failure(&mut Random::new(seed));
        assert_eq!(read(&open(&disk).unwrap()), replayed, "seed {seed}");
    }
}

#[test]
fn a_cut_is_durable_before_anything_is_written_after_it() {
    for seed in 0..SEEDS {
        let disk = PretendDisk::default();
        let (mut log, written) = three_batches(&disk);
        disk.fail_after(1, Fault::Error);
        append(&mut log, &[(4, vec![4; 4_000])]).unwrap_err();
        drop(log);
        disk.restart(&mut Random::new(seed));
        let torn = disk.cached(path()).len();

        let log = open(&disk).unwrap();
        assert!(log.discarded_bytes() > 0);
        assert_eq!(read(&log), written);
        drop(log);
        disk.power_failure(&mut Random::new(seed));
        assert!(disk.cached(path()).len() < torn);
        assert_eq!(read(&open(&disk).unwrap()), written, "seed {seed}");
    }
}

fn with_a_torn_batch() -> (PretendDisk, Vec<Written>) {
    let disk = PretendDisk::default();
    let (mut log, written) = three_batches(&disk);
    disk.fail_after(1, Fault::Error);
    append(&mut log, &entry(4)).unwrap_err();
    drop(log);
    disk.restart(&mut Random::new(1));
    (disk, written)
}

#[test]
fn recovery_can_fail_at_any_step_and_be_run_again() {
    let (disk, _) = with_a_torn_batch();
    let steps = operations_of(|disk| drop(open(disk).unwrap()), &disk);
    assert_eq!(steps, 4);
    for step in 1..=steps {
        for fault in [Fault::Error, Fault::ProcessDies, Fault::PowerFails] {
            for seed in 0..SEEDS {
                let (disk, written) = with_a_torn_batch();
                disk.fail_after(step, fault);
                assert!(
                    matches!(open(&disk), Err(Error::Io(_))),
                    "step {step} {fault:?}"
                );
                disk.restart(&mut Random::new(seed));
                let mut log = open(&disk).unwrap();
                let mut expected = read(&log);
                assert_eq!(expected, written, "step {step} {fault:?} seed {seed}");
                expected.extend(append(&mut log, &entry(4)).unwrap());
                drop(log);
                disk.power_failure(&mut Random::new(seed));
                assert_eq!(read(&open(&disk).unwrap()), expected);
            }
        }
    }
}

#[test]
fn creation_can_fail_at_any_step_and_be_run_again() {
    let steps = operations_of(|disk| drop(create(disk).unwrap()), &PretendDisk::default());
    assert_eq!(steps, 6);
    for step in 1..=steps {
        for fault in [Fault::Error, Fault::ProcessDies, Fault::PowerFails] {
            for seed in 0..SEEDS {
                let disk = PretendDisk::default();
                disk.fail_after(step, fault);
                assert!(matches!(create(&disk), Err(Error::Io(_))), "step {step}");
                disk.restart(&mut Random::new(seed));
                let mut log = match open(&disk) {
                    Ok(log) => log,
                    Err(Error::Io(error)) if error.kind() == ErrorKind::NotFound => {
                        create(&disk).unwrap()
                    }
                    Err(error) => panic!("step {step} {fault:?} seed {seed}: {error}"),
                };
                let written = append(&mut log, &entry(1)).unwrap();
                drop(log);
                disk.power_failure(&mut Random::new(seed));
                assert_eq!(read(&open(&disk).unwrap()), written);
            }
        }
    }
}

fn opening() -> Vec<(u64, Vec<u8>)> {
    (1..=3)
        .map(|number: u8| (u64::from(number), vec![number; 60_000]))
        .chain((0..80).map(|number: u8| (4, vec![number; 60_000])))
        .collect()
}

fn create_with_opening(disk: &PretendDisk) -> Result<Log<PretendFile>, Error> {
    let opening = opening();
    let entries: Vec<Entry<'_>> = opening
        .iter()
        .map(|(time, bytes)| Entry { time: *time, bytes })
        .collect();
    Log::create_with_on(disk, path(), HEADER, &entries)
}

#[test]
fn a_log_created_with_an_opening_has_all_of_it_or_does_not_exist() {
    let whole: Vec<Written> = (1..)
        .zip(opening())
        .map(|(number, (time, bytes))| (number, time, bytes))
        .collect();
    let steps = operations_of(
        |disk| drop(create_with_opening(disk).unwrap()),
        &PretendDisk::default(),
    );
    assert_eq!(steps, 10);
    for step in 1..=steps {
        for fault in [Fault::Error, Fault::ProcessDies, Fault::PowerFails] {
            for seed in 0..SEEDS / 4 {
                let disk = PretendDisk::default();
                disk.fail_after(step, fault);
                assert!(create_with_opening(&disk).is_err(), "step {step}");
                disk.restart(&mut Random::new(seed));
                match open(&disk) {
                    Ok(log) => assert_eq!(read(&log), whole, "step {step} {fault:?} seed {seed}"),
                    Err(Error::Io(error)) if error.kind() == ErrorKind::NotFound => {
                        drop(create_with_opening(&disk).unwrap());
                        disk.power_failure(&mut Random::new(seed));
                        assert_eq!(read(&open(&disk).unwrap()), whole);
                    }
                    Err(error) => panic!("step {step} {fault:?} seed {seed}: {error}"),
                }
            }
        }
    }
}

const ROUNDS: usize = 30;

fn random_batch(random: &mut Random) -> Vec<(u64, Vec<u8>)> {
    (0..1 + random.below(4))
        .map(|_| {
            let byte = random.below(256) as u8;
            let length = random.below(200);
            (random.below(1_000_000) as u64, vec![byte; length])
        })
        .collect()
}

fn run(seed: u64) {
    let mut random = Random::new(seed);
    let disk = PretendDisk::default();
    let path = path();
    let mut confirmed: Vec<Written> = Vec::new();
    let mut unconfirmed: Vec<Written> = Vec::new();
    let mut created = false;

    for round in 0..ROUNDS {
        if random.below(3) > 0 {
            let fault = [Fault::Error, Fault::ProcessDies, Fault::PowerFails][random.below(3)];
            disk.fail_after(1 + random.below(20) as u64, fault);
        }
        let opened = match Log::open_on(&disk, path, HEADER) {
            Err(Error::Io(error)) if error.kind() == ErrorKind::NotFound => {
                assert!(!created, "seed {seed}: the log vanished");
                Log::create_on(&disk, path, HEADER)
            }
            opened => opened,
        };
        match opened {
            Ok(mut log) => {
                created = true;
                let found = read(&log);
                if found.len() > confirmed.len() {
                    confirmed.append(&mut unconfirmed);
                }
                unconfirmed.clear();
                assert_eq!(found, confirmed, "seed {seed} round {round}");

                for _ in 0..random.below(8) {
                    let batch = random_batch(&mut random);
                    match append(&mut log, &batch) {
                        Ok(written) => confirmed.extend(written),
                        Err(Error::Io(_)) => {
                            let mut time = confirmed.last().map_or(0, |entry| entry.1);
                            for (number, (given, bytes)) in
                                (confirmed.len() as u64 + 1..).zip(batch)
                            {
                                time = time.max(given);
                                unconfirmed.push((number, time, bytes));
                            }
                            break;
                        }
                        Err(error) => panic!("seed {seed}: {error}"),
                    }
                }
            }
            Err(Error::Io(_)) => {}
            Err(error) => panic!("seed {seed} round {round}: {error}"),
        }
        disk.restart(&mut random);
        if random.below(3) == 0 {
            disk.power_failure(&mut random);
        }
    }
}

#[test]
fn a_cut_is_still_made_after_recovery_failed_at_any_step() {
    for step in 1..=4 {
        for seed in 0..SEEDS {
            let (disk, _) = with_a_torn_batch();
            disk.open(path()).unwrap().sync().unwrap();
            let torn = disk.cached(path()).len();
            disk.fail_after(step, Fault::Error);
            assert!(matches!(open(&disk), Err(Error::Io(_))), "step {step}");
            disk.restart(&mut Random::new(seed));

            drop(open(&disk).unwrap());
            disk.power_failure(&mut Random::new(seed));
            assert!(disk.cached(path()).len() < torn, "step {step} seed {seed}");
        }
    }
}

proptest! {
    #[test]
    fn no_confirmed_batch_is_lost_to_crashes_and_disk_errors(seed in any::<u64>()) {
        run(seed);
    }
}
