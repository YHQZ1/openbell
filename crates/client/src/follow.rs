use std::io;
use std::net::TcpStream;
use std::thread;
use std::time::{Duration, Instant};

use openbell_protocol::soup::RejectCode;

use crate::connection::{ConnectError, Connection, Heard, Login, PATIENCE};
use crate::machines::Machines;

const BEFORE_TRYING_AGAIN: Duration = Duration::from_millis(200);
const THE_END: u64 = u64::MAX;
const A_MACHINE_CAN_BE_BEHIND_FOR: Duration = Duration::from_secs(5);

pub enum News {
    NewDay,
    Joined {
        socket: TcpStream,
        session: Vec<u8>,
        behind: u64,
    },
    Message(Vec<u8>),
    Lost,
    Failed(String),
}

struct Follower<F> {
    machines: Machines,
    behind_since: Option<Instant>,
    login: Login,
    heard: F,
    session: Vec<u8>,
    next: u64,
    last: Vec<u8>,
}

enum Ended {
    TryAgain,
    Lost,
    NobodyListening,
    Failed(String),
}

pub fn follow(
    machines: impl Into<Machines>,
    login: Login,
    heard: impl FnMut(News) -> bool + Send + 'static,
) {
    let mut follower = Follower {
        machines: machines.into(),
        behind_since: None,
        login,
        heard,
        session: Vec::new(),
        next: 1,
        last: Vec::new(),
    };
    thread::spawn(move || {
        loop {
            match follower.attach() {
                Ok(()) | Err(Ended::Lost) => {
                    let machines = &follower.machines;
                    thread::sleep(machines.again_after_losing(BEFORE_TRYING_AGAIN));
                }
                Err(Ended::TryAgain) => {
                    thread::sleep(follower.machines.try_next(BEFORE_TRYING_AGAIN));
                }
                Err(Ended::NobodyListening) => return,
                Err(Ended::Failed(why)) => {
                    let _heard = follower.tell(News::Failed(why));
                    return;
                }
            }
        }
    });
}

fn day(session: &[u8]) -> Option<&[u8]> {
    session
        .strip_prefix(b"OB")
        .filter(|day| day.len() == 8 && day.iter().all(u8::is_ascii_digit))
}

impl<F: FnMut(News) -> bool> Follower<F> {
    fn log_in(&self, session: &[u8], sequence: u64) -> Result<Connection, Ended> {
        Connection::log_in_within(
            self.machines.address(),
            &self.login,
            session,
            sequence,
            self.machines.answer_within(PATIENCE),
            self.machines.silent_after(PATIENCE),
        )
        .map_err(|error| match error {
            ConnectError::Network(_) => Ended::TryAgain,
            ConnectError::Refused(RejectCode::SessionNotAvailable) if !session.is_empty() => {
                Ended::TryAgain
            }
            ConnectError::Refused(_) => Ended::Failed(format!("{}: {error}", self.login.username)),
        })
    }

    fn turn_to(&mut self, session: Vec<u8>) -> Result<(), Ended> {
        if session == self.session {
            return Ok(());
        }
        if !self.session.is_empty() {
            let later = matches!(
                (day(&self.session), day(&session)),
                (Some(before), Some(now)) if now > before
            );
            if !later {
                return Err(self.unless_only_behind(format!(
                    "{}: the exchange is on an earlier trading day than it was, so its clock or \
                     its logs were changed",
                    self.login.username
                )));
            }
            self.next = 1;
            self.last.clear();
            self.tell(News::NewDay)?;
        }
        self.session = session;
        Ok(())
    }

    fn unless_only_behind(&mut self, why: String) -> Ended {
        let since = *self.behind_since.get_or_insert_with(Instant::now);
        if self.machines.several() && since.elapsed() < A_MACHINE_CAN_BE_BEHIND_FOR {
            Ended::TryAgain
        } else {
            Ended::Failed(why)
        }
    }

    fn lost_messages(&self) -> String {
        format!(
            "{}: the exchange has lost messages that were already received, so its log was \
             deleted or replaced",
            self.login.username
        )
    }

    fn resume(&self) -> Result<Connection, Ended> {
        if self.next == 1 {
            return self.log_in(&self.session, self.next);
        }
        let mut connection = self.log_in(&self.session, self.next - 1)?;
        loop {
            match connection.packets.listen() {
                Ok(Heard::Message(again)) if again == self.last => return Ok(connection),
                Ok(Heard::Message(_)) => return Err(Ended::Failed(self.lost_messages())),
                Ok(Heard::Heartbeat) => {}
                Err(_) => return Err(Ended::TryAgain),
            }
        }
    }

    fn attach(&mut self) -> Result<(), Ended> {
        let probe = self.log_in(&[], THE_END)?;
        probe.close();
        let end = probe.sequence;
        self.turn_to(probe.session)?;
        let Some(behind) = end.checked_sub(self.next) else {
            let why = self.lost_messages();
            return Err(self.unless_only_behind(why));
        };
        let mut connection = self.resume()?;
        self.machines.found();
        self.behind_since = None;
        self.tell(News::Joined {
            socket: connection.socket,
            session: self.session.clone(),
            behind,
        })?;
        let ended = loop {
            match connection.packets.listen() {
                Ok(Heard::Message(bytes)) => {
                    self.next += 1;
                    self.last.clone_from(&bytes);
                    self.tell(News::Message(bytes))?;
                }
                Ok(Heard::Heartbeat) => {}
                Err(error) => break error,
            }
        };
        self.tell(News::Lost)?;
        match ended.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Err(Ended::TryAgain),
            _ => Err(Ended::Lost),
        }
    }

    fn tell(&mut self, news: News) -> Result<(), Ended> {
        if (self.heard)(news) {
            Ok(())
        } else {
            Err(Ended::NobodyListening)
        }
    }
}
