use std::collections::BTreeMap;
use std::io;
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::ouch::{ClOrdId, EnterOrder, Inbound, Outbound, TimeInForce};
use openbell_protocol::soup::ClientPacket;

use crate::config::{Account, ExchangeConfig, password, symbol};
use crate::load::check::{Heard, check};
use crate::load::cluster;
use crate::load::exchange::Exchange;
use crate::load::timing::{Answers, Percentiles, Timetable};
use crate::load::{LoadError, Measurement, Settings};
use crate::portfolio::Portfolio;
use crate::rng::Rng;
use openbell_client::{Connection, Heard as Packet, Login, send};

const DAY: &str = "20270104";
pub const STOCKS: [&str; 4] = ["LOADA", "LOADB", "LOADC", "LOADD"];
const DOLLARS: u64 = 1_000_000_000;
const SHARES: u64 = 100_000_000;
const MIDDLE_CENTS: i64 = 10_000;
const AROUND_CENTS: i64 = 5;
const MOST_SHARES: i64 = 100;
const BEFORE_THE_FIRST: Duration = Duration::from_millis(200);
const TO_FINISH: Duration = Duration::from_secs(30);
const HEARTBEAT: Duration = Duration::from_secs(1);
const QUIET_HEARTBEATS: u32 = 2;

struct Line {
    socket: Mutex<TcpStream>,
    last_write: Mutex<Instant>,
}

impl Line {
    fn write(&self, packet: &ClientPacket<'_>) -> io::Result<()> {
        let socket = self.socket.lock().unwrap_or_else(PoisonError::into_inner);
        send(&socket, packet)?;
        *self
            .last_write
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Instant::now();
        Ok(())
    }

    fn keep_alive(&self) -> io::Result<()> {
        let last = *self
            .last_write
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if last.elapsed() >= HEARTBEAT {
            self.write(&ClientPacket::Heartbeat)?;
        }
        Ok(())
    }
}

struct Progress {
    clients_answered: AtomicU32,
    clients: u32,
    give_up: AtomicBool,
}

impl Progress {
    fn all_answered(&self) -> bool {
        self.clients_answered.load(Ordering::SeqCst) == self.clients
    }

    fn over(&self, quiet: u32, deadline: Instant) -> bool {
        if Instant::now() >= deadline {
            self.give_up.store(true, Ordering::SeqCst);
        }
        self.give_up.load(Ordering::SeqCst) || (self.all_answered() && quiet >= QUIET_HEARTBEATS)
    }
}

struct Client {
    account: u32,
    portfolio: Portfolio,
    replies: u64,
    rejected: u64,
    trades: u64,
    answers: Answers,
}

pub(crate) fn measure(settings: &Settings) -> Result<Measurement, LoadError> {
    let per_client = settings
        .rate
        .checked_mul(settings.seconds)
        .map(|total| total / u64::from(settings.clients.max(1)))
        .and_then(|orders| u32::try_from(orders).ok())
        .filter(|&orders| orders > 0)
        .ok_or_else(|| LoadError("the rate, clients and seconds give no orders".into()))?;
    let config = accounts(settings.clients)?;
    std::fs::create_dir_all(&settings.folder)?;
    let path = settings.folder.join("exchange.json");
    let log = settings.folder.join(format!("{DAY}.log"));
    for old in [&path, &log] {
        match std::fs::remove_file(old) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    cluster::clear(&settings.folder)?;
    config
        .write_new(&path)
        .map_err(|error| LoadError(error.to_string()))?;
    let noon = format!("{DAY}T120000");
    let mut machines = if settings.three_machines {
        cluster::start(&settings.exchange, &path, &settings.folder, &noon)?
    } else {
        vec![Exchange::start(
            &settings.exchange,
            &path,
            &settings.folder,
            (0, 0),
            Some(&noon),
            &[],
        )?]
    };

    let progress = Progress {
        clients_answered: AtomicU32::new(0),
        clients: settings.clients,
        give_up: AtomicBool::new(false),
    };
    let leader = cluster::leader(&machines, &config.feed)?;
    let mut exchange = machines.swap_remove(leader);
    if settings.three_machines {
        let folder = exchange.log.with_file_name("");
        exchange.day = DAY
            .parse()
            .map_err(|_| LoadError("the day is not a number".into()))?;
        exchange.log = folder.join(format!("{DAY}.log"));
    }
    let mut connections = Vec::new();
    for account in &config.accounts {
        let login = Login {
            username: account.username.clone(),
            password: account.password.clone(),
        };
        connections.push(join(exchange.orders, &login)?);
    }
    let feed_connection = join(exchange.feed, &config.feed)?;

    let start = Instant::now() + BEFORE_THE_FIRST;
    let deadline = start + Duration::from_secs(settings.seconds) + TO_FINISH;
    let mut clients = Vec::new();
    let mut lateness = Vec::new();
    let mut feed = Vec::new();
    thread::scope(|scope| -> Result<(), LoadError> {
        let progress = &progress;
        let reading_feed = scope.spawn(move || read_feed(feed_connection, progress, deadline));
        let mut senders = Vec::new();
        let mut receivers = Vec::new();
        for ((number, connection), account) in (0..).zip(connections).zip(&config.accounts) {
            let timetable = Timetable {
                start,
                client: number,
                clients: settings.clients,
                rate: settings.rate,
                orders: per_client,
            };
            let line = std::sync::Arc::new(Line {
                socket: Mutex::new(connection.socket.try_clone()?),
                last_write: Mutex::new(Instant::now()),
            });
            let writing = std::sync::Arc::clone(&line);
            senders.push(scope.spawn(move || send_orders(&writing, timetable)));
            receivers.push(
                scope.spawn(move || {
                    receive(connection, &line, account, timetable, progress, deadline)
                }),
            );
        }
        for sender in senders {
            lateness.extend(sender.join().map_err(|_| panicked())??);
        }
        for receiver in receivers {
            clients.push(receiver.join().map_err(|_| panicked())??);
        }
        feed = reading_feed.join().map_err(|_| panicked())??;
        Ok(())
    })?;
    exchange.stop();
    drop(machines);
    Ok(summary(
        &exchange, clients, lateness, feed, per_client, start,
    ))
}

fn summary(
    exchange: &Exchange,
    clients: Vec<Client>,
    lateness: Vec<Duration>,
    feed: Vec<Vec<u8>>,
    per_client: u32,
    start: Instant,
) -> Measurement {
    let mut heard = Heard {
        feed,
        ..Heard::default()
    };
    let mut delays = Vec::new();
    let (mut rejected, mut trades, mut last_answer) = (0, 0, start);
    for client in clients {
        rejected += client.rejected;
        trades += client.trades;
        last_answer = client
            .answers
            .last()
            .map_or(last_answer, |at| last_answer.max(at));
        delays.extend(client.answers.into_delays());
        heard.sent.insert(client.account, u64::from(per_client));
        heard.replies.insert(client.account, client.replies);
        heard.portfolios.insert(client.account, client.portfolio);
    }
    let sent = lateness.len() as u64;
    let answered = delays.len() as u64;
    let took = last_answer.duration_since(start).as_micros().max(1);
    let checked = check(&exchange.log, exchange.day, &heard);
    Measurement {
        sent,
        answered,
        rejected,
        answered_a_second: u64::try_from(u128::from(answered) * 1_000_000 / took).unwrap_or(0),
        delay: Percentiles::of(delays),
        sent_late: Percentiles::of(lateness),
        trades: trades / 2,
        checked,
    }
}

fn panicked() -> LoadError {
    LoadError("a client thread failed".into())
}

pub fn accounts(clients: u32) -> Result<ExchangeConfig, LoadError> {
    let mut accounts = Vec::new();
    for id in 1..=clients {
        accounts.push(Account {
            id,
            username: format!("c{id}"),
            password: password()?,
            dollars: DOLLARS,
            shares: STOCKS
                .iter()
                .map(|&stock| (stock.to_owned(), SHARES))
                .collect::<BTreeMap<_, _>>(),
        });
    }
    Ok(ExchangeConfig {
        stocks: STOCKS.map(str::to_owned).to_vec(),
        accounts,
        feed: Login {
            username: "feed".into(),
            password: password()?,
        },
        door: None,
    })
}

fn join(address: SocketAddr, login: &Login) -> Result<Connection, LoadError> {
    Connection::log_in(address, login, b"", 1)
        .map_err(|error| LoadError(format!("cannot log in as {}: {error}", login.username)))
}

fn send_orders(line: &Line, timetable: Timetable) -> Result<Vec<Duration>, LoadError> {
    let stocks = STOCKS
        .map(symbol)
        .into_iter()
        .collect::<Result<Vec<Symbol>, _>>()
        .map_err(|error| LoadError(error.to_string()))?;
    let mut rng = Rng::new(u64::from(timetable.client));
    let mut message = Vec::new();
    let late = timetable.keep(|request| {
        message.clear();
        order(&mut rng, &stocks, request).encode(&mut message);
        line.write(&ClientPacket::UnsequencedData(&message))
    })?;
    Ok(late)
}

pub fn order(rng: &mut Rng, stocks: &[Symbol], request: u32) -> Inbound {
    let any = usize::try_from(rng.next_u64() % stocks.len() as u64).unwrap_or(0);
    let side = if rng.one_in(2) { Side::Buy } else { Side::Sell };
    let cents = MIDDLE_CENTS + rng.between(-AROUND_CENTS, AROUND_CENTS);
    let time_in_force = if rng.one_in(2) {
        TimeInForce::Day
    } else {
        TimeInForce::Ioc
    };
    Inbound::Enter(EnterOrder {
        user_ref: request,
        side,
        quantity: u32::try_from(rng.between(1, MOST_SHARES)).unwrap_or(1),
        symbol: stocks[any],
        price: u64::try_from(cents * 100).unwrap_or(0),
        time_in_force,
        cl_ord_id: ClOrdId([b' '; 14]),
    })
}

fn receive(
    mut connection: Connection,
    line: &Line,
    account: &Account,
    timetable: Timetable,
    progress: &Progress,
    deadline: Instant,
) -> Result<Client, LoadError> {
    let mut shares = BTreeMap::new();
    for (name, &held) in &account.shares {
        shares.insert(
            symbol(name).map_err(|error| LoadError(error.to_string()))?,
            held,
        );
    }
    let mut client = Client {
        account: account.id,
        portfolio: Portfolio::new(account.dollars * 10_000, shares),
        replies: 0,
        rejected: 0,
        trades: 0,
        answers: Answers::new(timetable),
    };
    let mut quiet = 0;
    while !progress.over(quiet, deadline) {
        let packet = connection.packets.listen()?;
        let now = Instant::now();
        line.keep_alive()?;
        let Packet::Message(bytes) = packet else {
            quiet += 1;
            continue;
        };
        quiet = 0;
        client.replies += 1;
        let reply = Outbound::decode(&bytes).map_err(|error| LoadError(error.to_string()))?;
        client
            .portfolio
            .hear(&reply)
            .map_err(|error| LoadError(error.to_string()))?;
        let request = match reply {
            Outbound::Accepted { order, .. } => order.user_ref,
            Outbound::Rejected { user_ref, .. } => {
                client.rejected += 1;
                user_ref
            }
            Outbound::Executed { .. } => {
                client.trades += 1;
                continue;
            }
            _ => continue,
        };
        if !client.answers.complete() {
            client.answers.answered(request, now);
            if client.answers.complete() {
                progress.clients_answered.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    connection.close();
    Ok(client)
}

fn read_feed(
    mut connection: Connection,
    progress: &Progress,
    deadline: Instant,
) -> Result<Vec<Vec<u8>>, LoadError> {
    let line = Line {
        socket: Mutex::new(connection.socket.try_clone()?),
        last_write: Mutex::new(Instant::now()),
    };
    let mut feed = Vec::new();
    let mut quiet = 0;
    while !progress.over(quiet, deadline) {
        match connection.packets.listen()? {
            Packet::Message(bytes) => {
                quiet = 0;
                feed.push(bytes);
            }
            Packet::Heartbeat => quiet += 1,
        }
        line.keep_alive()?;
    }
    connection.close();
    Ok(feed)
}
