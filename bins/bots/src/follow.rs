use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc::SyncSender;
use std::thread;
use std::time::Duration;

use crate::config::Login;
use crate::connection::{ConnectError, Connection, Heard};

const BEFORE_TRYING_AGAIN: Duration = Duration::from_millis(200);
const THE_END: u64 = u64::MAX;

pub(crate) enum News {
    Joined {
        from: usize,
        socket: TcpStream,
        behind: u64,
    },
    Message {
        from: usize,
        bytes: Vec<u8>,
    },
    Lost {
        from: usize,
    },
    Failed(String),
}

struct Follower {
    address: SocketAddr,
    login: Login,
    from: usize,
    news: SyncSender<News>,
    session: Vec<u8>,
    next: u64,
}

enum Ended {
    TryAgain,
    NobodyListening,
    Failed(String),
}

pub(crate) fn follow(address: SocketAddr, login: Login, from: usize, news: SyncSender<News>) {
    let mut follower = Follower {
        address,
        login,
        from,
        news,
        session: Vec::new(),
        next: 1,
    };
    thread::spawn(move || {
        loop {
            match follower.attach() {
                Ok(()) | Err(Ended::TryAgain) => thread::sleep(BEFORE_TRYING_AGAIN),
                Err(Ended::NobodyListening) => return,
                Err(Ended::Failed(why)) => {
                    let _sent = follower.news.send(News::Failed(why));
                    return;
                }
            }
        }
    });
}

impl Follower {
    fn log_in(&self, sequence: u64) -> Result<Connection, Ended> {
        Connection::log_in(self.address, &self.login, &self.session, sequence).map_err(|error| {
            match error {
                ConnectError::Network(_) => Ended::TryAgain,
                ConnectError::Refused(_) => {
                    Ended::Failed(format!("{}: {error}", self.login.username))
                }
            }
        })
    }

    fn attach(&mut self) -> Result<(), Ended> {
        let probe = self.log_in(THE_END)?;
        probe.close();
        let end = probe.sequence;
        self.session = probe.session;
        let Some(behind) = end.checked_sub(self.next) else {
            return Err(Ended::Failed(format!(
                "{}: the exchange has lost messages that were already received, so its log was \
                 deleted or replaced",
                self.login.username
            )));
        };
        let mut connection = self.log_in(self.next)?;
        self.tell(News::Joined {
            from: self.from,
            socket: connection.socket,
            behind,
        })?;
        while let Ok(heard) = connection.packets.listen() {
            if let Heard::Message(bytes) = heard {
                self.next += 1;
                self.tell(News::Message {
                    from: self.from,
                    bytes,
                })?;
            }
        }
        self.tell(News::Lost { from: self.from })
    }

    fn tell(&self, news: News) -> Result<(), Ended> {
        self.news.send(news).map_err(|_| Ended::NobodyListening)
    }
}
