use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use flate2::bufread::MultiGzDecoder;
use openbell_book::BookError;
use openbell_protocol::frame::FrameReader;
use openbell_protocol::itch;
use openbell_replay::{Market, Place};

const NANOS_PER_HOUR: u64 = 3_600_000_000_000;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [path] = args.as_slice() else {
        eprintln!("usage: openbell-replay <file.gz>");
        return ExitCode::from(2);
    };
    match run(path) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {path}: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(path: &str) -> io::Result<bool> {
    let gz = MultiGzDecoder::new(BufReader::with_capacity(1 << 20, File::open(path)?));
    let mut frames = FrameReader::new(BufReader::with_capacity(1 << 20, gz));

    let mut counts = [0u64; 256];
    let mut errors: BTreeMap<String, u64> = BTreeMap::new();
    let mut last_time = None;
    let mut market = Market::default();
    let start = Instant::now();

    let complete = loop {
        let frame = match frames.next_frame() {
            Ok(Some(frame)) => frame,
            Ok(None) => break true,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break false,
            Err(e) => return Err(e),
        };
        match itch::parse(frame) {
            Ok(message) => {
                counts[usize::from(frame[0])] += 1;
                let hour = message.timestamp / NANOS_PER_HOUR;
                if last_time.is_some_and(|last| last / NANOS_PER_HOUR < hour) {
                    println!("at {hour:02}:00   state {:016x}", market.fingerprint());
                }
                last_time = Some(message.timestamp);
                market.apply(&message);
            }
            Err(e) => *errors.entry(e.to_string()).or_default() += 1,
        }
    };
    let elapsed = start.elapsed();

    let total: u64 = counts.iter().sum();
    for (kind, count) in (0u8..=255).zip(counts).filter(|&(_, count)| count > 0) {
        println!("{}  {count:>12}", kind.escape_ascii());
    }
    println!(
        "decoded    {total} messages in {elapsed:.2?}, including decompression and book updates"
    );
    println!(
        "last time  {}",
        clock(Duration::from_nanos(last_time.unwrap_or_default()))
    );
    for (error, count) in &errors {
        println!("failed     {count} x {error}");
    }
    report(&market);
    if !complete {
        println!("warning    the file is cut off, so the day is incomplete");
    }
    Ok(complete && errors.is_empty() && market.stats().refused.is_empty())
}

fn report(market: &Market) {
    let stats = market.stats();
    println!(
        "changes    {} book changes, {} orders left",
        stats.changes,
        market.orders().count()
    );

    let first_in_line = stats.executions - stats.better_than_shown - stats.out_of_turn.count;
    let share = (first_in_line * 10_000)
        .checked_div(stats.executions)
        .map_or_else(String::new, |p| format!(" ({}.{:02}%)", p / 100, p % 100));
    println!(
        "priority   {first_in_line} of {} executions first in line{share}",
        stats.executions
    );
    println!(
        "           {} more at a better price than the order showed",
        stats.better_than_shown
    );
    println!(
        "           {} others{}",
        stats.out_of_turn.count,
        example(market, "one", stats.out_of_turn.first)
    );

    println!(
        "locked     {} changes left the best bid equal to the best ask{}",
        stats.locked.count,
        example(market, "one", stats.locked.first)
    );
    println!(
        "crossed    {} changes left the best bid above the best ask{}",
        stats.crossed.count,
        example(market, "one", stats.crossed.first)
    );
    println!(
        "stopped    {} changes left either while trading in the stock was stopped",
        stats.while_stopped
    );
    for refused in stats.refused.values() {
        println!(
            "refused    {} x {}",
            refused.count,
            match refused.error {
                BookError::UnknownOrder(_) => "unknown order",
                BookError::DuplicateOrder(_) => "duplicate order number",
                BookError::TooManyShares { .. } => "too many shares",
                BookError::ZeroShares(_) => "zero shares",
            }
        );
        println!(
            "           first {}: {}",
            location(market, refused.first),
            refused.error
        );
    }
    println!("state      {:016x}", market.fingerprint());
}

fn example(market: &Market, label: &str, place: Option<Place>) -> String {
    place.map_or_else(String::new, |place| {
        format!(", first {label} {}", location(market, place))
    })
}

fn location(market: &Market, place: Place) -> String {
    let stock = market.symbol(place.locate).map_or_else(
        || format!("stock {}", place.locate),
        |symbol| symbol.to_string(),
    );
    format!("in {stock} at {}", clock(Duration::from_nanos(place.time)))
}

fn clock(t: Duration) -> String {
    let s = t.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}
