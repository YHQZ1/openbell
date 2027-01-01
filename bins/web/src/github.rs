use std::fmt;
use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, USER_AGENT};
use reqwest::{RequestBuilder, redirect};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::config::GitHubConfig;
use crate::secret::percent_encode;

const PATIENCE: Duration = Duration::from_secs(10);
const AGENT: &str = "openbell";

#[derive(Debug)]
pub(crate) enum GitHubError {
    Unreachable,
    Status(u16),
    Unreadable,
    Refused,
}

impl fmt::Display for GitHubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable => f.write_str("GitHub cannot be reached"),
            Self::Status(status) => write!(f, "GitHub answered with status {status}"),
            Self::Unreadable => f.write_str("GitHub's answer cannot be read"),
            Self::Refused => f.write_str("GitHub did not give a token"),
        }
    }
}

#[derive(Deserialize)]
struct Token {
    access_token: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct User {
    pub(crate) id: i64,
    pub(crate) login: String,
}

pub(crate) struct GitHub {
    config: GitHubConfig,
    redirect_uri: String,
    client: reqwest::Client,
}

impl GitHub {
    pub(crate) fn new(config: GitHubConfig, origin: &str) -> Result<Self, reqwest::Error> {
        Ok(Self {
            config,
            redirect_uri: format!("{origin}/auth/callback"),
            client: reqwest::Client::builder()
                .timeout(PATIENCE)
                .redirect(redirect::Policy::none())
                .build()?,
        })
    }

    pub(crate) fn authorize_url(&self, state: &str, challenge: &str) -> String {
        format!(
            "{}?client_id={}&redirect_uri={}&state={}&code_challenge={}&code_challenge_method=S256",
            self.config.authorize_url,
            percent_encode(&self.config.client_id),
            percent_encode(&self.redirect_uri),
            percent_encode(state),
            percent_encode(challenge),
        )
    }

    pub(crate) async fn user(&self, code: &str, verifier: &str) -> Result<User, GitHubError> {
        let form = [
            ("client_id", self.config.client_id.as_str()),
            ("client_secret", self.config.client_secret.as_str()),
            ("code", code),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("code_verifier", verifier),
        ]
        .map(|(name, value)| format!("{name}={}", percent_encode(value)))
        .join("&");
        let token: Token = read(
            self.client
                .post(&self.config.token_url)
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(ACCEPT, "application/json")
                .header(USER_AGENT, AGENT)
                .body(form),
        )
        .await?;
        let token = token.access_token.ok_or(GitHubError::Refused)?;
        read(
            self.client
                .get(&self.config.user_url)
                .header(ACCEPT, "application/vnd.github+json")
                .header(USER_AGENT, AGENT)
                .header(AUTHORIZATION, format!("Bearer {token}")),
        )
        .await
    }
}

async fn read<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, GitHubError> {
    let response = request.send().await.map_err(|_| GitHubError::Unreachable)?;
    let status = response.status();
    if !status.is_success() {
        return Err(GitHubError::Status(status.as_u16()));
    }
    let body = response
        .bytes()
        .await
        .map_err(|_| GitHubError::Unreachable)?;
    serde_json::from_slice(&body).map_err(|_| GitHubError::Unreadable)
}
