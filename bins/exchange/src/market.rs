use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use openbell_engine::{Account, Command, Engine, RULES_VERSION};
use openbell_sequencer::{Disk, Header, Log, Mark};

use crate::book::Book;
use crate::clock::Day;
use crate::config::try_out;
use crate::entry::Entry;
use crate::logs;
use crate::server::{Clock, Error};
use crate::today::Current;

pub(crate) const MOST_IN_A_BATCH: usize = 4_000;
pub(crate) const COMMANDS_WAITING: usize = MOST_IN_A_BATCH;
const LOOKS_AT_THE_CLOCK_EVERY: Duration = Duration::from_millis(100);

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
    log: Log<D::File>,
    book: Book,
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
        let book = Book::new(day, &accounts);
        let mut market = Self {
            disk,
            folder,
            setup,
            accounts,
            clock,
            trace,
            current: Arc::new(Current::new(Arc::clone(&book.today))),
            log,
            book,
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
        self.log.end().number - self.log.previous().number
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
        let previous = self.log.end();
        self.log = create(&self.disk, &self.folder, day, previous, &opening, now)?;
        let ended = std::mem::replace(&mut self.book, Book::new(day, &self.accounts));
        self.replay(false)?;
        self.current.set(Arc::clone(&self.book.today));
        ended.today.end();
        Ok(())
    }

    fn replay(&mut self, check_setup: bool) -> Result<u64, Error> {
        write_line(&mut self.trace, format_args!("day {}", self.book.today.day))?;
        let mut expected = self.setup.iter().filter(|_| check_setup);
        let mut applied = 0;
        let mut opening = self.log.opening();
        let mut entries = self.log.entries();
        loop {
            let (number, time, bytes) = if let Some(entry) = opening.next_entry()? {
                (None, entry.time, entry.bytes)
            } else if let Some(stored) = entries.next_entry()? {
                (Some(stored.number), stored.time, stored.bytes)
            } else {
                break;
            };
            let command = match Entry::decode(bytes).map_err(Error::Command)? {
                Entry::Command(command) => command,
                Entry::Empty | Entry::NewDay(_) => continue,
            };
            if expected.next().is_some_and(|expected| *expected != command) {
                return Err(Error::SetupChanged);
            }
            self.book
                .apply(self.book.today.day.engine_time(time), &command);
            applied += 1;
            if let Some(number) = number {
                write_state(&mut self.trace, number, &self.book.engine)?;
            }
            self.book.deliver();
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
        let term = self.log.end().term.max(1);
        let stamps = with_entries(commands, &times, |entries| self.log.append(term, entries))?;
        for (command, stamp) in commands.iter().zip(stamps) {
            self.book.apply(day.engine_time(stamp.time), command);
            write_state(&mut self.trace, stamp.number, &self.book.engine)?;
        }
        flush(&mut self.trace)?;
        self.book.deliver();
        Ok(())
    }
}

pub(crate) fn header(day: Day) -> Header {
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

fn with_entries<T>(
    commands: &[Command],
    times: &[u64],
    take: impl FnOnce(&[openbell_sequencer::Entry<'_>]) -> T,
) -> T {
    let mut bytes = Vec::new();
    let mut ends = Vec::with_capacity(commands.len());
    for command in commands {
        command.encode(&mut bytes);
        ends.push(bytes.len());
    }
    let mut start = 0;
    let entries: Vec<openbell_sequencer::Entry<'_>> = ends
        .iter()
        .zip(times)
        .map(|(&end, &time)| {
            let entry = openbell_sequencer::Entry {
                time,
                bytes: &bytes[start..end],
            };
            start = end;
            entry
        })
        .collect();
    take(&entries)
}

pub(crate) fn write_line(
    to: &mut Option<Box<dyn Write + Send>>,
    line: std::fmt::Arguments<'_>,
) -> Result<(), Error> {
    if let Some(to) = to {
        writeln!(to, "{line}").map_err(Error::Trace)?;
    }
    Ok(())
}

pub(crate) fn write_state(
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

pub(crate) fn flush(to: &mut Option<Box<dyn Write + Send>>) -> Result<(), Error> {
    to.as_mut()
        .map_or(Ok(()), |to| to.flush())
        .map_err(Error::Trace)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::sync_channel;

    use openbell_engine::{ClientOrderId, TimeInForce};
    use openbell_protocol::itch::{Side, Symbol};
    use openbell_sequencer::OsDisk;

    use super::*;
    use crate::clock::parse_time;

    fn order(request: u32) -> Command {
        Command::Enter {
            account: Account(1),
            request,
            side: Side::Buy,
            shares: 1,
            symbol: Symbol(*b"AAPL    "),
            price: 100,
            time_in_force: TimeInForce::Day,
            client_order_id: ClientOrderId([b' '; 14]),
        }
    }

    #[test]
    fn what_is_waiting_is_saved_in_as_few_batches_as_can_hold_it() {
        let folder = tempfile::tempdir().unwrap();
        let noon = parse_time("20270104T120000").unwrap();
        let today = Day::of(noon);
        let market = Market::start(
            OsDisk,
            folder.path().to_owned(),
            vec![Command::OpenMarket],
            vec![Account(1)],
            Box::new(move || noon),
            None,
        )
        .unwrap()
        .market;
        let (send, waiting) = sync_channel(MOST_IN_A_BATCH + 5);
        for request in 1..=MOST_IN_A_BATCH as u32 + 5 {
            send.send((today, order(request))).unwrap();
        }
        drop(send);

        assert!(matches!(market.run(&waiting), Error::Stopped));

        let log = Log::open(&logs::path(folder.path(), today), header(today)).unwrap();
        let mut batches = log.batches_from(2).unwrap();
        let mut sizes = Vec::new();
        while let Some(batch) = batches.next_batch().unwrap() {
            sizes.push(batch.entries().count());
        }
        assert_eq!(sizes, [MOST_IN_A_BATCH, 5]);
    }
}
