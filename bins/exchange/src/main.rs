use std::io::{self, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::process::ExitCode;

use openbell_exchange::{Config, Day, Options, Server, wall_clock};
use openbell_sequencer::OsDisk;

const USAGE: &str = "usage: openbell-exchange --config FILE --log FILE [--day YYYYMMDD] [--port N] \
                     [--feed-port N] [--fingerprints]";
const ORDERS_PORT: u16 = 7900;
const FEED_PORT: u16 = 7901;

struct Arguments {
    config: PathBuf,
    log: PathBuf,
    day: Day,
    port: u16,
    feed_port: u16,
    fingerprints: bool,
}

fn parse_arguments(mut words: impl Iterator<Item = String>) -> Option<Arguments> {
    let mut config = None;
    let mut log = None;
    let mut day = None;
    let mut port = ORDERS_PORT;
    let mut feed_port = FEED_PORT;
    let mut fingerprints = false;
    while let Some(word) = words.next() {
        match word.as_str() {
            "--config" => config = Some(PathBuf::from(words.next()?)),
            "--log" => log = Some(PathBuf::from(words.next()?)),
            "--day" => day = Some(Day::parse(&words.next()?)?),
            "--port" => port = words.next()?.parse().ok()?,
            "--feed-port" => feed_port = words.next()?.parse().ok()?,
            "--fingerprints" => fingerprints = true,
            _ => return None,
        }
    }
    Some(Arguments {
        config: config?,
        log: log?,
        day: day.unwrap_or_else(Day::today),
        port,
        feed_port,
        fingerprints,
    })
}

fn main() -> ExitCode {
    let Some(arguments) = parse_arguments(std::env::args().skip(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(arguments: Arguments) -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::load(&arguments.config)?;
    let options = Options {
        log: arguments.log,
        day: arguments.day,
        orders: TcpListener::bind((Ipv4Addr::LOCALHOST, arguments.port))?,
        feed: TcpListener::bind((Ipv4Addr::LOCALHOST, arguments.feed_port))?,
        clock: Box::new(wall_clock(arguments.day)),
        trace: arguments
            .fingerprints
            .then(|| Box::new(io::stdout()) as Box<dyn Write + Send>),
    };
    let server = Server::start(&OsDisk, config, options)?;
    let mut out = io::stdout();
    if server.discarded_bytes > 0 {
        writeln!(
            out,
            "cut {} bytes of an unfinished batch from the log",
            server.discarded_bytes
        )?;
    }
    writeln!(
        out,
        "replayed {} messages, state {:016x}",
        server.messages, server.fingerprint
    )?;
    writeln!(out, "orders on {}", server.orders)?;
    writeln!(out, "feed on {}", server.feed)?;
    writeln!(out, "session {}", server.session)?;
    out.flush()?;
    let error = server.wait();
    Err(format!("stopping, nothing more will be confirmed: {error}").into())
}
