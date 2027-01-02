use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Json;
use axum::Router;
use axum::extract::rejection::JsonRejection;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::ouch::TimeInForce;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::{mpsc, oneshot};

use crate::config::Config;
use crate::db::{self, Joining, Person};
use crate::desk::Desk;
use crate::door::{self, Answer, Ask, NewOrder};
use crate::feed::{NoPrice, Prices};
use crate::github::GitHub;
use crate::json;
use crate::live::{self, LARGEST_MESSAGE, Page};
use crate::machines::Watching;
use crate::portfolio::ClickId;
use crate::price::{buy_limit, sell_limit};
use crate::secret;
use crate::throttle::Throttle;
use crate::{Error, say};

const SESSION_COOKIE: &str = "openbell_session";
const STATE_COOKIE: &str = "openbell_login";
const STATE_LASTS: Duration = Duration::from_secs(600);
const MOST_LOGINS_WAITING: usize = 10_000;
const LARGEST_BODY: usize = 4_096;

struct Starting {
    verifier: String,
    since: Instant,
}

pub(crate) struct App {
    origin: String,
    secure_cookies: bool,
    session: Duration,
    pool: PgPool,
    github: GitHub,
    desk: Arc<Desk>,
    door: mpsc::Sender<Ask>,
    prices: Prices,
    watching: Option<Watching>,
    throttle: Mutex<Throttle>,
    starting: Mutex<BTreeMap<String, Starting>>,
}

impl App {
    pub(crate) fn start(config: Config, pool: PgPool) -> Result<Arc<Self>, Error> {
        let github = GitHub::new(config.github, &config.origin).map_err(Error::Client)?;
        let desk = Arc::new(Desk::default());
        let door = door::open(config.door, Arc::clone(&desk), pool.clone());
        Ok(Arc::new(Self {
            origin: config.origin,
            secure_cookies: config.secure_cookies,
            session: config.session,
            pool,
            github,
            desk,
            door,
            prices: Prices::follow(config.feed),
            watching: config.status.map(Watching::start),
            throttle: Mutex::default(),
            starting: Mutex::default(),
        }))
    }

    fn cookie(&self, name: &str, value: &str, lasts: Duration) -> HeaderValue {
        let secure = if self.secure_cookies { "; Secure" } else { "" };
        let cookie = format!(
            "{name}={value}; Path=/; Max-Age={}; HttpOnly; SameSite=Lax{secure}",
            lasts.as_secs()
        );
        HeaderValue::from_str(&cookie).expect("our cookies are plain text")
    }

    fn throttle(&self, person: u32) -> Result<(), ApiError> {
        self.throttle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .allow(person, Instant::now())
            .then_some(())
            .ok_or(ApiError::TooFast)
    }

    async fn check(&self, person: u32) {
        let _stopping = self.door.send(Ask::Check { person }).await;
    }
}

#[derive(Debug)]
pub(crate) enum ApiError {
    BadRequest(&'static str),
    NotLoggedIn,
    OtherOrigin,
    TooFast,
    TooManyPages,
    Unknown(&'static str),
    NobodyToTradeWith,
    PricesAway,
    ExchangeAway,
    Unsure,
    OldDay,
    NotJoined,
    Broken,
}

impl ApiError {
    fn parts(&self) -> (StatusCode, &'static str, &'static str) {
        match *self {
            Self::BadRequest(why) => (StatusCode::BAD_REQUEST, "bad_request", why),
            Self::NotLoggedIn => (StatusCode::UNAUTHORIZED, "not_logged_in", "Log in first."),
            Self::OtherOrigin => (
                StatusCode::FORBIDDEN,
                "other_origin",
                "This request did not come from Openbell's own pages.",
            ),
            Self::TooFast => (
                StatusCode::TOO_MANY_REQUESTS,
                "too_fast",
                "Too many orders in one second.",
            ),
            Self::TooManyPages => (
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_pages",
                "Too many pages are open.",
            ),
            Self::Unknown(why) => (StatusCode::NOT_FOUND, "unknown", why),
            Self::NobodyToTradeWith => (
                StatusCode::CONFLICT,
                "nobody_to_trade_with",
                "Nobody is on the other side of the book right now. Nothing was sent.",
            ),
            Self::PricesAway => (
                StatusCode::SERVICE_UNAVAILABLE,
                "prices_away",
                "The exchange's prices are not available. Nothing was sent.",
            ),
            Self::ExchangeAway => (
                StatusCode::SERVICE_UNAVAILABLE,
                "exchange_away",
                "The exchange is not reachable. This request sent nothing.",
            ),
            Self::Unsure => (
                StatusCode::SERVICE_UNAVAILABLE,
                "not_confirmed",
                "The connection to the exchange failed while sending. It may or may not have \
                 arrived. Send the same click again to find out.",
            ),
            Self::OldDay => (
                StatusCode::CONFLICT,
                "old_day",
                "That was meant for an earlier trading day. Nothing was sent.",
            ),
            Self::NotJoined => (
                StatusCode::SERVICE_UNAVAILABLE,
                "account_opening",
                "Your account is still being opened. Nothing was sent.",
            ),
            Self::Broken => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "broken",
                "Something went wrong here.",
            ),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = self.parts();
        (status, Json(json!({"error": code, "message": message}))).into_response()
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        say(&format!("database: {error}"));
        Self::Broken
    }
}

#[derive(Debug)]
enum LoginFailure {
    Unfinished,
    Full,
    Broken,
}

impl LoginFailure {
    fn why(&self) -> &'static str {
        match self {
            Self::Unfinished => "login_failed",
            Self::Full => "full",
            Self::Broken => "broken",
        }
    }
}

impl From<sqlx::Error> for LoginFailure {
    fn from(error: sqlx::Error) -> Self {
        say(&format!("database: {error}"));
        Self::Broken
    }
}

pub(crate) fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/auth/login", get(log_in))
        .route("/auth/callback", get(callback))
        .route("/auth/logout", post(log_out))
        .route("/api/me", get(me))
        .route("/api/portfolio", get(portfolio))
        .route("/api/orders", post(order))
        .route("/api/cancel", post(cancel))
        .route("/api/key", post(make_key).delete(drop_key))
        .route("/api/live", get(watch))
        .route("/api/machines", get(machines))
        .layer(DefaultBodyLimit::max(LARGEST_BODY))
        .layer(middleware::from_fn_with_state(Arc::clone(&app), guard))
        .with_state(app)
}

fn same_origin(app: &App, headers: &HeaderMap) -> bool {
    headers
        .get(header::ORIGIN)
        .is_some_and(|origin| origin.as_bytes() == app.origin.as_bytes())
}

async fn guard(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let reads = matches!(*request.method(), Method::GET | Method::HEAD);
    let mut response = if reads || same_origin(&app, request.headers()) {
        next.run(request).await
    } else {
        ApiError::OtherOrigin.into_response()
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(found, _)| *found == name)
        .map(|(_, value)| value)
}

struct Session {
    person: Person,
    token_hash: [u8; 32],
}

async fn session(app: &App, headers: &HeaderMap) -> Result<Session, ApiError> {
    let token = cookie(headers, SESSION_COOKIE).ok_or(ApiError::NotLoggedIn)?;
    let token_hash = secret::hash(token);
    let person = db::person(&app.pool, token_hash)
        .await?
        .ok_or(ApiError::NotLoggedIn)?;
    Ok(Session { person, token_hash })
}

async fn log_in(State(app): State<Arc<App>>) -> Response {
    let state = secret::token();
    let verifier = secret::token();
    let url = app
        .github
        .authorize_url(&state, &secret::challenge(&verifier));
    {
        let mut starting = app.starting.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        starting.retain(|_, one| now.duration_since(one.since) < STATE_LASTS);
        if starting.len() >= MOST_LOGINS_WAITING
            && let Some(oldest) = starting
                .iter()
                .min_by_key(|(_, one)| one.since)
                .map(|(state, _)| state.clone())
        {
            starting.remove(&oldest);
        }
        starting.insert(
            state.clone(),
            Starting {
                verifier,
                since: now,
            },
        );
    }
    let mut response = redirect(&url);
    response.headers_mut().append(
        header::SET_COOKIE,
        app.cookie(STATE_COOKIE, &state, STATE_LASTS),
    );
    response
}

fn redirect(to: &str) -> Response {
    let location = HeaderValue::from_str(to).expect("our addresses are plain text");
    (StatusCode::SEE_OTHER, [(header::LOCATION, location)]).into_response()
}

#[derive(Deserialize)]
struct Callback {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
}

async fn callback(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(callback): Query<Callback>,
) -> Response {
    match finish_login(&app, &headers, callback).await {
        Ok(response) => response,
        Err(failure) => {
            let why = failure.why();
            redirect(&format!("{}/login-failed?why={why}", app.origin))
        }
    }
}

async fn finish_login(
    app: &App,
    headers: &HeaderMap,
    callback: Callback,
) -> Result<Response, LoginFailure> {
    let state = callback.state.ok_or(LoginFailure::Unfinished)?;
    if cookie(headers, STATE_COOKIE) != Some(state.as_str()) {
        return Err(LoginFailure::Unfinished);
    }
    let starting = app
        .starting
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&state)
        .filter(|one| one.since.elapsed() < STATE_LASTS)
        .ok_or(LoginFailure::Unfinished)?;
    if callback.error.is_some() {
        return Err(LoginFailure::Unfinished);
    }
    let code = callback.code.ok_or(LoginFailure::Unfinished)?;
    let user = app
        .github
        .user(&code, &starting.verifier)
        .await
        .map_err(|error| {
            say(&format!("login: {error}"));
            LoginFailure::Unfinished
        })?;
    let Joining::Account(account) = db::join(&app.pool, user.id, &user.login).await? else {
        return Err(LoginFailure::Full);
    };
    let token = secret::token();
    db::log_in(&app.pool, secret::hash(&token), user.id, app.session).await?;
    app.check(account).await;
    let mut response = redirect(&format!("{}/", app.origin));
    let cookies = response.headers_mut();
    cookies.append(
        header::SET_COOKIE,
        app.cookie(SESSION_COOKIE, &token, app.session),
    );
    cookies.append(
        header::SET_COOKIE,
        app.cookie(STATE_COOKIE, "", Duration::ZERO),
    );
    Ok(response)
}

async fn log_out(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response, ApiError> {
    let session = session(&app, &headers).await?;
    db::log_out(&app.pool, session.token_hash).await?;
    app.desk.log_out(session.token_hash);
    let cleared = app.cookie(SESSION_COOKIE, "", Duration::ZERO);
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cleared)]).into_response())
}

async fn me(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    let Person {
        username, member, ..
    } = session(&app, &headers).await?.person;
    app.check_if_missing(member.account).await;
    let ledger = app.desk.ledger();
    Ok(Json(json!({
        "username": username,
        "exchange": ledger.status.name(),
        "day": ledger.day,
        "browser_account": member.account,
        "bot_account": member.has_bot.then(|| member.account.saturating_add(1)),
        "key": member.key_hash.is_some(),
    })))
}

impl App {
    async fn check_if_missing(&self, account: u32) {
        let missing = !self.desk.ledger().accounts.contains_key(&account);
        if missing {
            self.check(account).await;
        }
    }
}

async fn portfolio(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let member = session(&app, &headers).await?.person.member;
    app.check_if_missing(member.account).await;
    let ledger = app.desk.ledger();
    let show = |number: u32| {
        ledger
            .accounts
            .get(&number)
            .map(|account| json::account(number, account))
    };
    Ok(Json(json!({
        "exchange": ledger.status.name(),
        "day": ledger.day,
        "browser": show(member.account),
        "bot": member
            .has_bot
            .then(|| show(member.account.saturating_add(1)))
            .flatten(),
    })))
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Direction {
    Buy,
    Sell,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Now,
    Limit,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrderBody {
    click: String,
    day: String,
    symbol: String,
    side: Direction,
    shares: u32,
    #[serde(rename = "type")]
    kind: Kind,
    price: Option<u64>,
}

fn body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    body.map(|Json(body)| body)
        .map_err(|_| ApiError::BadRequest("The body is not the JSON this address expects."))
}

fn stock(name: &str) -> Option<Symbol> {
    let valid = (1..=8).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());
    let mut symbol = [b' '; 8];
    valid.then(|| {
        symbol[..name.len()].copy_from_slice(name.as_bytes());
        Symbol(symbol)
    })
}

fn respond(answer: Answer) -> Result<Response, ApiError> {
    let sent =
        |status: &str| (StatusCode::ACCEPTED, Json(json!({"status": status}))).into_response();
    match answer {
        Answer::Sent | Answer::Pending => Ok(sent("sent")),
        Answer::Done(click, order) => Ok(Json(json::clicked(click, order)).into_response()),
        Answer::NotWaiting => Ok(Json(json!({"status": "not_waiting"})).into_response()),
        Answer::NotJoined => Err(ApiError::NotJoined),
        Answer::OldDay => Err(ApiError::OldDay),
        Answer::Away => Err(ApiError::ExchangeAway),
        Answer::Unsure => Err(ApiError::Unsure),
    }
}

async fn asked(
    app: &App,
    request: impl FnOnce(oneshot::Sender<Answer>) -> Ask,
) -> Result<Response, ApiError> {
    let (answer, answered) = oneshot::channel();
    app.door
        .send(request(answer))
        .await
        .map_err(|_| ApiError::Broken)?;
    respond(answered.await.map_err(|_| ApiError::Broken)?)
}

async fn order(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    given: Result<Json<OrderBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    let account = session(&app, &headers).await?.person.member.account;
    let given = body(given)?;
    let click = ClickId::parse(&given.click)
        .ok_or(ApiError::BadRequest("A click id is 14 letters and digits."))?;
    let settled = door::settled(&app.desk.ledger(), account, click, &given.day);
    match settled {
        Some(Answer::NotJoined) => {
            app.check(account).await;
            return respond(Answer::NotJoined);
        }
        Some(answer) => return respond(answer),
        None => {}
    }
    let symbol = stock(&given.symbol).ok_or(ApiError::Unknown("There is no such stock."))?;
    if app.prices.known(symbol) == Some(false) {
        return Err(ApiError::Unknown("There is no such stock."));
    }
    if given.shares == 0 {
        return Err(ApiError::BadRequest("An order is for at least one share."));
    }
    let side = match given.side {
        Direction::Buy => Side::Buy,
        Direction::Sell => Side::Sell,
    };
    let (price, time_in_force) = match (given.kind, given.price) {
        (Kind::Limit, Some(price)) => (price, TimeInForce::Day),
        (Kind::Now, None) => {
            let other = match side {
                Side::Buy => Side::Sell,
                Side::Sell => Side::Buy,
            };
            let best = app.prices.best(symbol, other).map_err(|why| match why {
                NoPrice::Away => ApiError::PricesAway,
                NoPrice::UnknownStock => ApiError::Unknown("There is no such stock."),
                NoPrice::NobodyThere => ApiError::NobodyToTradeWith,
            })?;
            let price = match side {
                Side::Buy => buy_limit(best),
                Side::Sell => sell_limit(best),
            };
            (price, TimeInForce::Ioc)
        }
        (Kind::Limit, None) => return Err(ApiError::BadRequest("A limit order needs a price.")),
        (Kind::Now, Some(_)) => {
            return Err(ApiError::BadRequest(
                "An order to trade now takes no price.",
            ));
        }
    };
    app.throttle(account)?;
    let order = NewOrder {
        account,
        click,
        symbol,
        side,
        shares: given.shares,
        price,
        time_in_force,
    };
    let day = given.day;
    asked(&app, |answer| Ask::Enter { order, day, answer }).await
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Whose {
    Browser,
    Bot,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelBody {
    day: String,
    account: Whose,
    order: u32,
}

async fn cancel(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    given: Result<Json<CancelBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    let member = session(&app, &headers).await?.person.member;
    let given = body(given)?;
    let account = match given.account {
        Whose::Browser => member.account,
        Whose::Bot => member.account.saturating_add(1),
    };
    app.throttle(member.account)?;
    let (number, day) = (given.order, given.day);
    asked(&app, |answer| Ask::Cancel {
        account,
        number,
        day,
        answer,
    })
    .await
}

async fn make_key(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response, ApiError> {
    let person = session(&app, &headers).await?.person;
    app.throttle(person.member.account)?;
    let key = secret::bot_key();
    db::set_key(&app.pool, person.github_id, Some(secret::hash(&key))).await?;
    let account = person.member.account;
    app.check(account).await;
    let made = json!({"username": account.saturating_add(1).to_string(), "key": key});
    Ok((StatusCode::CREATED, Json(made)).into_response())
}

async fn drop_key(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<StatusCode, ApiError> {
    let person = session(&app, &headers).await?.person;
    app.throttle(person.member.account)?;
    db::set_key(&app.pool, person.github_id, None).await?;
    app.check(person.member.account).await;
    Ok(StatusCode::NO_CONTENT)
}

async fn machines(State(app): State<Arc<App>>) -> Json<Value> {
    Json(
        app.watching
            .as_ref()
            .map_or_else(|| json!({"watching": false}), Watching::view),
    )
}

async fn watch(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    socket: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    if !same_origin(&app, &headers) {
        return Err(ApiError::OtherOrigin);
    }
    let session = session(&app, &headers).await?;
    let notes = app
        .desk
        .subscribe(session.person.member.account)
        .ok_or(ApiError::TooManyPages)?;
    let page = Page {
        notes,
        status: app.desk.watch_status(),
        logouts: app.desk.watch_logouts(),
        token_hash: session.token_hash,
        lasts: Duration::from_secs(session.person.seconds_left),
    };
    Ok(socket
        .max_message_size(LARGEST_MESSAGE)
        .on_upgrade(move |socket| live::serve(socket, page)))
}
