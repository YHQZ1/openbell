use std::io::Write;
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use openbell_client::{Login, Machines, News, follow, send};
use openbell_protocol::soup::ClientPacket;

use super::board::Board;
use super::watcher::Watcher;
use crate::wire::{Command, Outgoing, Rejected};

const HEARTBEAT: Duration = Duration::from_secs(1);

pub struct Live {
    board: Mutex<Board>,
    started: Instant,
}

impl Live {
    #[must_use]
    pub fn follow(machines: impl Into<Machines>, login: Login) -> Arc<Self> {
        let live = Arc::new(Self {
            board: Mutex::default(),
            started: Instant::now(),
        });
        let socket: Arc<Mutex<Option<TcpStream>>> = Arc::default();
        keep_alive(Arc::clone(&socket));
        let heard = Arc::clone(&live);
        follow(machines, login, move |news| {
            heard.hear(news, &socket);
            true
        });
        live
    }

    fn hear(&self, news: News, socket: &Mutex<Option<TcpStream>>) {
        let now = self.started.elapsed();
        match news {
            News::NewDay => {
                say("a new trading day has started");
                lock(&self.board).new_day();
            }
            News::Joined {
                socket: joined,
                session,
                behind,
            } => {
                say(&format!(
                    "connected to the exchange, {behind} messages behind"
                ));
                *lock(socket) = Some(joined);
                lock(&self.board).joined(&session, behind, now);
            }
            News::Message(bytes) => lock(&self.board).message(&bytes, now),
            News::Lost => {
                say("lost the exchange, trying again");
                *lock(socket) = None;
                lock(&self.board).lost(now);
            }
            News::Failed(why) => {
                say(&why);
                *lock(socket) = None;
                lock(&self.board).failed(format!(
                    "{why}. Restart the market data service to start again"
                ));
            }
        }
    }

    pub(crate) fn messages(&self, watcher: &mut Watcher) -> Vec<Outgoing> {
        let mut board = lock(&self.board);
        watcher.messages(&mut board, self.started.elapsed())
    }

    pub(crate) fn handle(&self, watcher: &mut Watcher, command: Result<Command, Rejected>) {
        watcher.handle(command, &lock(&self.board));
    }
}

fn keep_alive(socket: Arc<Mutex<Option<TcpStream>>>) {
    thread::spawn(move || {
        loop {
            thread::sleep(HEARTBEAT);
            if let Some(socket) = lock(&socket).as_ref()
                && send(socket, &ClientPacket::Heartbeat).is_err()
            {
                let _closed = socket.shutdown(Shutdown::Both);
            }
        }
    });
}

fn say(line: &str) {
    let _written = writeln!(std::io::stderr(), "{line}");
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
