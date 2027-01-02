use std::fmt;
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use openbell_client::Machines;
use serde::Deserialize;

const LONGEST_USERNAME: usize = 6;
const LONGEST_PASSWORD: usize = 10;
const SESSION_SECONDS: u64 = 7 * 86_400;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    port: u16,
    origin: String,
    database: String,
    github: GitHubConfig,
    door: LinkConfig,
    feed: LinkConfig,
    session_seconds: Option<u64>,
    status: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GitHubConfig {
    pub(crate) client_id: String,
    pub(crate) client_secret: String,
    pub(crate) authorize_url: String,
    pub(crate) token_url: String,
    pub(crate) user_url: String,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LinkConfig {
    pub(crate) address: Machines,
    pub(crate) username: String,
    pub(crate) password: String,
}

pub struct Config {
    pub port: u16,
    pub(crate) origin: String,
    pub(crate) secure_cookies: bool,
    pub(crate) database: String,
    pub(crate) github: GitHubConfig,
    pub(crate) door: LinkConfig,
    pub(crate) feed: LinkConfig,
    pub(crate) session: Duration,
    pub(crate) status: Option<[SocketAddr; 3]>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    Read(String),
    Syntax { line: usize, column: usize },
    Empty(&'static str),
    Origin,
    GitHubUrl(&'static str),
    Login(&'static str),
    SessionLength,
    Status,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(f, "cannot read the config file: {error}"),
            Self::Syntax { line, column } => write!(
                f,
                "the config file is not as expected at line {line}, column {column}"
            ),
            Self::Empty(name) => write!(f, "'{name}' is empty in the config file"),
            Self::Origin => f.write_str(
                "'origin' must look like http://127.0.0.1:7910, with no path. Plain http is \
                 allowed only for this machine",
            ),
            Self::GitHubUrl(name) => write!(
                f,
                "'github.{name}' must start with https://, or point at this machine"
            ),
            Self::Login(name) => write!(
                f,
                "'{name}' needs a username of 1 to {LONGEST_USERNAME} characters and a password \
                 of 1 to {LONGEST_PASSWORD}, with no spaces"
            ),
            Self::SessionLength => f.write_str("'session_seconds' cannot be zero"),
            Self::Status => f.write_str(
                "'status' must be three different addresses with commas between, such as \
                 127.0.0.1:7903,127.0.0.1:7923,127.0.0.1:7943",
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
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
        for (name, value) in [
            ("database", &file.database),
            ("github.client_id", &file.github.client_id),
            ("github.client_secret", &file.github.client_secret),
        ] {
            if value.is_empty() {
                return Err(ConfigError::Empty(name));
            }
        }
        let local = local_origin(&file.origin).ok_or(ConfigError::Origin)?;
        for (name, url) in [
            ("authorize_url", &file.github.authorize_url),
            ("token_url", &file.github.token_url),
            ("user_url", &file.github.user_url),
        ] {
            let here = url
                .strip_prefix("http://")
                .and_then(|rest| rest.split('/').next())
                .is_some_and(this_machine);
            if !here && !url.starts_with("https://") {
                return Err(ConfigError::GitHubUrl(name));
            }
        }
        for (name, link) in [("door", &file.door), ("feed", &file.feed)] {
            let fits = |text: &str, most| {
                (1..=most).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_graphic())
            };
            if !fits(&link.username, LONGEST_USERNAME) || !fits(&link.password, LONGEST_PASSWORD) {
                return Err(ConfigError::Login(name));
            }
        }
        let session = file.session_seconds.unwrap_or(SESSION_SECONDS);
        if session == 0 {
            return Err(ConfigError::SessionLength);
        }
        let status = file.status.as_deref().map(three).transpose()?;
        Ok(Self {
            status,
            port: file.port,
            origin: file.origin,
            secure_cookies: !local,
            database: file.database,
            github: file.github,
            door: file.door,
            feed: file.feed,
            session: Duration::from_secs(session),
        })
    }
}

fn three(list: &str) -> Result<[SocketAddr; 3], ConfigError> {
    let addresses: Vec<SocketAddr> = list
        .split(',')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .map_err(|_| ConfigError::Status)?;
    match addresses[..] {
        [a, b, c] if a != b && b != c && a != c => Ok([a, b, c]),
        _ => Err(ConfigError::Status),
    }
}

fn this_machine(authority: &str) -> bool {
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => (host, Some(port)),
        _ => (authority, None),
    };
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
        && port.is_none_or(|port| port.parse::<u16>().is_ok())
}

fn local_origin(origin: &str) -> Option<bool> {
    let (secure, authority) = origin
        .strip_prefix("https://")
        .map(|rest| (true, rest))
        .or_else(|| origin.strip_prefix("http://").map(|rest| (false, rest)))?;
    let plain = !authority.is_empty()
        && authority
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b));
    let local = this_machine(authority);
    (plain && (secure || local)).then_some(local)
}
