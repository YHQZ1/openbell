use std::fmt;
use std::io::{self, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};

use openbell_client::{Machines, News, follow};
use openbell_protocol::itch;
use openbell_protocol::ouch::{Inbound, Outbound};
use openbell_protocol::soup::ClientPacket;

use crate::config::{Member, Team};
use crate::health::Health;
use crate::portfolio::Portfolio;
use crate::view::View;

const TICK: Duration = Duration::from_millis(100);
const HEARTBEAT: Duration = Duration::from_secs(1);
const TO_SETTLE: Duration = Duration::from_secs(2);
const NEWS_WAITING: usize = 16 * 1024;

pub struct Options {
    pub orders: Machines,
    pub feed: Machines,
    pub report_every: Option<Duration>,
    pub run_for: Option<Duration>,
}

#[derive(Debug)]
pub enum RunError {
    Connection(String),
    Reply(String),
    Report(io::Error),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connection(why) | Self::Reply(why) => f.write_str(why),
            Self::Report(error) => write!(f, "cannot write the report: {error}"),
        }
    }
}

impl std::error::Error for RunError {}

#[derive(Debug)]
pub struct Outcome {
    pub health: Health,
    pub portfolios: Vec<(String, Portfolio)>,
    pub feed_refused: u64,
}

#[derive(Default)]
struct Line {
    socket: Option<TcpStream>,
    session: Vec<u8>,
    behind: u64,
    resend: bool,
}

impl Line {
    fn ready(&self) -> bool {
        self.socket.is_some() && self.behind == 0
    }

    fn write(&mut self, bytes: &[u8]) {
        if let Some(socket) = &mut self.socket
            && socket.write_all(bytes).is_err()
        {
            let _closed = socket.shutdown(Shutdown::Both);
            self.socket = None;
        }
    }
}

struct Desk {
    team: Team,
    view: View,
    lines: Vec<Line>,
    health: Health,
}

impl Desk {
    fn feed(&self) -> usize {
        self.team.members.len()
    }

    fn hear(&mut self, (from, news): (usize, News)) -> Result<(), RunError> {
        match news {
            News::NewDay => {
                if from == self.feed() {
                    self.view.new_day();
                } else {
                    self.team.members[from].bot.new_day();
                }
            }
            News::Joined {
                socket,
                session,
                behind,
            } => {
                self.health.logins += 1;
                self.lines[from] = Line {
                    socket: Some(socket),
                    session,
                    behind,
                    resend: from < self.feed(),
                };
            }
            News::Message(bytes) => {
                self.lines[from].behind = self.lines[from].behind.saturating_sub(1);
                if from == self.feed() {
                    let message = itch::parse(&bytes)
                        .map_err(|error| RunError::Reply(format!("the feed: {error}")))?;
                    self.view.apply(&message);
                } else {
                    let member = &mut self.team.members[from];
                    let reply = Outbound::decode(&bytes)
                        .map_err(|error| RunError::Reply(format!("{}: {error}", member.name)))?;
                    member
                        .bot
                        .hear(&reply)
                        .map_err(|error| RunError::Reply(format!("{}: {error}", member.name)))?;
                    self.health.replies += 1;
                    if matches!(reply, Outbound::Rejected { .. }) {
                        self.health.rejected += 1;
                    }
                }
            }
            News::Lost => self.lines[from].socket = None,
            News::Failed(why) => return Err(RunError::Connection(why)),
        }
        Ok(())
    }

    fn act(&mut self) {
        let feed = self.feed();
        let feed_ready = self.lines[feed].ready();
        let session = self.lines[feed].session.clone();
        for (member, line) in self.team.members.iter_mut().zip(&mut self.lines) {
            if !line.ready() {
                continue;
            }
            let requests = if line.resend {
                line.resend = false;
                let waiting = member.bot.portfolio.unanswered().to_vec();
                self.health.resent += waiting.len() as u64;
                waiting
            } else if feed_ready && line.session == session {
                let decided = member.bot.step(&self.view);
                self.health.requests += decided.len() as u64;
                decided
            } else {
                Vec::new()
            };
            line.write(&packets(&requests));
        }
        if feed_ready {
            self.sample();
        }
    }

    fn sample(&mut self) {
        self.health.trades = self.view.trades();
        for &symbol in &self.team.symbols {
            self.health.sample(symbol, self.view.quote(symbol));
        }
        for Member { name, bot, .. } in &self.team.members {
            let held = self
                .team
                .symbols
                .iter()
                .map(|&symbol| bot.portfolio.shares(symbol));
            self.health.holding(name, bot.portfolio.cash(), held);
        }
    }

    fn heartbeat(&mut self) {
        let mut bytes = Vec::new();
        ClientPacket::Heartbeat
            .encode(&mut bytes)
            .expect("a heartbeat always fits");
        for line in &mut self.lines {
            line.write(&bytes);
        }
    }
}

fn packets(requests: &[Inbound]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut message = Vec::new();
    for request in requests {
        message.clear();
        request.encode(&mut message);
        ClientPacket::UnsequencedData(&message)
            .encode(&mut bytes)
            .expect("an order is far shorter than a packet can be");
    }
    bytes
}

pub fn run(
    team: Team,
    options: &Options,
    stop: &AtomicBool,
    report: &mut dyn Write,
) -> Result<Outcome, RunError> {
    let (send, news) = sync_channel(NEWS_WAITING);
    let follow_as = |from: usize, machines: &Machines, login| {
        let send = send.clone();
        follow(machines.clone(), login, move |news| {
            send.send((from, news)).is_ok()
        });
    };
    for (from, member) in team.members.iter().enumerate() {
        follow_as(from, &options.orders, member.login.clone());
    }
    follow_as(team.members.len(), &options.feed, team.feed.clone());
    let mut desk = Desk {
        lines: (0..=team.members.len()).map(|_| Line::default()).collect(),
        team,
        view: View::default(),
        health: Health::default(),
    };
    let result = trade(&mut desk, options, stop, &news, report);
    for line in &desk.lines {
        if let Some(socket) = &line.socket {
            let _closed = socket.shutdown(Shutdown::Both);
        }
    }
    result?;
    Ok(Outcome {
        feed_refused: desk.view.refused(),
        health: desk.health,
        portfolios: desk
            .team
            .members
            .into_iter()
            .map(|member| (member.name, member.bot.portfolio))
            .collect(),
    })
}

fn trade(
    desk: &mut Desk,
    options: &Options,
    stop: &AtomicBool,
    news: &Receiver<(usize, News)>,
    report: &mut dyn Write,
) -> Result<(), RunError> {
    let started = Instant::now();
    let mut next_tick = started;
    let mut next_heartbeat = started;
    let mut next_report = options.report_every.map(|every| started + every);
    let mut settle_until = None;
    loop {
        let now = Instant::now();
        if settle_until.is_none()
            && (stop.load(Ordering::SeqCst)
                || options.run_for.is_some_and(|limit| now - started >= limit))
        {
            settle_until = Some(now + TO_SETTLE);
        }
        if settle_until.is_some_and(|until| now >= until) {
            return Ok(());
        }
        if now >= next_tick {
            next_tick = (next_tick + TICK).max(now);
            if settle_until.is_none() {
                desk.act();
            }
            if now >= next_heartbeat {
                next_heartbeat = now + HEARTBEAT;
                desk.heartbeat();
            }
        }
        if let (Some(due), Some(every)) = (next_report, options.report_every)
            && now >= due
        {
            next_report = Some(due + every);
            writeln!(
                report,
                "after {} s: {}",
                (now - started).as_secs(),
                desk.health
            )
            .and_then(|()| report.flush())
            .map_err(RunError::Report)?;
        }
        match news.recv_timeout(next_tick.saturating_duration_since(Instant::now())) {
            Ok(first) => desk.hear(first)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(RunError::Connection("every connection stopped".into()));
            }
        }
    }
}
