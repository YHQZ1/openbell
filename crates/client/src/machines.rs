use std::fmt;
use std::net::SocketAddr;
use std::str::FromStr;
use std::time::Duration;

use serde::{Deserialize, Deserializer, de};

const ANSWER_AMONG_SEVERAL: Duration = Duration::from_secs(1);
const SILENCE_AMONG_SEVERAL: Duration = Duration::from_secs(3);
const BETWEEN_ROUNDS: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machines {
    addresses: Vec<SocketAddr>,
    at: usize,
    failed_in_a_row: usize,
}

impl Machines {
    #[must_use]
    pub fn address(&self) -> SocketAddr {
        self.addresses[self.at]
    }

    #[must_use]
    pub fn several(&self) -> bool {
        self.addresses.len() > 1
    }

    #[must_use]
    pub fn answer_within(&self, alone: Duration) -> Duration {
        if self.several() {
            ANSWER_AMONG_SEVERAL.min(alone)
        } else {
            alone
        }
    }

    #[must_use]
    pub fn silent_after(&self, alone: Duration) -> Duration {
        if self.several() {
            SILENCE_AMONG_SEVERAL.min(alone)
        } else {
            alone
        }
    }

    pub fn found(&mut self) {
        self.failed_in_a_row = 0;
    }

    pub fn try_next(&mut self, alone: Duration) -> Duration {
        if !self.several() {
            return alone;
        }
        self.at = (self.at + 1) % self.addresses.len();
        self.failed_in_a_row += 1;
        if self.failed_in_a_row < self.addresses.len() {
            return Duration::ZERO;
        }
        self.failed_in_a_row = 0;
        BETWEEN_ROUNDS
    }

    #[must_use]
    pub fn again_after_losing(&self, alone: Duration) -> Duration {
        if self.several() {
            BETWEEN_ROUNDS
        } else {
            alone
        }
    }
}

impl From<SocketAddr> for Machines {
    fn from(address: SocketAddr) -> Self {
        Self {
            addresses: vec![address],
            at: 0,
            failed_in_a_row: 0,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct NotAnAddressList;

impl fmt::Display for NotAnAddressList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("expected HOST:PORT, or several of them with commas between")
    }
}

impl std::error::Error for NotAnAddressList {}

impl FromStr for Machines {
    type Err = NotAnAddressList;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let addresses = text
            .split(',')
            .map(str::parse)
            .collect::<Result<Vec<SocketAddr>, _>>()
            .map_err(|_| NotAnAddressList)?;
        Ok(Self {
            addresses,
            at: 0,
            failed_in_a_row: 0,
        })
    }
}

impl<'de> Deserialize<'de> for Machines {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        String::deserialize(from)?
            .parse()
            .map_err(de::Error::custom)
    }
}
