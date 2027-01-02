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
use crate::cluster::{self, Cluster};
use crate::config::{Config, ConfigError};
use crate::gateway::{Gateway, Port, Take};
use crate::market::{Market, Started};
use crate::today::Current;

const COMMANDS_WAITING: usize = 1_024;

pub type Clock = Box<dyn FnMut() -> u64 + Send>;

pub struct Options {
    pub logs: PathBuf,
    pub orders: TcpListener,
    pub feed: TcpListener,
    pub door: Option<TcpListener>,
    pub clock: Clock,
    pub trace: Option<Box<dyn Write + Send>>,
    pub cluster: Option<Cluster>,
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
    SharedFolder,
    Cluster(String),
    Diverged { number: u64, ours: u64, leader: u64 },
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
            Self::SharedFolder => f.write_str(
                "this folder has a ballot, so it belongs to one of three machines: start it with \
                 --machine and --machines, or delete the ballot file to run on one machine again",
            ),
            Self::Cluster(problem) => f.write_str(problem),
            Self::Diverged {
                number,
                ours,
                leader,
            } => write!(
                f,
                "after message {number} this machine's state is {ours:016x} and the leader's is \
                 {leader:016x}: the copies differ"
            ),
        }
    }
}

impl std::error::Error for Error {}

impl From<openbell_sequencer::Error> for Error {
    fn from(error: openbell_sequencer::Error) -> Self {
        Self::Log(error)
    }
}

struct Ready {
    current: Arc<Current>,
    take: Take,
    open: bool,
    messages: u64,
    fingerprint: u64,
    discarded_bytes: u64,
    run: Box<dyn FnOnce(Arc<Gateway>) -> io::Result<JoinHandle<Error>> + Send>,
}

fn alone<D>(
    disk: D,
    logs: PathBuf,
    config: &Config,
    clock: Clock,
    trace: Option<Box<dyn Write + Send>>,
) -> Result<Ready, Error>
where
    D: Disk + Send + 'static,
    D::File: Send + 'static,
{
    if disk.exists(&logs.join("ballot")).map_err(Error::Folder)? {
        return Err(Error::SharedFolder);
    }
    let Started {
        market,
        current,
        discarded_bytes,
    } = Market::start(
        disk,
        logs,
        config.setup.clone(),
        config
            .accounts
            .iter()
            .map(|&(account, _)| account)
            .collect(),
        clock,
        trace,
    )?;
    let (commands, waiting) = sync_channel(COMMANDS_WAITING);
    let messages = market.messages();
    let fingerprint = market.fingerprint();
    Ok(Ready {
        current,
        take: Box::new(move |day, command| commands.send((day, command)).is_ok()),
        open: true,
        messages,
        fingerprint,
        discarded_bytes,
        run: Box::new(move |_| {
            thread::Builder::new()
                .name("engine".into())
                .spawn(move || market.run(&waiting))
        }),
    })
}

pub struct Server {
    pub orders: SocketAddr,
    pub feed: SocketAddr,
    pub door: Option<SocketAddr>,
    pub status: Option<SocketAddr>,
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
        let Options {
            logs,
            orders: orders_listener,
            feed: feed_listener,
            door: door_listener,
            clock,
            trace,
            cluster,
        } = options;
        let door_listener = door_listener.filter(|_| config.door.is_some());
        let orders = orders_listener.local_addr().map_err(Error::Network)?;
        let feed = feed_listener.local_addr().map_err(Error::Network)?;
        let door = door_listener
            .as_ref()
            .map(TcpListener::local_addr)
            .transpose()
            .map_err(Error::Network)?;
        let status = cluster
            .as_ref()
            .and_then(|cluster| cluster.status.as_ref())
            .map(TcpListener::local_addr)
            .transpose()
            .map_err(Error::Network)?;

        let Ready {
            current,
            take,
            open,
            messages,
            fingerprint,
            discarded_bytes,
            run,
        } = match cluster {
            Some(cluster) => {
                let started = cluster::start(disk, logs, &config, cluster, clock, trace)?;
                Ready {
                    current: started.current,
                    take: started.take,
                    open: false,
                    messages: started.messages,
                    fingerprint: started.fingerprint,
                    discarded_bytes: started.discarded_bytes,
                    run: started.run,
                }
            }
            None => alone(disk, logs, &config, clock, trace)?,
        };

        let session = current.get().session.clone();
        let gateway = Arc::new(Gateway::new(config, current, take));
        if open {
            gateway.open();
        }
        let engine = run(Arc::clone(&gateway)).map_err(Error::Network)?;
        let listeners = [
            (Some(orders_listener), Port::Orders),
            (Some(feed_listener), Port::Feed),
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
            status,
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
