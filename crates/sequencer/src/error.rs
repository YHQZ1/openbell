use std::fmt;
use std::io;

use crate::ballot::Ballot;
use crate::format::{Header, MAX_BATCH, MAX_ENTRY};

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Locked,
    NotALog,
    UnknownFormat(u16),
    WrongHeader { found: Header },
    Damaged { offset: u64, number: u64 },
    Unusable,
    EmptyBatch,
    EntryTooLarge,
    BatchTooLarge,
    OutOfNumbers,
    NotNext { next: u64 },
    StaleTerm { end: u64 },
    TimeWentBack,
    NotABatchStart,
    BallotRefused { saved: Ballot },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "disk error: {error}"),
            Self::Locked => f.write_str("another process has the log open"),
            Self::NotALog => f.write_str("not a log file, or its header is damaged"),
            Self::UnknownFormat(version) => write!(f, "unknown log format {version}"),
            Self::WrongHeader { found } => write!(
                f,
                "the log is for trading day {} and rules version {}",
                found.trading_day, found.rules_version
            ),
            Self::Damaged { offset, number } => write!(
                f,
                "the log is damaged at byte {offset}, in the batch that starts with message {number}"
            ),
            Self::Unusable => f.write_str("the log is unusable after a disk error"),
            Self::EmptyBatch => f.write_str("a batch needs at least one entry"),
            Self::EntryTooLarge => write!(f, "an entry is larger than {MAX_ENTRY} bytes"),
            Self::BatchTooLarge => write!(f, "a batch is larger than {MAX_BATCH} bytes"),
            Self::OutOfNumbers => f.write_str("no message numbers are left"),
            Self::NotNext { next } => {
                write!(f, "the next message of the log is number {next}")
            }
            Self::StaleTerm { end } => {
                write!(
                    f,
                    "the term is zero, or lower than {end} at the end of the log"
                )
            }
            Self::TimeWentBack => f.write_str("a time is earlier than the one before it"),
            Self::NotABatchStart => f.write_str("no batch of this file starts with that message"),
            Self::BallotRefused { saved } => write!(
                f,
                "the ballot would take back the saved term {} or its vote",
                saved.term
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
