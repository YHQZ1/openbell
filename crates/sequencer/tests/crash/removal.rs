use openbell_sequencer::{Error, Mark};

use crate::pretend::{Fault, PretendDisk};
use crate::random::Random;
use crate::{SEEDS, append, entry, open, read, three_batches};

const FAULTS: [Fault; 3] = [Fault::Error, Fault::ProcessDies, Fault::PowerFails];

#[test]
fn a_removal_survives_a_power_failure_straight_away() {
    for seed in 0..SEEDS {
        let disk = PretendDisk::default();
        let (mut log, written) = three_batches(&disk);
        log.remove_from(2).unwrap();
        drop(log);
        disk.power_failure(&mut Random::new(seed));
        assert_eq!(read(&open(&disk).unwrap()), written[..1], "seed {seed}");
    }
}

#[test]
fn a_removal_that_fails_makes_the_log_unusable_and_leaves_all_or_nothing_of_it() {
    for step in 1..=2 {
        for fault in FAULTS {
            for seed in 0..SEEDS {
                let disk = PretendDisk::default();
                let (mut log, written) = three_batches(&disk);
                disk.fail_after(step, fault);
                assert!(matches!(log.remove_from(2), Err(Error::Io(_))));
                let operations = disk.operations();
                assert!(matches!(append(&mut log, &entry(4)), Err(Error::Unusable)));
                assert!(matches!(log.remove_from(3), Err(Error::Unusable)));
                assert_eq!(disk.operations(), operations);
                drop(log);
                disk.restart(&mut Random::new(seed));

                let mut log = open(&disk).unwrap();
                let found = read(&log);
                let what = format!("step {step} {fault:?} seed {seed}");
                assert!(found == written || found == written[..1], "{what}");
                disk.power_failure(&mut Random::new(seed));
                drop(log);
                log = open(&disk).unwrap();
                assert_eq!(read(&log), found, "{what}");
            }
        }
    }
}

#[test]
fn removed_messages_never_come_back_once_something_was_written_in_their_place() {
    for step in 1..=2 {
        for fault in FAULTS {
            for seed in 0..SEEDS {
                let disk = PretendDisk::default();
                let (mut log, mut written) = three_batches(&disk);
                log.remove_from(2).unwrap();
                written.truncate(1);
                disk.fail_after(step, fault);
                append(&mut log, &entry(9)).unwrap_err();
                drop(log);
                disk.restart(&mut Random::new(seed));

                let log = open(&disk).unwrap();
                let found = read(&log);
                if found.len() > written.len() {
                    written.push((2, 9, vec![9; 40]));
                }
                assert_eq!(found, written, "step {step} {fault:?} seed {seed}");
                let term = if found.len() > 1 { 1 } else { log.end().term };
                assert_eq!(
                    log.end(),
                    Mark {
                        term,
                        number: found.len() as u64
                    }
                );
            }
        }
    }
}
