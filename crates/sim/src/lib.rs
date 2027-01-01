mod chaos;
mod check;
mod client;
mod disk;
mod ending;
mod faults;
mod journal;
mod machine;
mod network;
mod random;
mod server;
mod tally;
mod trading;
mod world;

use std::panic::{self, AssertUnwindSafe};

pub use tally::Tally;
use world::World;

#[derive(Debug)]
pub struct Run {
    pub seed: u64,
    pub fingerprint: u64,
    pub violation: Option<String>,
    pub tally: Tally,
    pub history: Vec<String>,
}

#[must_use]
pub fn run(seed: u64) -> Run {
    simulate(seed, false)
}

#[must_use]
pub fn replay(seed: u64) -> Run {
    simulate(seed, true)
}

fn simulate(seed: u64, record: bool) -> Run {
    let mut world = World::new(seed, record);
    let finished = panic::catch_unwind(AssertUnwindSafe(|| world.run()));
    let violation = match finished {
        Ok(()) => world.violation(),
        Err(panic) => Some(
            panic
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "a panic without a message".to_owned()),
        ),
    };
    let (fingerprint, tally, history) = world.into_results();
    Run {
        seed,
        fingerprint,
        violation,
        tally,
        history,
    }
}
