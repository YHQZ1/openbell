use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::ExitCode;

use openbell_web::{Config, serve};
use tokio::net::TcpListener;

const USAGE: &str = "usage: openbell-web --config FILE";

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let mut words = std::env::args().skip(1);
    let path = match (words.next().as_deref(), words.next(), words.next()) {
        (Some("--config"), Some(path), None) => PathBuf::from(path),
        _ => return Err(USAGE.to_owned()),
    };
    let config = Config::load(&path).map_err(|error| error.to_string())?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, config.port))
        .await
        .map_err(|error| format!("cannot listen on port {}: {error}", config.port))?;
    let address = listener.local_addr().map_err(|error| error.to_string())?;
    println!("listening on http://{address}");
    serve(listener, config)
        .await
        .map_err(|error| error.to_string())
}
