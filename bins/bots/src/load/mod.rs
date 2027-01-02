mod check;
mod cluster;
mod drive;
mod exchange;
mod timing;

use std::fmt;
use std::io;
use std::path::PathBuf;

pub use check::{Heard, check};
pub use drive::{STOCKS, accounts, order};
pub use exchange::Exchange;
pub use timing::{Answers, Percentiles, Timetable, due_after};

#[derive(Debug)]
pub struct LoadError(pub String);

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LoadError {}

impl From<io::Error> for LoadError {
    fn from(error: io::Error) -> Self {
        Self(error.to_string())
    }
}

pub struct Settings {
    pub exchange: PathBuf,
    pub folder: PathBuf,
    pub rate: u64,
    pub clients: u32,
    pub seconds: u64,
    pub three_machines: bool,
}

#[derive(Debug)]
pub struct Measurement {
    pub sent: u64,
    pub answered: u64,
    pub rejected: u64,
    pub answered_a_second: u64,
    pub delay: Percentiles,
    pub sent_late: Percentiles,
    pub trades: u64,
    pub checked: Result<(), String>,
}

pub fn measure(settings: &Settings) -> Result<Measurement, LoadError> {
    drive::measure(settings)
}
