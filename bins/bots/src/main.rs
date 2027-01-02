use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use openbell_bots::{ExchangeConfig, Options, Plan, Team, load, run};
use openbell_client::Machines;

const USAGE: &str = "usage: openbell-bots prepare --market FILE --config FILE
       openbell-bots run --market FILE --config FILE [--orders ADDRESS[,..]] [--feed ADDRESS[,..]]
                         [--report SECONDS] [--seconds SECONDS]";
const ORDERS_PORT: u16 = 7900;
const FEED_PORT: u16 = 7901;
const REPORT_EVERY: Duration = Duration::from_secs(10);

enum Task {
    Prepare,
    Run,
}

struct Arguments {
    task: Task,
    market: PathBuf,
    config: PathBuf,
    options: Options,
}

fn parse_arguments(mut words: impl Iterator<Item = String>) -> Option<Arguments> {
    let task = match words.next()?.as_str() {
        "prepare" => Task::Prepare,
        "run" => Task::Run,
        _ => return None,
    };
    let local = |port| Machines::from(SocketAddr::from((Ipv4Addr::LOCALHOST, port)));
    let mut market = None;
    let mut config = None;
    let mut options = Options {
        orders: local(ORDERS_PORT),
        feed: local(FEED_PORT),
        report_every: Some(REPORT_EVERY),
        run_for: None,
    };
    while let Some(word) = words.next() {
        let value = words.next()?;
        match word.as_str() {
            "--market" => market = Some(PathBuf::from(value)),
            "--config" => config = Some(PathBuf::from(value)),
            "--orders" => options.orders = value.parse().ok()?,
            "--feed" => options.feed = value.parse().ok()?,
            "--report" => {
                let seconds: u64 = value.parse().ok()?;
                options.report_every = (seconds > 0).then(|| Duration::from_secs(seconds));
            }
            "--seconds" => options.run_for = Some(Duration::from_secs(value.parse().ok()?)),
            _ => return None,
        }
    }
    Some(Arguments {
        task,
        market: market?,
        config: config?,
        options,
    })
}

fn main() -> ExitCode {
    let Some(arguments) = parse_arguments(std::env::args().skip(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match perform(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn perform(arguments: &Arguments) -> Result<(), Box<dyn std::error::Error>> {
    let plan: Plan = load(&arguments.market)?;
    match arguments.task {
        Task::Prepare => ExchangeConfig::for_plan(&plan)?.write_new(&arguments.config)?,
        Task::Run => {
            let team = Team::new(&plan, &load(&arguments.config)?)?;
            let never = AtomicBool::new(false);
            let outcome = run(team, &arguments.options, &never, &mut io::stdout())?;
            println!("finished: {}", outcome.health);
        }
    }
    Ok(())
}
