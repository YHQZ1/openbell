use std::path::Path;

use openbell_sequencer::{Ballot, Error, Loaded, Machine};

use crate::SEEDS;
use crate::pretend::{Fault, PretendDisk};
use crate::random::Random;

const OLD: Ballot = Ballot {
    term: 4,
    vote: Some(Machine::A),
    unsure: false,
};
const NEW: Ballot = Ballot {
    term: 5,
    vote: Some(Machine::B),
    unsure: true,
};

fn path() -> &'static Path {
    Path::new("logs/ballot")
}

fn load(disk: &PretendDisk) -> Loaded {
    Ballot::load_on(disk, path()).unwrap()
}

#[test]
fn a_saved_ballot_survives_a_power_failure_straight_away() {
    for seed in 0..SEEDS {
        let disk = PretendDisk::default();
        OLD.save_on(&disk, path()).unwrap();
        NEW.save_on(&disk, path()).unwrap();
        disk.power_failure(&mut Random::new(seed));
        assert_eq!(load(&disk), Loaded::Good(NEW), "seed {seed}");
    }
}

#[test]
fn a_save_that_fails_at_any_step_leaves_the_old_ballot_or_the_new_one() {
    for first in [false, true] {
        let disk = PretendDisk::default();
        if !first {
            OLD.save_on(&disk, path()).unwrap();
        }
        let before = disk.operations();
        NEW.save_on(&disk, path()).unwrap();
        let steps = disk.operations() - before;
        assert_eq!(steps, 6);
        for step in 1..=steps {
            for fault in [Fault::Error, Fault::ProcessDies, Fault::PowerFails] {
                for seed in 0..SEEDS {
                    let disk = PretendDisk::default();
                    if !first {
                        OLD.save_on(&disk, path()).unwrap();
                    }
                    disk.fail_after(step, fault);
                    let saved = NEW.save_on(&disk, path());
                    assert!(matches!(saved, Err(Error::Io(_))), "step {step}");
                    disk.restart(&mut Random::new(seed));
                    let found = load(&disk);
                    let what = format!("step {step} {fault:?} seed {seed}: {found:?}");
                    let old = if first {
                        Loaded::Missing
                    } else {
                        Loaded::Good(OLD)
                    };
                    assert!(found == old || found == Loaded::Good(NEW), "{what}");
                    disk.power_failure(&mut Random::new(seed + 1));
                    assert_eq!(load(&disk), found, "{what}");
                }
            }
        }
    }
}

#[test]
fn a_ballot_that_could_not_be_loaded_durably_is_not_returned() {
    let disk = PretendDisk::default();
    OLD.save_on(&disk, path()).unwrap();
    let before = disk.operations();
    assert_eq!(load(&disk), Loaded::Good(OLD));
    let steps = disk.operations() - before;
    for step in 1..=steps {
        disk.fail_after(step, Fault::Error);
        assert!(
            matches!(Ballot::load_on(&disk, path()), Err(Error::Io(_))),
            "step {step}"
        );
        disk.restart(&mut Random::new(step));
    }
}
