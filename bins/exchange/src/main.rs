use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, ToSocketAddrs};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use openbell_exchange::{
    Clock, Cluster, Config, Options, Server, clock_from, parse_time, wall_clock,
};
use openbell_raft::Id;
use openbell_sequencer::OsDisk;

const USAGE: &str = "usage: openbell-exchange --config FILE --logs DIR [--now YYYYMMDDTHHMMSS] \
                     [--port N] [--feed-port N] [--door-port N] [--fingerprints] \
                     [--machine A|B|C --machines HOST:PORT,HOST:PORT,HOST:PORT \
                     [--status-port N]]";
const ORDERS_PORT: u16 = 7900;
const FEED_PORT: u16 = 7901;
const DOOR_PORT: u16 = 7902;

struct Arguments {
    config: PathBuf,
    logs: PathBuf,
    now: Option<u64>,
    port: u16,
    feed_port: u16,
    door_port: u16,
    fingerprints: bool,
    machine: Option<(Id, [SocketAddr; 3])>,
    status_port: Option<u16>,
}

fn parse_machine(name: &str) -> Option<Id> {
    Id::ALL
        .into_iter()
        .find(|id| format!("{id:?}").eq_ignore_ascii_case(name))
}

fn parse_machines(list: &str) -> Option<[SocketAddr; 3]> {
    let addresses: Vec<SocketAddr> = list
        .split(',')
        .map(|address| address.to_socket_addrs().ok()?.next())
        .collect::<Option<_>>()?;
    let [a, b, c] = addresses[..] else {
        return None;
    };
    (a != b && b != c && a != c).then_some([a, b, c])
}

fn parse_arguments(mut words: impl Iterator<Item = String>) -> Option<Arguments> {
    let mut config = None;
    let mut logs = None;
    let mut now = None;
    let mut port = ORDERS_PORT;
    let mut feed_port = FEED_PORT;
    let mut door_port = DOOR_PORT;
    let mut fingerprints = false;
    let mut machine = None;
    let mut machines = None;
    let mut status_port = None;
    while let Some(word) = words.next() {
        match word.as_str() {
            "--config" => config = Some(PathBuf::from(words.next()?)),
            "--logs" => logs = Some(PathBuf::from(words.next()?)),
            "--now" => now = Some(parse_time(&words.next()?)?),
            "--port" => port = words.next()?.parse().ok()?,
            "--feed-port" => feed_port = words.next()?.parse().ok()?,
            "--door-port" => door_port = words.next()?.parse().ok()?,
            "--fingerprints" => fingerprints = true,
            "--machine" => machine = Some(parse_machine(&words.next()?)?),
            "--machines" => machines = Some(parse_machines(&words.next()?)?),
            "--status-port" => status_port = Some(words.next()?.parse().ok()?),
            _ => return None,
        }
    }
    let machine = match (machine, machines) {
        (Some(machine), Some(machines)) => Some((machine, machines)),
        (None, None) if status_port.is_none() => None,
        _ => return None,
    };
    Some(Arguments {
        config: config?,
        logs: logs?,
        now,
        port,
        feed_port,
        door_port,
        fingerprints,
        machine,
        status_port,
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
    let clock: Clock = match arguments.now {
        Some(now) => Box::new(clock_from(now)),
        None => Box::new(wall_clock()),
    };
    let door = if config.has_door() {
        Some(TcpListener::bind((
            Ipv4Addr::LOCALHOST,
            arguments.door_port,
        ))?)
    } else {
        None
    };
    let cluster = match arguments.machine {
        Some((machine, addresses)) => Some(Cluster {
            machine,
            listener: TcpListener::bind(addresses[machine.index()])?,
            addresses,
            status: arguments
                .status_port
                .map(|port| TcpListener::bind((Ipv4Addr::LOCALHOST, port)))
                .transpose()?,
            notices: Arc::new(|notice: &str| {
                let _nobody_reading = writeln!(io::stdout(), "{notice}");
            }),
        }),
        None => None,
    };
    let options = Options {
        logs: arguments.logs,
        orders: TcpListener::bind((Ipv4Addr::LOCALHOST, arguments.port))?,
        feed: TcpListener::bind((Ipv4Addr::LOCALHOST, arguments.feed_port))?,
        door,
        clock,
        trace: arguments
            .fingerprints
            .then(|| Box::new(io::stdout()) as Box<dyn Write + Send>),
        cluster,
    };
    let server = Server::start(OsDisk, config, options)?;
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
    if let Some(door) = server.door {
        writeln!(out, "door on {door}")?;
    }
    if let Some(status) = server.status {
        writeln!(out, "status on {status}")?;
    }
    writeln!(out, "session {}", server.session)?;
    out.flush()?;
    let error = server.wait();
    Err(format!("stopping, nothing more will be confirmed: {error}").into())
}
