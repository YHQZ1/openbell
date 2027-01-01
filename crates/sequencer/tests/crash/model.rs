use std::io::ErrorKind;

use openbell_sequencer::{Entry, Error, Log, Mark};
use proptest::prelude::*;

use crate::common::{HEADER, Written, read};
use crate::pretend::{Fault, PretendDisk, PretendFile};
use crate::random::Random;
use crate::{create, open, path};

const ROUNDS: usize = 30;

#[derive(Clone, Debug, Default, PartialEq)]
struct Model(Vec<(u64, Vec<Written>)>);

impl Model {
    fn entries(&self) -> Vec<Written> {
        self.0.iter().flat_map(|(_, batch)| batch.clone()).collect()
    }

    fn end(&self) -> Mark {
        Mark {
            term: self.0.last().map_or(0, |(term, _)| *term),
            number: self.entries().len() as u64,
        }
    }

    fn time(&self) -> u64 {
        self.entries().last().map_or(0, |entry| entry.1)
    }

    fn matches(&self, log: &Log<PretendFile>) -> bool {
        let mut batches = log.batches_from(1).expect("the log starts at 1");
        let mut found = Vec::new();
        while let Some(batch) = batches.next_batch().expect("a readable log") {
            let entries = batch
                .entries()
                .zip(batch.number..)
                .map(|(entry, number)| (number, entry.time, entry.bytes.to_vec()))
                .collect();
            found.push((batch.term, entries));
        }
        found == self.0
            && read(log) == self.entries()
            && log.end() == self.end()
            && (1..=self.end().number + 1).all(|number| {
                let term = self
                    .0
                    .iter()
                    .find(|(_, batch)| batch.iter().any(|entry| entry.0 == number))
                    .map(|(term, _)| *term);
                log.term_at(number) == term
            })
    }
}

fn random_batch(random: &mut Random) -> Vec<(u64, Vec<u8>)> {
    (0..1 + random.below(4))
        .map(|_| {
            let byte = random.below(256) as u8;
            let length = random.below(200);
            (random.below(1_000_000) as u64, vec![byte; length])
        })
        .collect()
}

fn change(
    log: &mut Log<PretendFile>,
    model: &Model,
    random: &mut Random,
) -> (Result<(), Error>, Model) {
    let mut after = model.clone();
    let choice = random.below(4);
    if choice == 0 && !model.0.is_empty() {
        let keep = model.0.len() - 1 - random.below(model.0.len().min(3));
        after.0.truncate(keep);
        let from = after.end().number + 1;
        return (log.remove_from(from), after);
    }
    let term = model.end().term.max(1) + u64::from(random.below(3) == 0);
    let first = model.end().number + 1;
    let mut time = model.time();
    let written: Vec<Written> = (first..)
        .zip(random_batch(random))
        .map(|(number, (given, bytes))| {
            time = time.max(given);
            (number, time, bytes)
        })
        .collect();
    let entries: Vec<Entry<'_>> = written
        .iter()
        .map(|(_, time, bytes)| Entry { time: *time, bytes })
        .collect();
    let done = if choice == 1 {
        log.save(first, term, &entries)
    } else {
        log.append(term, &entries).map(|stamps| {
            let stamped: Vec<(u64, u64)> = stamps.iter().map(|s| (s.number, s.time)).collect();
            let expected: Vec<(u64, u64)> = written.iter().map(|w| (w.0, w.1)).collect();
            assert_eq!(stamped, expected);
        })
    };
    after.0.push((term, written));
    (done, after)
}

fn run(seed: u64) {
    let mut random = Random::new(seed);
    let disk = PretendDisk::default();
    let mut confirmed = Model::default();
    let mut unconfirmed = None;
    let mut created = false;

    for round in 0..ROUNDS {
        if random.below(3) > 0 {
            let fault = [Fault::Error, Fault::ProcessDies, Fault::PowerFails][random.below(3)];
            disk.fail_after(1 + random.below(20) as u64, fault);
        }
        let opened = match Log::open_on(&disk, path(), HEADER, |_| Ok(())) {
            Err(Error::Io(error)) if error.kind() == ErrorKind::NotFound => {
                assert!(!created, "seed {seed}: the log vanished");
                create(&disk)
            }
            opened => opened,
        };
        match opened {
            Ok(mut log) => {
                created = true;
                if let Some(after) = unconfirmed.take()
                    && !confirmed.matches(&log)
                {
                    confirmed = after;
                }
                assert!(confirmed.matches(&log), "seed {seed} round {round}");

                for _ in 0..random.below(8) {
                    let (done, after) = change(&mut log, &confirmed, &mut random);
                    match done {
                        Ok(()) => confirmed = after,
                        Err(Error::Io(_)) => {
                            unconfirmed = Some(after);
                            break;
                        }
                        Err(error) => panic!("seed {seed}: {error}"),
                    }
                    assert!(confirmed.matches(&log), "seed {seed} round {round}");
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

proptest! {
    #[test]
    fn a_log_agrees_with_a_simple_one_through_crashes_and_disk_errors(seed in any::<u64>()) {
        run(seed);
    }
}

#[test]
fn reopening_needs_no_faults_to_agree() {
    let disk = PretendDisk::default();
    drop(create(&disk).unwrap());
    let mut random = Random::new(7);
    let mut confirmed = Model::default();
    let mut removals = 0;
    for _ in 0..300 {
        let mut log = open(&disk).unwrap();
        assert!(confirmed.matches(&log));
        let (done, after) = change(&mut log, &confirmed, &mut random);
        done.unwrap();
        removals += usize::from(after.0.len() < confirmed.0.len());
        confirmed = after;
    }
    assert!(removals > 20 && confirmed.0.len() > 5);
}
