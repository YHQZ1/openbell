use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::sync_channel;
use std::thread::{self, JoinHandle};

use openbell_engine::{DecodeError, RULES_VERSION};
use openbell_sequencer::{Disk, Header, Log};

use crate::clock::Day;
use crate::config::Config;
use crate::gateway::{Gateway, Port};
use crate::market::{Market, Streams};
use crate::stream::Stream;

const COMMANDS_WAITING: usize = 1_024;

pub type Clock = Box<dyn FnMut() -> u64 + Send>;

pub struct Options {
    pub log: PathBuf,
    pub day: Day,
    pub orders: TcpListener,
    pub feed: TcpListener,
    pub clock: Clock,
    pub trace: Option<Box<dyn Write + Send>>,
}

#[derive(Debug)]
pub enum Error {
    Log(openbell_sequencer::Error),
    Command(DecodeError),
    SetupChanged,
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
    pub session: String,
    pub messages: u64,
    pub fingerprint: u64,
    pub discarded_bytes: u64,
    engine: JoinHandle<Error>,
}

impl Server {
    pub fn start<D>(disk: &D, config: Config, options: Options) -> Result<Self, Error>
    where
        D: Disk,
        D::File: Send + 'static,
    {
        let header = Header {
            trading_day: options.day.number(),
            rules_version: RULES_VERSION,
        };
        let exists = disk
            .exists(&options.log)
            .map_err(openbell_sequencer::Error::Io)?;
        let log = if exists {
            Log::open_on(disk, &options.log, header)?
        } else {
            Log::create_on(disk, &options.log, header)?
        };
        let discarded_bytes = log.discarded_bytes();

        let streams = Arc::new(Streams {
            replies: config
                .accounts
                .iter()
                .map(|&(account, _)| (account, Stream::default()))
                .collect::<BTreeMap<_, _>>(),
            feed: Stream::default(),
        });
        let market = Market::recover(
            log,
            &config.setup,
            Arc::clone(&streams),
            options.clock,
            options.trace,
        )?;

        let session = format!("OB{}", options.day);
        let (commands, waiting) = sync_channel(COMMANDS_WAITING);
        let gateway = Arc::new(Gateway::new(config, session.clone(), streams, commands));
        let orders = options.orders.local_addr().map_err(Error::Network)?;
        let feed = options.feed.local_addr().map_err(Error::Network)?;
        let messages = market.messages();
        let fingerprint = market.fingerprint();
        let engine = thread::Builder::new()
            .name("engine".into())
            .spawn(move || market.run(&waiting))
            .map_err(Error::Network)?;
        for (listener, port) in [(options.orders, Port::Orders), (options.feed, Port::Feed)] {
            let gateway = Arc::clone(&gateway);
            thread::Builder::new()
                .name("accept".into())
                .spawn(move || gateway.accept(&listener, port))
                .map_err(Error::Network)?;
        }
        Ok(Self {
            orders,
            feed,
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
