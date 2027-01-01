#![allow(clippy::disallowed_types, clippy::disallowed_methods)]

use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::Instant;

use openbell_sim::{Run, Tally, replay, run};

const USAGE: &str = "usage:
  openbell-sim run <count> [--from <seed>] [--threads <number>]
  openbell-sim replay <seed>";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match command(&arguments) {
        Some(Command::Run {
            count,
            from,
            threads,
        }) => run_many(count, from, threads),
        Some(Command::Replay { seed }) => {
            let run = replay(seed);
            report(&run);
            exit(run.violation.is_none())
        }
        None => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

enum Command {
    Run {
        count: u64,
        from: u64,
        threads: usize,
    },
    Replay {
        seed: u64,
    },
}

fn command(arguments: &[String]) -> Option<Command> {
    let (name, rest) = arguments.split_first()?;
    let (number, mut options) = rest.split_first()?;
    let number = number.parse().ok()?;
    match name.as_str() {
        "replay" if options.is_empty() => Some(Command::Replay { seed: number }),
        "run" => {
            let mut from = 0;
            let mut threads = thread::available_parallelism().map_or(1, |cores| cores.get() / 2);
            while let [option, value, left @ ..] = options {
                match option.as_str() {
                    "--from" => from = value.parse().ok()?,
                    "--threads" => threads = value.parse().ok()?,
                    _ => return None,
                }
                options = left;
            }
            options.is_empty().then_some(Command::Run {
                count: number,
                from,
                threads: threads.max(1),
            })
        }
        _ => None,
    }
}

fn run_many(count: u64, from: u64, threads: usize) -> ExitCode {
    let started = Instant::now();
    let taken = AtomicU64::new(0);
    let failed = AtomicBool::new(false);
    let first_failure: Mutex<Option<u64>> = Mutex::new(None);
    let total = Mutex::new(Tally::default());
    thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut tally = Tally::default();
                while !failed.load(Ordering::Relaxed) {
                    let index = taken.fetch_add(1, Ordering::Relaxed);
                    if index >= count {
                        break;
                    }
                    let seed = from.wrapping_add(index);
                    let run = run(seed);
                    tally.add(&run.tally);
                    if run.violation.is_some() {
                        failed.store(true, Ordering::Relaxed);
                        let mut first = first_failure.lock().expect("no thread panics");
                        *first = Some(first.map_or(seed, |other| other.min(seed)));
                    }
                }
                total.lock().expect("no thread panics").add(&tally);
            });
        }
    });
    let tried = taken.load(Ordering::Relaxed).min(count);
    let seconds = started.elapsed().as_secs_f64();
    let tally = total.into_inner().expect("no thread panics");
    let first = first_failure.into_inner().expect("no thread panics");
    if let Some(seed) = first {
        report(&replay(seed));
        println!("\nfailed after {tried} runs from seed {from}");
        println!("repeat it with: cargo run --release -p openbell-sim -- replay {seed}");
    } else {
        println!(
            "{tried} runs passed, seeds {from} to {}, on {threads} threads in {seconds:.1} s ({:.0} a second)",
            from.wrapping_add(count).wrapping_sub(1),
            tried as f64 / seconds
        );
    }
    println!("{tally:#?}");
    exit(first.is_none())
}

fn report(run: &Run) {
    for line in &run.history {
        println!("{line}");
    }
    println!("\nseed {}, history {:016x}", run.seed, run.fingerprint);
    match &run.violation {
        Some(violation) => println!("BROKEN: {violation}"),
        None => println!("every check passed"),
    }
}

fn exit(passed: bool) -> ExitCode {
    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
