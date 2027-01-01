use std::net::TcpStream;
use std::time::{Duration, Instant};

use openbell_protocol::itch::Side;
use openbell_protocol::ouch::{ClOrdId, EnterOrder, Inbound, TimeInForce};
use openbell_web::{Config, serve};
use reqwest::{Client, Method, Response, redirect};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpSocket};
use tokio::runtime::Runtime;
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

use crate::exchange::{
    DOOR_PASSWORD, DOOR_USER, Exchange, FEED_PASSWORD, FEED_USER, MAKER, symbol,
};
use crate::github::{CLIENT_ID, CLIENT_SECRET, GitHub};
use crate::postgres::Database;

pub(crate) const PATIENCE: Duration = Duration::from_secs(20);

pub(crate) fn config(
    port: u16,
    database: &Database,
    github: &GitHub,
    exchange: &Exchange,
) -> Value {
    json!({
        "port": port,
        "origin": format!("http://127.0.0.1:{port}"),
        "database": database.url(),
        "github": {
            "client_id": CLIENT_ID,
            "client_secret": CLIENT_SECRET,
            "authorize_url": format!("{}/login/oauth/authorize", github.url),
            "token_url": format!("{}/login/oauth/access_token", github.url),
            "user_url": format!("{}/user", github.url),
        },
        "door": {"address": exchange.door, "username": DOOR_USER, "password": DOOR_PASSWORD},
        "feed": {"address": exchange.feed, "username": FEED_USER, "password": FEED_PASSWORD},
    })
}

pub(crate) struct World {
    pub(crate) database: Database,
    pub(crate) github: GitHub,
    pub(crate) exchange: Exchange,
    pub(crate) url: String,
    listener: std::net::TcpListener,
    settings: Value,
    service: Option<Runtime>,
    makers: u32,
}

impl Drop for World {
    fn drop(&mut self) {
        self.stop_service();
        if !std::thread::panicking() {
            assert_eq!(self.exchange.violations(), Vec::<String>::new());
        }
    }
}

impl World {
    pub(crate) async fn start() -> Self {
        Self::with(|_| {}).await
    }

    pub(crate) async fn with(change: impl FnOnce(&mut Value)) -> Self {
        let database = Database::new();
        let github = GitHub::start().await;
        let exchange = Exchange::start();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut settings = config(port, &database, &github, &exchange);
        change(&mut settings);
        let mut world = Self {
            database,
            github,
            exchange,
            url: format!("http://127.0.0.1:{port}"),
            listener,
            settings,
            service: None,
            makers: 0,
        };
        world.start_service().await;
        world
    }

    pub(crate) fn origin(&self) -> String {
        self.settings["origin"].as_str().unwrap().to_owned()
    }

    pub(crate) async fn start_service(&mut self) {
        let config = Config::parse(&self.settings.to_string()).unwrap();
        let listener = self.listener.try_clone().unwrap();
        let runtime = Runtime::new().unwrap();
        runtime.spawn(async move {
            let listener = TcpListener::from_std(listener).unwrap();
            serve(listener, config).await.unwrap();
        });
        self.service = Some(runtime);
        let url = format!("{}/api/me", self.url);
        let client = Client::new();
        eventually("the service answers", async || {
            client.get(&url).send().await.is_ok()
        })
        .await;
    }

    pub(crate) fn stop_service(&mut self) {
        if let Some(runtime) = self.service.take() {
            runtime.shutdown_background();
        }
    }

    pub(crate) async fn restart_service(&mut self) {
        self.stop_service();
        tokio::time::sleep(Duration::from_millis(50)).await;
        self.start_service().await;
    }

    pub(crate) async fn person(&self, id: i64, name: &str) -> Person {
        self.github.next_user(id, name);
        let mut person = Person::new(&self.url, &self.origin());
        person.log_in().await;
        person.ready().await;
        person
    }

    pub(crate) fn quote(&mut self, stock: &str, side: Side, shares: u32, price: u64) {
        self.makers += 1;
        let order = enter(self.makers, stock, side, shares, price, TimeInForce::Day);
        self.exchange.send(MAKER, order);
    }
}

pub(crate) fn enter(
    number: u32,
    stock: &str,
    side: Side,
    shares: u32,
    price: u64,
    time_in_force: TimeInForce,
) -> Inbound {
    Inbound::Enter(EnterOrder {
        user_ref: number,
        side,
        quantity: shares,
        symbol: symbol(stock),
        price,
        time_in_force,
        cl_ord_id: ClOrdId(*b"someone else  "),
    })
}

pub(crate) fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

pub(crate) async fn eventually(what: &str, mut check: impl AsyncFnMut() -> bool) {
    let started = Instant::now();
    while !check().await {
        assert!(started.elapsed() < PATIENCE, "never happened: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub(crate) fn click(number: u64) -> String {
    format!("click{number:09}")
}

pub(crate) fn set_cookie(response: &Response, name: &str) -> Option<String> {
    response
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .find(|value| value.starts_with(&format!("{name}=")))
}

pub(crate) fn value_of(cookie: &str) -> String {
    cookie.split(';').next().unwrap().to_owned()
}

#[derive(Clone)]
pub(crate) struct Person {
    pub(crate) client: Client,
    pub(crate) url: String,
    pub(crate) origin: String,
    pub(crate) cookie: String,
    pub(crate) day: String,
    pub(crate) account: u32,
}

impl Person {
    pub(crate) fn new(url: &str, origin: &str) -> Self {
        Self {
            client: Client::builder()
                .redirect(redirect::Policy::none())
                .timeout(PATIENCE)
                .build()
                .unwrap(),
            url: url.to_owned(),
            origin: origin.to_owned(),
            cookie: String::new(),
            day: String::new(),
            account: 0,
        }
    }

    pub(crate) async fn log_in(&mut self) {
        let start = self
            .client
            .get(format!("{}/auth/login", self.url))
            .send()
            .await
            .unwrap();
        let state = value_of(&set_cookie(&start, "openbell_login").unwrap());
        let github = start.headers()["location"].to_str().unwrap().to_owned();
        let back = self.client.get(github).send().await.unwrap();
        let callback = back.headers()["location"]
            .to_str()
            .unwrap()
            .replace(&self.origin, &self.url);
        let done = self
            .client
            .get(callback)
            .header("cookie", state)
            .send()
            .await
            .unwrap();
        assert_eq!(done.status(), 303, "{}", done.text().await.unwrap());
        self.cookie = value_of(&set_cookie(&done, "openbell_session").unwrap());
    }

    pub(crate) async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<String>,
    ) -> (u16, Value) {
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.url))
            .header("cookie", &self.cookie)
            .header("origin", &self.origin);
        if let Some(body) = body {
            request = request
                .header("content-type", "application/json")
                .body(body);
        }
        read(request.send().await.unwrap()).await
    }

    pub(crate) async fn get(&self, path: &str) -> (u16, Value) {
        self.request(Method::GET, path, None).await
    }

    pub(crate) async fn post(&self, path: &str, body: &Value) -> (u16, Value) {
        self.request(Method::POST, path, Some(body.to_string()))
            .await
    }

    pub(crate) async fn me(&self) -> Value {
        self.get("/api/me").await.1
    }

    pub(crate) async fn ready(&mut self) {
        let person = self.clone();
        eventually("the account is open", async || {
            let (status, portfolio) = person.get("/api/portfolio").await;
            assert_eq!(status, 200, "{portfolio}");
            portfolio["exchange"] == "ready" && !portfolio["browser"].is_null()
        })
        .await;
        let me = self.me().await;
        self.day = me["day"].as_str().unwrap().to_owned();
        self.account = u32::try_from(me["browser_account"].as_u64().unwrap()).unwrap();
    }

    pub(crate) fn now(&self, number: u64, stock: &str, side: &str, shares: u32) -> Value {
        json!({
            "click": click(number),
            "day": self.day,
            "symbol": stock,
            "side": side,
            "shares": shares,
            "type": "now",
        })
    }

    pub(crate) fn limit(
        &self,
        number: u64,
        stock: &str,
        side: &str,
        shares: u32,
        price: u64,
    ) -> Value {
        json!({
            "click": click(number),
            "day": self.day,
            "symbol": stock,
            "side": side,
            "shares": shares,
            "type": "limit",
            "price": price,
        })
    }

    pub(crate) async fn order(&self, body: &Value) -> (u16, Value) {
        self.post("/api/orders", body).await
    }

    pub(crate) async fn settled(&self, body: &Value) -> Value {
        let mut answer = Value::Null;
        eventually("the click is answered", async || {
            let (status, value) = self.order(body).await;
            let done = status == 200;
            answer = value;
            done
        })
        .await;
        answer
    }

    pub(crate) async fn cancel(&self, whose: &str, number: u64) -> (u16, Value) {
        let body = json!({"day": self.day, "account": whose, "order": number});
        self.post("/api/cancel", &body).await
    }

    pub(crate) async fn portfolio(&self) -> Value {
        self.get("/api/portfolio").await.1
    }

    pub(crate) async fn until_portfolio(
        &self,
        what: &str,
        check: impl Fn(&Value) -> bool,
    ) -> Value {
        let mut last = Value::Null;
        let started = Instant::now();
        loop {
            let portfolio = self.portfolio().await;
            if check(&portfolio) {
                return portfolio;
            }
            last.clone_from(&portfolio);
            assert!(
                started.elapsed() < PATIENCE,
                "never happened: {what}: {last}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub(crate) fn listen(&self) -> Page {
        self.try_listen(&self.origin, &self.cookie)
            .expect("the WebSocket opens")
    }

    pub(crate) fn try_listen(&self, origin: &str, cookie: &str) -> Result<Page, u16> {
        let address = self.url.strip_prefix("http://").unwrap();
        self.open_page(TcpStream::connect(address).unwrap(), origin, cookie)
    }

    pub(crate) async fn listen_with_little_room(&self) -> Page {
        let address = self.url.strip_prefix("http://").unwrap();
        let socket = TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(4_096).unwrap();
        let socket = socket.connect(address.parse().unwrap()).await.unwrap();
        let socket = socket.into_std().unwrap();
        socket.set_nonblocking(false).unwrap();
        self.open_page(socket, &self.origin, &self.cookie)
            .expect("the WebSocket opens")
    }

    fn open_page(&self, stream: TcpStream, origin: &str, cookie: &str) -> Result<Page, u16> {
        let address = self.url.strip_prefix("http://").unwrap();
        let mut request = format!("ws://{address}/api/live")
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("origin", origin.parse().unwrap());
        request
            .headers_mut()
            .insert("cookie", cookie.parse().unwrap());
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        match tungstenite::client(request, stream) {
            Ok((socket, _)) => Ok(Page { socket }),
            Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response))) => {
                Err(response.status().as_u16())
            }
            Err(error) => panic!("{error}"),
        }
    }
}

pub(crate) async fn read(response: Response) -> (u16, Value) {
    let status = response.status().as_u16();
    let text = response.text().await.unwrap();
    let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
    (status, value)
}

pub(crate) struct Page {
    pub(crate) socket: WebSocket<TcpStream>,
}

impl Page {
    pub(crate) fn next(&mut self) -> Option<Value> {
        loop {
            match self.socket.read() {
                Ok(Message::Text(text)) => return Some(serde_json::from_str(&text).unwrap()),
                Ok(Message::Close(_)) => return None,
                Ok(_) => {}
                Err(tungstenite::Error::Io(error))
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    panic!("nothing arrived on the WebSocket")
                }
                Err(_) => return None,
            }
        }
    }

    pub(crate) fn until(&mut self, check: impl Fn(&Value) -> bool) -> Vec<Value> {
        let mut heard = Vec::new();
        loop {
            let message = self.next().expect("the WebSocket stays open");
            let found = check(&message);
            heard.push(message);
            if found {
                return heard;
            }
        }
    }
}
