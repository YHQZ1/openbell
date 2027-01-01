use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::time::Duration;

use openbell_engine::{Account, Command, Engine, Event};
use openbell_protocol::door::FIRST_ACCOUNT;
use openbell_protocol::itch::Symbol;
use serde::Deserialize;

const LOGIN_TIMEOUT_MS: u64 = 10_000;
const IDLE_TIMEOUT_MS: u64 = 15_000;
const LONGEST_USERNAME: usize = 6;
const LONGEST_PASSWORD: usize = 10;
const UNITS_IN_A_DOLLAR: u64 = 10_000;
pub(crate) const LAST_DOOR_ACCOUNT: u32 = 999_999;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    stocks: Vec<String>,
    accounts: Vec<AccountEntry>,
    feed: LoginEntry,
    door: Option<LoginEntry>,
    login_timeout_ms: Option<u64>,
    idle_timeout_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountEntry {
    id: u32,
    username: String,
    password: String,
    #[serde(default)]
    dollars: u64,
    #[serde(default)]
    shares: BTreeMap<String, u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginEntry {
    username: String,
    password: String,
}

pub(crate) struct Credential {
    username: String,
    password: String,
}

impl Credential {
    fn new(username: String, password: String) -> Result<Self, ConfigError> {
        let fits = |text: &str, most| {
            (1..=most).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_graphic())
        };
        if !fits(&username, LONGEST_USERNAME) {
            return Err(ConfigError::Username(username));
        }
        if !fits(&password, LONGEST_PASSWORD) {
            return Err(ConfigError::Password(username));
        }
        Ok(Self { username, password })
    }

    pub(crate) fn matches(&self, username: &[u8], password: &[u8]) -> bool {
        self.username.as_bytes().eq_ignore_ascii_case(username)
            & self.password.as_bytes().eq_ignore_ascii_case(password)
    }
}

pub struct Config {
    pub(crate) setup: Vec<Command>,
    pub(crate) accounts: Vec<(Account, Credential)>,
    pub(crate) feed: Credential,
    pub(crate) door: Option<Credential>,
    pub(crate) login_timeout: Duration,
    pub(crate) idle_timeout: Duration,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    Read(String),
    Syntax { line: usize, column: usize },
    Symbol(String),
    Username(String),
    Password(String),
    SameUsername(String),
    AccountNumber(u32),
    ReservedUsername(String),
    TooMuchMoney(u32),
    Timeout,
    Setup(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(f, "cannot read the config file: {error}"),
            Self::Syntax { line, column } => write!(
                f,
                "the config file is not as expected at line {line}, column {column}"
            ),
            Self::Symbol(symbol) => write!(
                f,
                "'{symbol}' is not a stock symbol of 1 to 8 capital letters or digits"
            ),
            Self::Username(username) => write!(
                f,
                "the username '{username}' must be 1 to {LONGEST_USERNAME} characters with no spaces"
            ),
            Self::Password(username) => write!(
                f,
                "the password for '{username}' must be 1 to {LONGEST_PASSWORD} characters with no spaces"
            ),
            Self::SameUsername(username) => {
                write!(f, "the username '{username}' is used twice, ignoring case")
            }
            Self::AccountNumber(account) => write!(
                f,
                "account {account} is not from 1 to {}",
                FIRST_ACCOUNT - 1
            ),
            Self::ReservedUsername(username) => write!(
                f,
                "the username '{username}' is kept for the account with that number"
            ),
            Self::TooMuchMoney(account) => {
                write!(f, "account {account} has too many dollars")
            }
            Self::Timeout => f.write_str("a timeout cannot be zero"),
            Self::Setup(refused) => write!(f, "the engine would refuse {refused}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    #[must_use]
    pub fn has_door(&self) -> bool {
        self.door.is_some()
    }

    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text =
            std::fs::read_to_string(path).map_err(|error| ConfigError::Read(error.to_string()))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let file: File = serde_json::from_str(text).map_err(|error| ConfigError::Syntax {
            line: error.line(),
            column: error.column(),
        })?;
        let login_timeout = timeout(file.login_timeout_ms, LOGIN_TIMEOUT_MS)?;
        let idle_timeout = timeout(file.idle_timeout_ms, IDLE_TIMEOUT_MS)?;

        let mut setup = Vec::new();
        for name in &file.stocks {
            setup.push(Command::AddStock {
                symbol: symbol(name)?,
            });
        }
        let mut accounts: Vec<(Account, Credential)> = Vec::new();
        for entry in file.accounts {
            if !(1..FIRST_ACCOUNT).contains(&entry.id) {
                return Err(ConfigError::AccountNumber(entry.id));
            }
            if door_account(entry.username.as_bytes()).is_some() {
                return Err(ConfigError::ReservedUsername(entry.username));
            }
            let account = Account(entry.id);
            let taken = accounts
                .iter()
                .any(|(_, other)| other.username.eq_ignore_ascii_case(&entry.username));
            if taken {
                return Err(ConfigError::SameUsername(entry.username));
            }
            setup.push(Command::OpenAccount { account });
            let amount = entry
                .dollars
                .checked_mul(UNITS_IN_A_DOLLAR)
                .ok_or(ConfigError::TooMuchMoney(entry.id))?;
            if amount > 0 {
                setup.push(Command::DepositCash { account, amount });
            }
            for (name, &shares) in &entry.shares {
                setup.push(Command::DepositShares {
                    account,
                    symbol: symbol(name)?,
                    shares,
                });
            }
            accounts.push((account, Credential::new(entry.username, entry.password)?));
        }
        setup.push(Command::OpenMarket);
        try_out(&setup)?;

        let door = file
            .door
            .map(|entry| Credential::new(entry.username, entry.password))
            .transpose()?;

        Ok(Self {
            door,
            setup,
            accounts,
            feed: Credential::new(file.feed.username, file.feed.password)?,
            login_timeout,
            idle_timeout,
        })
    }
}

fn timeout(given: Option<u64>, usual: u64) -> Result<Duration, ConfigError> {
    match given.unwrap_or(usual) {
        0 => Err(ConfigError::Timeout),
        millis => Ok(Duration::from_millis(millis)),
    }
}

fn symbol(name: &str) -> Result<Symbol, ConfigError> {
    let valid = (1..=8).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());
    if !valid {
        return Err(ConfigError::Symbol(name.to_owned()));
    }
    let mut symbol = [b' '; 8];
    symbol[..name.len()].copy_from_slice(name.as_bytes());
    Ok(Symbol(symbol))
}

pub(crate) fn door_account(username: &[u8]) -> Option<Account> {
    if username.first() == Some(&b'0') || !username.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let number = std::str::from_utf8(username).ok()?.parse().ok()?;
    (FIRST_ACCOUNT..=LAST_DOOR_ACCOUNT)
        .contains(&number)
        .then_some(Account(number))
}

pub(crate) fn try_out(setup: &[Command]) -> Result<(), ConfigError> {
    let mut engine = Engine::default();
    let mut events = Vec::new();
    for command in setup {
        engine.apply(0, command, &mut events);
    }
    for event in events {
        if let Event::Refused { command, reason } = event {
            return Err(ConfigError::Setup(format!("{command:?}: {reason:?}")));
        }
    }
    Ok(())
}
