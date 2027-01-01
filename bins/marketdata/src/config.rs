use std::fmt;
use std::io;
use std::path::Path;

use openbell_client::Login;
use serde::Deserialize;

#[derive(Debug)]
pub enum ConfigError {
    Read(io::Error),
    Syntax { line: usize, column: usize },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(error) => write!(f, "cannot read the exchange's config: {error}"),
            Self::Syntax { line, column } => write!(
                f,
                "the exchange's config is not as expected at line {line}, column {column}"
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

pub fn feed_login(path: &Path) -> Result<Login, ConfigError> {
    #[derive(Deserialize)]
    struct File {
        feed: Login,
    }
    let text = std::fs::read_to_string(path).map_err(ConfigError::Read)?;
    let file: File = serde_json::from_str(&text).map_err(|error| ConfigError::Syntax {
        line: error.line(),
        column: error.column(),
    })?;
    Ok(file.feed)
}
