use std::fmt;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::sync_channel;
use std::thread::{self, JoinHandle};

use openbell_engine::DecodeError;
use openbell_sequencer::Disk;

use crate::clock::Day;
use crate::config::{Config, ConfigError};
use crate::gateway::{Gateway, Port};
use crate::market::{Market, Started};

const COMMANDS_WAITING: usize = 1_024;

pub type Clock = Box<dyn FnMut() -> u64 + Send>;

pub struct Options {
    pub logs: PathBuf,
    pub orders: TcpListener,
    pub feed: TcpListener,
    pub door: Option<TcpListener>,
    pub clock: Clock,
    pub trace: Option<Box<dyn Write + Send>>,
}

#[derive(Debug)]
pub enum Error {
    Log(openbell_sequencer::Error),
    Command(DecodeError),
    SetupChanged,
    Folder(io::Error),
    LaterDay(Day),
    NewDay(ConfigError),
    Network(io::Error),
    Trace(io::Error),
    Panicked,
    Stopped,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Log(error) => write!(f, "the log: {error}"),
            Self::Command(error) => write!(f, "a message in the log cannot be read: {error}"),
            Self::SetupChanged => f.write_str(
                "the stocks, accounts or deposits in the config differ from the ones this log \
                 was started with",
            ),
            Self::Folder(error) => write!(f, "the folder of logs: {error}"),
            Self::LaterDay(day) => write!(
                f,
                "there is already a log for {day}, which is after today by this clock"
            ),
            Self::NewDay(error) => write!(f, "cannot open the new day: {error}"),
            Self::Network(error) => write!(f, "network: {error}"),
            Self::Trace(error) => write!(f, "cannot print fingerprints: {error}"),
            Self::Panicked => f.write_str("the engine thread failed"),
            Self::Stopped => f.write_str("no more orders can arrive"),
        }
    }
}

impl std::error::Error for Error {}

impl From<openbell_sequencer::Error> for Error {
    fn from(error: openbell_sequencer::Error) -> Self {
        Self::Log(error)
    }
}

pub struct Server {
    pub orders: SocketAddr,
    pub feed: SocketAddr,
    pub door: Option<SocketAddr>,
    pub session: String,
    pub messages: u64,
    pub fingerprint: u64,
    pub discarded_bytes: u64,
    engine: JoinHandle<Error>,
}

impl Server {
    pub fn start<D>(disk: D, config: Config, options: Options) -> Result<Self, Error>
    where
        D: Disk + Send + 'static,
        D::File: Send + 'static,
    {
        let Started {
            market,
            current,
            discarded_bytes,
        } = Market::start(
            disk,
            options.logs,
            config.setup.clone(),
            config
                .accounts
                .iter()
                .map(|&(account, _)| account)
                .collect(),
            options.clock,
            options.trace,
        )?;

        let session = current.get().session.clone();
        let (commands, waiting) = sync_channel(COMMANDS_WAITING);
        let door_listener = options.door.filter(|_| config.door.is_some());
        let gateway = Arc::new(Gateway::new(config, current, commands));
        let orders = options.orders.local_addr().map_err(Error::Network)?;
        let feed = options.feed.local_addr().map_err(Error::Network)?;
        let door = door_listener
            .as_ref()
            .map(TcpListener::local_addr)
            .transpose()
            .map_err(Error::Network)?;
        let messages = market.messages();
        let fingerprint = market.fingerprint();
        let engine = thread::Builder::new()
            .name("engine".into())
            .spawn(move || market.run(&waiting))
            .map_err(Error::Network)?;
        let listeners = [
            (Some(options.orders), Port::Orders),
            (Some(options.feed), Port::Feed),
            (door_listener, Port::Door),
        ];
        for (listener, port) in listeners {
            let Some(listener) = listener else {
                continue;
            };
            let gateway = Arc::clone(&gateway);
            thread::Builder::new()
                .name("accept".into())
                .spawn(move || gateway.accept(&listener, port))
                .map_err(Error::Network)?;
        }
        Ok(Self {
            orders,
            feed,
            door,
            session,
            messages,
            fingerprint,
            discarded_bytes,
            engine,
        })
    }

    pub fn wait(self) -> Error {
        self.engine.join().unwrap_or(Error::Panicked)
    }
}
