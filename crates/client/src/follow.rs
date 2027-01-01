use std::net::{SocketAddr, TcpStream};
use std::thread;
use std::time::Duration;

use openbell_protocol::soup::RejectCode;

use crate::connection::{ConnectError, Connection, Heard, Login};

const BEFORE_TRYING_AGAIN: Duration = Duration::from_millis(200);
const THE_END: u64 = u64::MAX;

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
    address: SocketAddr,
    login: Login,
    heard: F,
    session: Vec<u8>,
    next: u64,
    last: Vec<u8>,
}

enum Ended {
    TryAgain,
    NobodyListening,
    Failed(String),
}

pub fn follow(address: SocketAddr, login: Login, heard: impl FnMut(News) -> bool + Send + 'static) {
    let mut follower = Follower {
        address,
        login,
        heard,
        session: Vec::new(),
        next: 1,
        last: Vec::new(),
    };
    thread::spawn(move || {
        loop {
            match follower.attach() {
                Ok(()) | Err(Ended::TryAgain) => thread::sleep(BEFORE_TRYING_AGAIN),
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
        Connection::log_in(self.address, &self.login, session, sequence).map_err(|error| {
            match error {
                ConnectError::Network(_) => Ended::TryAgain,
                ConnectError::Refused(RejectCode::SessionNotAvailable) if !session.is_empty() => {
                    Ended::TryAgain
                }
                ConnectError::Refused(_) => {
                    Ended::Failed(format!("{}: {error}", self.login.username))
                }
            }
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
                return Err(Ended::Failed(format!(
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

    fn lost_messages(&self) -> Ended {
        Ended::Failed(format!(
            "{}: the exchange has lost messages that were already received, so its log was \
             deleted or replaced",
            self.login.username
        ))
    }

    fn resume(&self) -> Result<Connection, Ended> {
        if self.next == 1 {
            return self.log_in(&self.session, self.next);
        }
        let mut connection = self.log_in(&self.session, self.next - 1)?;
        loop {
            match connection.packets.listen() {
                Ok(Heard::Message(again)) if again == self.last => return Ok(connection),
                Ok(Heard::Message(_)) => return Err(self.lost_messages()),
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
            return Err(self.lost_messages());
        };
        let mut connection = self.resume()?;
        self.tell(News::Joined {
            socket: connection.socket,
            session: self.session.clone(),
            behind,
        })?;
        while let Ok(heard) = connection.packets.listen() {
            if let Heard::Message(bytes) = heard {
                self.next += 1;
                self.last.clone_from(&bytes);
                self.tell(News::Message(bytes))?;
            }
        }
        self.tell(News::Lost)
    }

    fn tell(&mut self, news: News) -> Result<(), Ended> {
        if (self.heard)(news) {
            Ok(())
        } else {
            Err(Ended::NobodyListening)
        }
    }
}
