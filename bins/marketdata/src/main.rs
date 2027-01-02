use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::process::ExitCode;

use openbell_marketdata::{
    Arguments, LIVE_VIEWERS, Live, LiveArguments, MAX_VIEWERS, Settings, check, feed_login,
    parse_arguments, parse_live_arguments, recording_date, serve, serve_live,
};
use tokio::net::TcpListener;

const USAGE: &str = "usage: openbell-marketdata <file.gz> [--from HH:MM[:SS]] [--port N]
       openbell-marketdata --live --config FILE [--feed ADDRESS[,..]] [--port N]";

#[tokio::main]
async fn main() -> ExitCode {
    let mut words = std::env::args().skip(1).peekable();
    if words.next_if(|word| word == "--live").is_some() {
        return match parse_live_arguments(words) {
            Some(arguments) => report(run_live(arguments).await),
            None => usage(),
        };
    }
    let Some(arguments) = parse_arguments(words) else {
        return usage();
    };
    let path = arguments.path.display().to_string();
    match run(arguments).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {path}: {error}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn report(result: Result<(), Box<dyn std::error::Error>>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn listen(port: u16) -> io::Result<TcpListener> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let address = listener.local_addr()?;
    writeln!(io::stdout(), "listening on ws://{address}/ws")?;
    Ok(listener)
}

async fn run_live(arguments: LiveArguments) -> Result<(), Box<dyn std::error::Error>> {
    let login = feed_login(&arguments.config)?;
    let listener = listen(arguments.port).await?;
    let live = Live::follow(arguments.feed, login);
    serve_live(listener, live, LIVE_VIEWERS).await?;
    Ok(())
}

async fn run(arguments: Arguments) -> io::Result<()> {
    let Arguments { path, start, port } = arguments;
    check(&path)?;
    let listener = listen(port).await?;
    let date = recording_date(&path);
    let settings = Settings {
        path,
        start,
        date,
        viewers: MAX_VIEWERS,
    };
    serve(listener, settings).await
}
