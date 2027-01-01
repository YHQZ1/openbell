use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;

pub(crate) const CLIENT_ID: &str = "pretend-client";
pub(crate) const CLIENT_SECRET: &str = "pretend-secret-never-log-me";

#[derive(Clone)]
struct Grant {
    user: (i64, String),
    challenge: String,
    redirect_uri: String,
}

#[derive(Default)]
struct Inner {
    user: (i64, String),
    refuses: bool,
    codes: BTreeMap<String, Grant>,
    tokens: BTreeMap<String, (i64, String)>,
    issued: u32,
    asked: Vec<BTreeMap<String, String>>,
}

#[derive(Clone)]
pub(crate) struct GitHub {
    pub(crate) url: String,
    inner: Arc<Mutex<Inner>>,
}

impl GitHub {
    pub(crate) async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let github = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            inner: Arc::default(),
        };
        let router = Router::new()
            .route("/login/oauth/authorize", get(authorize))
            .route("/login/oauth/access_token", post(token))
            .route("/user", get(user))
            .with_state(github.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        github
    }

    pub(crate) fn next_user(&self, id: i64, login: &str) {
        self.inner.lock().unwrap().user = (id, login.to_owned());
    }

    pub(crate) fn refuse(&self, refuses: bool) {
        self.inner.lock().unwrap().refuses = refuses;
    }

    pub(crate) fn asked(&self) -> Vec<BTreeMap<String, String>> {
        self.inner.lock().unwrap().asked.clone()
    }

    pub(crate) fn secrets(&self) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        inner
            .codes
            .keys()
            .chain(inner.tokens.keys())
            .cloned()
            .chain([CLIENT_SECRET.to_owned()])
            .collect()
    }
}

async fn authorize(
    State(github): State<GitHub>,
    Query(asked): Query<BTreeMap<String, String>>,
) -> impl IntoResponse {
    let mut inner = github.inner.lock().unwrap();
    inner.asked.push(asked.clone());
    let redirect = asked["redirect_uri"].clone();
    let state = &asked["state"];
    let location = if inner.refuses {
        format!("{redirect}?error=access_denied&state={state}")
    } else {
        inner.issued += 1;
        let code = format!("code-{}", inner.issued);
        let grant = Grant {
            user: inner.user.clone(),
            challenge: asked["code_challenge"].clone(),
            redirect_uri: redirect.clone(),
        };
        inner.codes.insert(code.clone(), grant);
        format!("{redirect}?code={code}&state={state}")
    };
    (StatusCode::FOUND, [(header::LOCATION, location)])
}

fn form(body: &[u8]) -> BTreeMap<String, String> {
    let decode = |text: &str| {
        let mut bytes = Vec::new();
        let mut rest = text.bytes();
        while let Some(byte) = rest.next() {
            if byte == b'%' {
                let pair = [rest.next().unwrap(), rest.next().unwrap()];
                let pair = std::str::from_utf8(&pair).unwrap();
                bytes.push(u8::from_str_radix(pair, 16).unwrap());
            } else {
                bytes.push(byte);
            }
        }
        String::from_utf8(bytes).unwrap()
    };
    std::str::from_utf8(body)
        .unwrap()
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (decode(name), decode(value)))
        .collect()
}

async fn token(State(github): State<GitHub>, body: Bytes) -> impl IntoResponse {
    let given = form(&body);
    let mut inner = github.inner.lock().unwrap();
    let grant = given.get("code").and_then(|code| inner.codes.remove(code));
    let proven = |grant: &Grant| {
        let verifier = given.get("code_verifier").cloned().unwrap_or_default();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        given.get("client_id").map(String::as_str) == Some(CLIENT_ID)
            && given.get("client_secret").map(String::as_str) == Some(CLIENT_SECRET)
            && given.get("redirect_uri") == Some(&grant.redirect_uri)
            && challenge == grant.challenge
    };
    let Some(grant) = grant.filter(proven) else {
        return r#"{"error":"bad_verification_code"}"#.to_owned();
    };
    inner.issued += 1;
    let token = format!("github-token-{}", inner.issued);
    inner.tokens.insert(token.clone(), grant.user);
    format!(r#"{{"access_token":"{token}","token_type":"bearer","scope":""}}"#)
}

async fn user(State(github): State<GitHub>, headers: HeaderMap) -> impl IntoResponse {
    let inner = github.inner.lock().unwrap();
    let known = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "))
        .and_then(|token| inner.tokens.get(token));
    match known {
        Some((id, login)) if headers.contains_key(header::USER_AGENT) => (
            StatusCode::OK,
            format!(r#"{{"id":{id},"login":"{login}","email":"{login}@example.invalid"}}"#),
        ),
        _ => (StatusCode::UNAUTHORIZED, String::new()),
    }
}
