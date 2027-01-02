use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU16, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use openbell_client::{Connection, Login};

use crate::load::LoadError;
use crate::load::exchange::Exchange;

const NAMES: [&str; 3] = ["a", "b", "c"];
const LOWEST_PORT: u16 = 20_000;
const PORT_GROUPS: u32 = 120;
const PORTS_IN_A_GROUP: u16 = 99;
const ELECTED_WITHIN: Duration = Duration::from_secs(20);
const BETWEEN_TRIES: Duration = Duration::from_millis(20);
const THE_END: u64 = u64::MAX;

fn addresses() -> String {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let group = u16::try_from(std::process::id() % PORT_GROUPS).unwrap_or(0);
    let turn = NEXT.fetch_add(3, Ordering::SeqCst) % PORTS_IN_A_GROUP;
    let first = LOWEST_PORT + group * PORTS_IN_A_GROUP + turn;
    format!(
        "127.0.0.1:{first},127.0.0.1:{},127.0.0.1:{}",
        first + 1,
        first + 2
    )
}

pub(crate) fn clear(folder: &Path) -> io::Result<()> {
    for name in NAMES {
        match std::fs::remove_dir_all(folder.join(name)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn start(
    program: &Path,
    config: &Path,
    folder: &Path,
    now: &str,
) -> Result<Vec<Exchange>, LoadError> {
    let machines = addresses();
    NAMES
        .iter()
        .zip(["A", "B", "C"])
        .map(|(folder_name, machine)| {
            let logs = folder.join(folder_name);
            std::fs::create_dir_all(&logs)?;
            let more = ["--machine", machine, "--machines", &machines].map(str::to_owned);
            Exchange::start(program, config, &logs, (0, 0), Some(now), &more)
        })
        .collect()
}

pub(crate) fn leader(machines: &[Exchange], login: &Login) -> Result<usize, LoadError> {
    let started = Instant::now();
    while started.elapsed() < ELECTED_WITHIN {
        let found = machines
            .iter()
            .position(|machine| Connection::log_in(machine.feed, login, b"", THE_END).is_ok());
        if let Some(found) = found {
            return Ok(found);
        }
        thread::sleep(BETWEEN_TRIES);
    }
    Err(LoadError("no machine took the lead".into()))
}
