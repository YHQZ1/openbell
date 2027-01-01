use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use flate2::bufread::MultiGzDecoder;
use openbell_protocol::frame::FrameReader;
use openbell_protocol::itch;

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
    let mut last_time = 0;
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
                last_time = message.timestamp;
            }
            Err(e) => *errors.entry(e.to_string()).or_default() += 1,
        }
    };
    let elapsed = start.elapsed();

    let total: u64 = counts.iter().sum();
    for (kind, count) in (0u8..=255).zip(counts).filter(|&(_, count)| count > 0) {
        println!("{}  {count:>12}", kind.escape_ascii());
    }
    println!("decoded    {total} messages in {elapsed:.2?}, including decompression");
    println!("last time  {}", clock(Duration::from_nanos(last_time)));
    for (error, count) in &errors {
        println!("failed     {count} x {error}");
    }
    if !complete {
        println!("warning    the file is cut off, so the day is incomplete");
    }
    Ok(complete && errors.is_empty())
}

fn clock(t: Duration) -> String {
    let s = t.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}
