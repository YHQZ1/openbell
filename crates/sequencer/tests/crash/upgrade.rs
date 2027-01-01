use std::path::Path;

use openbell_sequencer::{Error, Log, Mark};

use crate::bytes::one_log;
use crate::common::{HEADER, Written, read};
use crate::pretend::{Fault, PretendDisk, PretendFile};
use crate::random::Random;
use crate::{SEEDS, append, entry, open, path};

const KEPT: &str = "logs/day.log.v1";

fn original() -> Vec<u8> {
    let mut bytes = one_log(
        HEADER.trading_day,
        HEADER.rules_version,
        &[
            vec![(1, vec![1; 40]), (2, vec![2; 40])],
            vec![(3, vec![3; 40])],
        ],
    );
    bytes.extend_from_slice(b"torn");
    bytes
}

fn written() -> Vec<Written> {
    (1..=3)
        .map(|number: u8| (u64::from(number), u64::from(number), vec![number; 40]))
        .collect()
}

fn with_a_version_one_log() -> PretendDisk {
    let disk = PretendDisk::default();
    disk.install(path(), &original());
    disk
}

fn assert_nothing_lost(disk: &PretendDisk, what: &str) {
    assert!(disk.contains(path()), "{what}: the log vanished");
    if disk.cached(path()) != original() {
        assert_eq!(disk.cached(Path::new(KEPT)), original(), "{what}");
    }
}

fn assert_upgraded(log: &Log<PretendFile>, what: &str) {
    assert_eq!(read(log), written(), "{what}");
    assert_eq!(log.end(), Mark { term: 1, number: 3 }, "{what}");
}

#[test]
fn an_upgrade_survives_a_power_failure_straight_away() {
    for seed in 0..SEEDS {
        let disk = with_a_version_one_log();
        drop(open(&disk).unwrap());
        disk.power_failure(&mut Random::new(seed));
        assert_eq!(disk.cached(Path::new(KEPT)), original(), "seed {seed}");
        assert_ne!(disk.cached(path()), original(), "seed {seed}");
        assert_upgraded(&open(&disk).unwrap(), "after power failure");
    }
}

#[test]
fn an_upgrade_can_fail_at_any_step_and_be_run_again() {
    let disk = with_a_version_one_log();
    let before = disk.operations();
    drop(open(&disk).unwrap());
    let steps = disk.operations() - before;
    assert_eq!(steps, 14);
    for step in 1..=steps {
        for fault in [Fault::Error, Fault::ProcessDies, Fault::PowerFails] {
            for seed in 0..SEEDS {
                let disk = with_a_version_one_log();
                disk.fail_after(step, fault);
                let what = format!("step {step} {fault:?} seed {seed}");
                assert!(matches!(open(&disk), Err(Error::Io(_))), "{what}");
                disk.restart(&mut Random::new(seed));
                assert_nothing_lost(&disk, &what);

                let mut log = open(&disk).unwrap();
                assert_upgraded(&log, &what);
                let mut expected = written();
                expected.extend(append(&mut log, &entry(4)).unwrap());
                drop(log);
                disk.power_failure(&mut Random::new(seed));
                assert_nothing_lost(&disk, &what);
                assert_eq!(read(&open(&disk).unwrap()), expected, "{what}");
            }
        }
    }
}
