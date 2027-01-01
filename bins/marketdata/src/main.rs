use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::process::ExitCode;

use openbell_marketdata::{
    Arguments, MAX_VIEWERS, Settings, check, parse_arguments, recording_date, serve,
};
use tokio::net::TcpListener;

const USAGE: &str = "usage: openbell-marketdata <file.gz> [--from HH:MM[:SS]] [--port N]";

#[tokio::main]
async fn main() -> ExitCode {
    let Some(arguments) = parse_arguments(std::env::args().skip(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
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

async fn run(arguments: Arguments) -> io::Result<()> {
    let Arguments { path, start, port } = arguments;
    check(&path)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let address = listener.local_addr()?;
    writeln!(io::stdout(), "listening on ws://{address}/ws")?;
    let date = recording_date(&path);
    let settings = Settings {
        path,
        start,
        date,
        viewers: MAX_VIEWERS,
    };
    serve(listener, settings).await
}
