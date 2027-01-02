#![deny(clippy::arithmetic_side_effects, clippy::float_arithmetic)]

mod api;
mod config;
mod db;
mod desk;
mod door;
mod feed;
mod github;
mod json;
mod link;
mod live;
pub mod machines;
pub mod portfolio;
pub mod price;
mod secret;
pub mod throttle;

use std::fmt;
use std::io::{self, Write};

pub use config::{Config, ConfigError};
use tokio::net::TcpListener;

#[derive(Debug)]
pub enum Error {
    Database(sqlx::Error),
    Migration(sqlx::migrate::MigrateError),
    Client(reqwest::Error),
    Network(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database: {error}"),
            Self::Migration(error) => write!(f, "database migration: {error}"),
            Self::Client(error) => write!(f, "cannot set up the HTTP client: {error}"),
            Self::Network(error) => write!(f, "network: {error}"),
        }
    }
}

impl std::error::Error for Error {}

pub async fn serve(listener: TcpListener, config: Config) -> Result<(), Error> {
    let pool = db::open(&config.database).await?;
    let app = api::App::start(config, pool)?;
    axum::serve(listener, api::router(app))
        .await
        .map_err(Error::Network)
}

pub(crate) fn say(line: &str) {
    let _written = writeln!(io::stderr(), "{line}");
}
