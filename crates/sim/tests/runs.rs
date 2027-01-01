use std::process::Command;

use openbell_sim::{Tally, replay, run};

const SEEDS: u64 = 1_500;

#[test]
fn every_seed_keeps_every_check_and_meets_every_kind_of_trouble() {
    let mut total = Tally::default();
    for seed in 0..SEEDS {
        let run = run(seed);
        assert_eq!(run.violation, None, "replay seed {seed}");
        total.add(&run.tally);
    }
    let happened = [
        total.confirmed,
        total.leaderships,
        total.kills,
        total.power_cuts,
        total.failed_writes,
        total.damaged,
        total.sure_again,
        total.removed,
        total.one_left_dead,
    ];
    assert!(
        happened.iter().all(|&times| times >= 50),
        "something became rare: {total:?}"
    );
}

#[test]
fn the_same_seed_gives_the_same_run() {
    for seed in 0..40 {
        let first = replay(seed);
        let second = replay(seed);
        assert_eq!(first.fingerprint, second.fingerprint, "seed {seed}");
        assert_eq!(first.tally, second.tally, "seed {seed}");
        assert_eq!(first.history, second.history, "seed {seed}");
        assert_eq!(first.fingerprint, run(seed).fingerprint, "seed {seed}");
    }
    assert_ne!(run(1).fingerprint, run(2).fingerprint);
}

#[test]
fn the_command_runs_many_seeds_and_replays_one() {
    let program = env!("CARGO_BIN_EXE_openbell-sim");
    let output = |arguments: &[&str]| {
        let output = Command::new(program)
            .args(arguments)
            .output()
            .expect("the program runs");
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
        )
    };

    let (code, printed) = output(&["run", "5", "--from", "7", "--threads", "2"]);
    assert_eq!(code, Some(0), "{printed}");
    assert!(
        printed.contains("5 runs passed, seeds 7 to 11"),
        "{printed}"
    );

    let (code, printed) = output(&["replay", "7"]);
    assert_eq!(code, Some(0), "{printed}");
    let history = format!("seed 7, history {:016x}", run(7).fingerprint);
    assert!(printed.contains(&history), "{printed}");
    assert!(printed.contains("every check passed"), "{printed}");

    assert_eq!(output(&["run"]).0, Some(2));
    assert_eq!(output(&["run", "5", "--threads"]).0, Some(2));
}
