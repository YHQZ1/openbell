use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use openbell_bots::load::{Measurement, Settings, measure};

const USAGE: &str = "usage: openbell-load [--rates N,N] [--clients N,N] [--seconds N]
                     [--machines 1|3] [--exchange PROGRAM] [--folder DIR]";
const USUAL_RATES: [u64; 3] = [1_000, 10_000, 50_000];
const USUAL_CLIENTS: [u32; 2] = [2, 8];
const USUAL_SECONDS: u64 = 10;
const KEPT_UP: Duration = Duration::from_millis(100);

struct Arguments {
    rates: Vec<u64>,
    clients: Vec<u32>,
    seconds: u64,
    three_machines: bool,
    exchange: PathBuf,
    folder: PathBuf,
}

fn list<T: std::str::FromStr>(text: &str) -> Option<Vec<T>> {
    text.split(',').map(|part| part.parse().ok()).collect()
}

fn parse_arguments(mut words: impl Iterator<Item = String>) -> Option<Arguments> {
    let mut arguments = Arguments {
        rates: USUAL_RATES.to_vec(),
        clients: USUAL_CLIENTS.to_vec(),
        seconds: USUAL_SECONDS,
        three_machines: false,
        exchange: std::env::current_exe()
            .ok()?
            .with_file_name("openbell-exchange"),
        folder: std::env::temp_dir(),
    };
    while let Some(word) = words.next() {
        let value = words.next()?;
        match word.as_str() {
            "--rates" => arguments.rates = list(&value)?,
            "--clients" => arguments.clients = list(&value)?,
            "--seconds" => arguments.seconds = value.parse().ok()?,
            "--machines" => {
                arguments.three_machines = match value.as_str() {
                    "1" => false,
                    "3" => true,
                    _ => return None,
                }
            }
            "--exchange" => arguments.exchange = value.into(),
            "--folder" => arguments.folder = value.into(),
            _ => return None,
        }
    }
    Some(arguments)
}

fn milliseconds(time: Duration) -> String {
    format!(
        "{}.{:02}",
        time.as_millis(),
        time.subsec_micros() % 1000 / 10
    )
}

fn row(clients: u32, rate: u64, measured: &Measurement) -> String {
    let kept_up = measured.answered == measured.sent && measured.delay.p99 <= KEPT_UP;
    format!(
        "| {clients} | {rate} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
        measured.answered_a_second,
        milliseconds(measured.delay.median),
        milliseconds(measured.delay.p99),
        milliseconds(measured.delay.p999),
        milliseconds(measured.delay.max),
        milliseconds(measured.sent_late.p99),
        measured.sent - measured.answered,
        if kept_up { "yes" } else { "no" },
        measured.trades,
    )
}

fn main() -> ExitCode {
    let Some(arguments) = parse_arguments(std::env::args().skip(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    println!(
        "| Clients | Orders/s sent | Answered/s | Median ms | p99 ms | p99.9 ms | Max ms | \
         Sent late p99 ms | Unanswered | Kept up | Trades |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|");
    let mut sound = true;
    let folder = arguments
        .folder
        .join(format!("openbell-load-{}", std::process::id()));
    for &clients in &arguments.clients {
        for &rate in &arguments.rates {
            let settings = Settings {
                exchange: arguments.exchange.clone(),
                folder: folder.clone(),
                rate,
                clients,
                seconds: arguments.seconds,
                three_machines: arguments.three_machines,
            };
            match measure(&settings) {
                Ok(measured) => {
                    println!("{}", row(clients, rate, &measured));
                    if let Err(wrong) = &measured.checked {
                        eprintln!("check failed: {wrong}");
                        sound = false;
                    }
                    if measured.rejected > 0 {
                        eprintln!("{} orders were rejected", measured.rejected);
                        sound = false;
                    }
                }
                Err(error) => {
                    eprintln!("error at {clients} clients and {rate} a second: {error}");
                    sound = false;
                }
            }
        }
    }
    if let Err(error) = std::fs::remove_dir_all(&folder) {
        eprintln!("cannot remove {}: {error}", folder.display());
    }
    if sound {
        println!("every check passed");
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
