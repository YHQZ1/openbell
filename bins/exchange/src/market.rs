use std::collections::BTreeSet;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use openbell_engine::{Account, Command, Engine, Event, RULES_VERSION};
use openbell_protocol::door;
use openbell_sequencer::{Disk, Entry, Header, Log, Mark};

use crate::clock::Day;
use crate::config::try_out;
use crate::logs;
use crate::server::{Clock, Error};
use crate::today::{Current, To, Today};
use crate::translate::outbound;

const MOST_IN_A_BATCH: usize = 1_000;
const TERM: u64 = 1;
const LOOKS_AT_THE_CLOCK_EVERY: Duration = Duration::from_millis(100);

#[derive(Default)]
struct Outbox {
    bytes: Vec<u8>,
    messages: Vec<(To, usize)>,
}

impl Outbox {
    fn put(&mut self, to: To, write: impl FnOnce(&mut Vec<u8>)) {
        write(&mut self.bytes);
        self.messages.push((to, self.bytes.len()));
    }

    fn deliver(&mut self, today: &Today) {
        let mut start = 0;
        let mut touched = BTreeSet::new();
        for &(to, end) in &self.messages {
            today.stream(to).push(&self.bytes[start..end]);
            touched.insert(to);
            start = end;
        }
        for to in touched {
            today.stream(to).announce();
        }
        self.bytes.clear();
        self.messages.clear();
    }
}

struct Book<D: Disk> {
    today: Arc<Today>,
    log: Log<D::File>,
    engine: Engine,
}

pub(crate) struct Started<D: Disk> {
    pub(crate) market: Market<D>,
    pub(crate) current: Arc<Current>,
    pub(crate) discarded_bytes: u64,
}

pub(crate) struct Market<D: Disk> {
    disk: D,
    folder: PathBuf,
    setup: Vec<Command>,
    accounts: Vec<Account>,
    clock: Clock,
    trace: Option<Box<dyn Write + Send>>,
    current: Arc<Current>,
    book: Book<D>,
    events: Vec<Event>,
    outbox: Outbox,
}

impl<D: Disk> Market<D> {
    pub(crate) fn start(
        disk: D,
        folder: PathBuf,
        setup: Vec<Command>,
        accounts: Vec<Account>,
        mut clock: Clock,
        trace: Option<Box<dyn Write + Send>>,
    ) -> Result<Started<D>, Error> {
        let now = clock();
        let today = Day::of(now);
        let newest = logs::newest(&folder).map_err(Error::Folder)?;
        if let Some(later) = newest.filter(|&newest| newest > today) {
            return Err(Error::LaterDay(later));
        }
        let day = newest.unwrap_or(today);
        let log = match newest {
            Some(day) => Log::open_on(&disk, &logs::path(&folder, day), header(day), |_| Ok(()))?,
            None => create(&disk, &folder, day, Mark::default(), &setup, now)?,
        };
        let discarded_bytes = log.discarded_bytes();
        let first = Arc::new(Today::new(day, accounts.iter().copied()));
        let mut market = Self {
            disk,
            folder,
            setup,
            accounts,
            clock,
            trace,
            current: Arc::new(Current::new(Arc::clone(&first))),
            book: Book {
                today: first,
                log,
                engine: Engine::default(),
            },
            events: Vec::new(),
            outbox: Outbox::default(),
        };
        let applied = market.replay(day == today)?;
        if day < today {
            market.open_day(today)?;
        } else if applied == 0 {
            market.commit(&market.setup.clone())?;
        }
        Ok(Started {
            current: Arc::clone(&market.current),
            market,
            discarded_bytes,
        })
    }

    pub(crate) fn messages(&self) -> u64 {
        self.book.log.end().number - self.book.log.previous().number
    }

    pub(crate) fn fingerprint(&self) -> u64 {
        self.book.engine.fingerprint()
    }

    pub(crate) fn run(mut self, commands: &Receiver<(Day, Command)>) -> Error {
        let mut batch = Vec::new();
        loop {
            let first = match commands.recv_timeout(LOOKS_AT_THE_CLOCK_EVERY) {
                Ok(first) => Some(first),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return Error::Stopped,
            };
            let today = Day::of((self.clock)());
            if today > self.book.today.day
                && let Err(error) = self.open_day(today)
            {
                self.current.get().close();
                return error;
            }
            let Some(first) = first else {
                continue;
            };
            let day = self.book.today.day;
            batch.clear();
            batch.extend(
                [first]
                    .into_iter()
                    .chain(commands.try_iter().take(MOST_IN_A_BATCH - 1))
                    .filter(|&(sent_on, _)| sent_on == day)
                    .map(|(_, command)| command),
            );
            if !batch.is_empty()
                && let Err(error) = self.commit(&batch)
            {
                self.current.get().close();
                return error;
            }
        }
    }

    fn open_day(&mut self, day: Day) -> Result<(), Error> {
        if self.book.engine.is_open() {
            self.commit(&[Command::CloseMarket])?;
        }
        let mut opening = self.setup.clone();
        opening.extend(self.book.engine.carry_over());
        try_out(&opening).map_err(Error::NewDay)?;
        let now = (self.clock)();
        let previous = self.book.log.end();
        let log = create(&self.disk, &self.folder, day, previous, &opening, now)?;
        let today = Arc::new(Today::new(day, self.accounts.iter().copied()));
        let ended = std::mem::replace(
            &mut self.book,
            Book {
                today,
                log,
                engine: Engine::default(),
            },
        );
        self.replay(false)?;
        self.current.set(Arc::clone(&self.book.today));
        ended.today.end();
        Ok(())
    }

    fn replay(&mut self, check_setup: bool) -> Result<u64, Error> {
        write_line(&mut self.trace, format_args!("day {}", self.book.today.day))?;
        let mut expected = self.setup.iter().filter(|_| check_setup);
        let mut applied = 0;
        let mut opening = self.book.log.opening();
        let mut entries = self.book.log.entries();
        loop {
            let (number, time, bytes) = if let Some(entry) = opening.next_entry()? {
                (None, entry.time, entry.bytes)
            } else if let Some(stored) = entries.next_entry()? {
                (Some(stored.number), stored.time, stored.bytes)
            } else {
                break;
            };
            let command = Command::decode(bytes).map_err(Error::Command)?;
            if expected.next().is_some_and(|expected| *expected != command) {
                return Err(Error::SetupChanged);
            }
            self.book.engine.apply(time, &command, &mut self.events);
            applied += 1;
            if let Some(number) = number {
                write_state(&mut self.trace, number, &self.book.engine)?;
            }
            route(
                &command,
                &self.book.engine,
                &mut self.events,
                &mut self.outbox,
            );
            self.outbox.deliver(&self.book.today);
        }
        flush(&mut self.trace)?;
        Ok(applied)
    }

    fn commit(&mut self, commands: &[Command]) -> Result<(), Error> {
        let day = self.book.today.day;
        let times: Vec<u64> = commands
            .iter()
            .map(|_| day.time_of_day((self.clock)()))
            .collect();
        let stamps = with_entries(commands, &times, |entries| {
            self.book.log.append(TERM, entries)
        })?;
        for (command, stamp) in commands.iter().zip(stamps) {
            self.book
                .engine
                .apply(stamp.time, command, &mut self.events);
            write_state(&mut self.trace, stamp.number, &self.book.engine)?;
            route(
                command,
                &self.book.engine,
                &mut self.events,
                &mut self.outbox,
            );
        }
        flush(&mut self.trace)?;
        self.outbox.deliver(&self.book.today);
        Ok(())
    }
}

fn header(day: Day) -> Header {
    Header {
        trading_day: day.number(),
        rules_version: RULES_VERSION,
    }
}

fn create<D: Disk>(
    disk: &D,
    folder: &std::path::Path,
    day: Day,
    previous: Mark,
    commands: &[Command],
    now: u64,
) -> Result<Log<D::File>, Error> {
    let times = vec![day.time_of_day(now); commands.len()];
    let path = logs::path(folder, day);
    Ok(with_entries(commands, &times, |entries| {
        Log::create_with_on(disk, &path, header(day), previous, entries)
    })?)
}

fn with_entries<T>(commands: &[Command], times: &[u64], take: impl FnOnce(&[Entry<'_>]) -> T) -> T {
    let mut bytes = Vec::new();
    let mut ends = Vec::with_capacity(commands.len());
    for command in commands {
        command.encode(&mut bytes);
        ends.push(bytes.len());
    }
    let mut start = 0;
    let entries: Vec<Entry<'_>> = ends
        .iter()
        .zip(times)
        .map(|(&end, &time)| {
            let entry = Entry {
                time,
                bytes: &bytes[start..end],
            };
            start = end;
            entry
        })
        .collect();
    take(&entries)
}

fn write_line(
    to: &mut Option<Box<dyn Write + Send>>,
    line: std::fmt::Arguments<'_>,
) -> Result<(), Error> {
    if let Some(to) = to {
        writeln!(to, "{line}").map_err(Error::Trace)?;
    }
    Ok(())
}

fn write_state(
    to: &mut Option<Box<dyn Write + Send>>,
    number: u64,
    engine: &Engine,
) -> Result<(), Error> {
    if to.is_some() {
        let state = engine.fingerprint();
        write_line(to, format_args!("message {number} state {state:016x}"))?;
    }
    Ok(())
}

fn flush(to: &mut Option<Box<dyn Write + Send>>) -> Result<(), Error> {
    to.as_mut()
        .map_or(Ok(()), |to| to.flush())
        .map_err(Error::Trace)
}

fn route(command: &Command, engine: &Engine, events: &mut Vec<Event>, outbox: &mut Outbox) {
    let refused = events
        .iter()
        .any(|event| matches!(event, Event::Refused { .. }));
    match *command {
        Command::Join { account, amount } => {
            let account_number = account.0;
            let reply = if refused {
                door::Reply::JoinRefused {
                    account: account_number,
                }
            } else {
                door::Reply::Joined {
                    account: account_number,
                    cash: amount,
                }
            };
            outbox.put(To::Door, |bytes| reply.encode(bytes));
        }
        Command::DepositShares {
            account,
            symbol,
            shares,
        } if !refused && engine.joined(account) => {
            let reply = door::Reply::Holds {
                account: account.0,
                symbol,
                shares,
            };
            outbox.put(To::Door, |bytes| reply.encode(bytes));
        }
        _ => {}
    }
    for event in events.drain(..) {
        match event {
            Event::Reply(reply) => {
                let mut message = Vec::new();
                outbound(&reply).encode(&mut message);
                let account = reply.account;
                let through_the_door = account.0 >= door::FIRST_ACCOUNT;
                if !through_the_door || engine.joined(account) {
                    outbox.put(To::Account(account), |bytes| {
                        bytes.extend_from_slice(&message);
                    });
                }
                if through_the_door {
                    let reply = door::Reply::Order {
                        account: account.0,
                        message: &message,
                    };
                    outbox.put(To::Door, |bytes| reply.encode(bytes));
                }
            }
            Event::Feed(message) => outbox.put(To::Feed, |bytes| {
                message
                    .encode(bytes)
                    .expect("the engine publishes only what ITCH can carry");
            }),
            Event::Refused { .. } => {}
        }
    }
}
