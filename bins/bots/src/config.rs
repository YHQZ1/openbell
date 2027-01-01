use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use openbell_client::Login;
use openbell_protocol::itch::Symbol;
use serde::{Deserialize, Serialize};

use crate::bot::{Bot, Strategy};
use crate::maker::Maker;
use crate::portfolio::Portfolio;
use crate::taker::Taker;

const UNITS_IN_A_CENT: u64 = 100;
const UNITS_IN_A_DOLLAR: u64 = 10_000;
const PASSWORD_LENGTH: usize = 10;
const PASSWORD_LETTERS: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
const FEED_USERNAME: &str = "feed";
const DOOR_USERNAME: &str = "web";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Maker,
    Taker,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stock {
    pub symbol: String,
    pub price_cents: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trader {
    pub name: String,
    pub role: Role,
    pub dollars: u64,
    pub shares_of_each: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub seed: u64,
    pub stocks: Vec<Stock>,
    pub bots: Vec<Trader>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub id: u32,
    pub username: String,
    pub password: String,
    pub dollars: u64,
    pub shares: BTreeMap<String, u64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExchangeConfig {
    pub stocks: Vec<String>,
    pub accounts: Vec<Account>,
    pub feed: Login,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door: Option<Login>,
}

#[derive(Debug)]
pub enum ConfigError {
    File(io::Error),
    Syntax(serde_json::Error),
    Symbol(String),
    NoAccount(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(error) => write!(f, "cannot read or write a config file: {error}"),
            Self::Syntax(error) => write!(f, "a config file is not as expected: {error}"),
            Self::Symbol(symbol) => write!(f, "'{symbol}' is not a symbol of 1 to 8 characters"),
            Self::NoAccount(name) => {
                write!(f, "the exchange config has no account for the bot '{name}'")
            }
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<io::Error> for ConfigError {
    fn from(error: io::Error) -> Self {
        Self::File(error)
    }
}

impl From<serde_json::Error> for ConfigError {
    fn from(error: serde_json::Error) -> Self {
        Self::Syntax(error)
    }
}

pub fn symbol(name: &str) -> Result<Symbol, ConfigError> {
    let mut symbol = [b' '; 8];
    symbol
        .get_mut(..name.len())
        .filter(|_| !name.is_empty())
        .ok_or_else(|| ConfigError::Symbol(name.to_owned()))?
        .copy_from_slice(name.as_bytes());
    Ok(Symbol(symbol))
}

pub fn load<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, ConfigError> {
    Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
}

pub fn password() -> io::Result<String> {
    let mut random = [0; PASSWORD_LENGTH];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    Ok(random
        .iter()
        .map(|&byte| char::from(PASSWORD_LETTERS[usize::from(byte) % PASSWORD_LETTERS.len()]))
        .collect())
}

impl ExchangeConfig {
    pub fn for_plan(plan: &Plan) -> Result<Self, ConfigError> {
        let mut accounts = Vec::new();
        for (id, trader) in (1..).zip(&plan.bots) {
            accounts.push(Account {
                id,
                username: trader.name.clone(),
                password: password()?,
                dollars: trader.dollars,
                shares: plan
                    .stocks
                    .iter()
                    .map(|stock| (stock.symbol.clone(), trader.shares_of_each))
                    .collect(),
            });
        }
        Ok(Self {
            stocks: plan
                .stocks
                .iter()
                .map(|stock| stock.symbol.clone())
                .collect(),
            accounts,
            feed: Login {
                username: FEED_USERNAME.into(),
                password: password()?,
            },
            door: Some(Login {
                username: DOOR_USERNAME.into(),
                password: password()?,
            }),
        })
    }

    pub fn write_new(&self, path: &Path) -> Result<(), ConfigError> {
        let text = serde_json::to_string_pretty(self)?;
        let mut file = File::options().write(true).create_new(true).open(path)?;
        file.write_all(text.as_bytes())?;
        Ok(())
    }
}

pub struct Member {
    pub name: String,
    pub login: Login,
    pub bot: Bot,
}

pub struct Team {
    pub members: Vec<Member>,
    pub feed: Login,
    pub symbols: BTreeSet<Symbol>,
}

impl Team {
    pub fn new(plan: &Plan, exchange: &ExchangeConfig) -> Result<Self, ConfigError> {
        let mut stocks = Vec::new();
        for stock in &plan.stocks {
            let reference = stock.price_cents.saturating_mul(UNITS_IN_A_CENT);
            stocks.push((symbol(&stock.symbol)?, reference, stock.symbol.as_str()));
        }
        let mut members = Vec::new();
        for trader in &plan.bots {
            let account = exchange
                .accounts
                .iter()
                .find(|account| account.username == trader.name)
                .ok_or_else(|| ConfigError::NoAccount(trader.name.clone()))?;
            let mut held = BTreeMap::new();
            for (name, &shares) in &account.shares {
                held.insert(symbol(name)?, shares);
            }
            let seed = plan
                .seed
                .wrapping_mul(1_000_003)
                .wrapping_add(u64::from(account.id));
            let usual = |name: &str| account.shares.get(name).copied().unwrap_or(0);
            let strategy = match trader.role {
                Role::Maker => Strategy::Maker(Maker::new(
                    seed,
                    stocks
                        .iter()
                        .map(|&(symbol, reference, name)| (symbol, reference, usual(name))),
                )),
                Role::Taker => Strategy::Taker(Taker::new(
                    seed,
                    stocks
                        .iter()
                        .map(|&(symbol, _, name)| (symbol, usual(name))),
                )),
            };
            let cash = account.dollars.saturating_mul(UNITS_IN_A_DOLLAR);
            members.push(Member {
                name: trader.name.clone(),
                login: Login {
                    username: account.username.clone(),
                    password: account.password.clone(),
                },
                bot: Bot::new(Portfolio::new(cash, held), strategy),
            });
        }
        Ok(Self {
            members,
            feed: exchange.feed.clone(),
            symbols: stocks.into_iter().map(|(symbol, ..)| symbol).collect(),
        })
    }
}
