mod files;
mod net;
mod pace;
mod status;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use openbell_engine::{Account, Command, RULES_VERSION};
use openbell_protocol::status::{Role, Status};
use openbell_raft::{Action, Id, Message, Raft, Source};
use openbell_sequencer::Disk;
use sha2::{Digest, Sha256};

pub use net::Notices;

use crate::book::Book;
use crate::clock::Day;
use crate::config::{Config, try_out};
use crate::entry::Entry;
use crate::gateway::{Gateway, Take};
use crate::market::{flush, write_line, write_state};
use crate::peer::{self, Frame, Hello, State, encode_raft};
use crate::server::{Clock, Error};
use crate::today::Current;

use files::{Batch, Done, Files, Job, Start};
use net::{Deliver, Peers};
use pace::Pace;

const TICK: Duration = Duration::from_millis(5);
const EVENTS_AT_ONCE: usize = 64;
const APPLIED_AT_ONCE: u64 = 1_000;
const MOST_IN_A_BATCH: usize = 1_000;
const MOST_UNSAVED: usize = 2;
const MOST_UNCOMMITTED: u64 = 10_000;
const MOST_HELD: usize = 32;
const MOST_RECENT_BYTES: usize = 32 * 1024 * 1024;
const COMPARE_EVERY: u64 = 10_000;
const POINTS_KEPT: usize = 64;
const EVENTS_WAITING: usize = 256;
const COMMANDS_WAITING: usize = 1_024;
const SAY_TO_COMPARE_EVERY: Duration = Duration::from_millis(100);
const WARN_EVERY: Duration = Duration::from_secs(10);
const FURTHEST_APART: u64 = 1_000_000_000;

pub struct Cluster {
    pub machine: Id,
    pub listener: TcpListener,
    pub addresses: [SocketAddr; 3],
    pub notices: Notices,
    pub status: Option<TcpListener>,
}

pub(crate) enum Event {
    Peer(Id, Frame),
    Disk(Done),
    Wake,
}

pub(crate) struct Started {
    pub(crate) current: Arc<Current>,
    pub(crate) take: Take,
    pub(crate) messages: u64,
    pub(crate) fingerprint: u64,
    pub(crate) discarded_bytes: u64,
    pub(crate) run: Box<dyn FnOnce(Arc<Gateway>) -> io::Result<JoinHandle<Error>> + Send>,
}

pub(crate) fn start<D>(
    disk: D,
    folder: std::path::PathBuf,
    config: &Config,
    cluster: Cluster,
    clock: Clock,
    trace: Option<Box<dyn Write + Send>>,
) -> Result<Started, Error>
where
    D: Disk + Send + 'static,
    D::File: Send + 'static,
{
    let (files, start) = Files::open(disk, folder)?;
    let hello = Hello {
        machine: cluster.machine,
        rules: RULES_VERSION,
        setup: fingerprint_of(&config.setup),
    };

    let (inbox, events) = sync_channel(EVENTS_WAITING);
    let (orders, commands) = sync_channel(COMMANDS_WAITING);
    let (jobs, work) = channel();

    let take: Take = {
        let inbox = inbox.clone();
        Box::new(move |day, command| {
            let sent = orders.send((day, command)).is_ok();
            let _already_awake = inbox.try_send(Event::Wake);
            sent
        })
    };
    let deliver: Deliver = {
        let inbox = inbox.clone();
        Arc::new(move |from, frame| inbox.send(Event::Peer(from, frame)).is_ok())
    };

    let mut driver = Driver::new(
        cluster.machine,
        start,
        config,
        clock,
        trace,
        Arc::clone(&cluster.notices),
        jobs,
    )?;
    let messages = driver.opening_applied;
    let fingerprint = driver.book.engine.fingerprint();
    let current = Arc::clone(&driver.current);
    let discarded_bytes = driver.discarded_bytes;

    if let Some(listener) = cluster.status {
        status::serve(listener, Arc::clone(&driver.status)).map_err(Error::Network)?;
    }
    thread::Builder::new()
        .name("disk".into())
        .spawn(move || files.work(&work, |done| inbox.send(Event::Disk(done)).is_ok()))
        .map_err(Error::Network)?;
    let peers = net::start(
        hello,
        cluster.listener,
        cluster.addresses,
        deliver,
        &cluster.notices,
    )
    .map_err(Error::Network)?;

    Ok(Started {
        current,
        take,
        messages,
        fingerprint,
        discarded_bytes,
        run: Box::new(move |gateway| {
            thread::Builder::new().name("engine".into()).spawn(move || {
                let error = driver.run(&gateway, &peers, &events, &commands);
                gateway.close();
                driver.current.get().close();
                error
            })
        }),
    })
}

fn fingerprint_of(setup: &[Command]) -> [u8; 32] {
    let mut hash = Sha256::new();
    let mut bytes = Vec::new();
    for command in setup {
        bytes.clear();
        command.encode(&mut bytes);
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(&bytes);
    }
    hash.finalize().into()
}

fn seed() -> u64 {
    use std::hash::{BuildHasher, RandomState};

    RandomState::new().hash_one(std::process::id())
}

struct Driver {
    id: Id,
    raft: Raft,
    began: Instant,
    clock: Clock,
    trace: Option<Box<dyn Write + Send>>,
    notices: Notices,
    jobs: Sender<Job>,
    setup: Vec<Command>,
    accounts: Vec<Account>,
    book: Book,
    current: Arc<Current>,
    discarded_bytes: u64,
    opening_applied: u64,

    applied: u64,
    committed: u64,
    last: u64,
    oldest: u64,
    last_time: u64,
    recent: BTreeMap<u64, Arc<Batch>>,
    recent_bytes: usize,
    generation: u64,
    loading: bool,
    held: [VecDeque<Message>; 3],
    pace: Pace,
    writing: VecDeque<(u64, u64)>,
    saved: u64,
    status: Arc<Mutex<Status>>,
    waiting: Vec<Vec<u8>>,

    leading: bool,
    open: bool,
    too_far_behind: [bool; 3],

    points: VecDeque<State>,
    awaited: Option<State>,
    said_to_compare: Instant,
    warned_of_the_clock: Option<Instant>,
}

impl Driver {
    fn new(
        id: Id,
        start: Start,
        config: &Config,
        mut clock: Clock,
        trace: Option<Box<dyn Write + Send>>,
        notices: Notices,
        jobs: Sender<Job>,
    ) -> Result<Self, Error> {
        let setup = config.setup.clone();
        let accounts: Vec<Account> = config
            .accounts
            .iter()
            .map(|&(account, _)| account)
            .collect();
        let book = Book::new(start.day, &accounts);
        let today = Day::of(clock());
        let mut driver = Self {
            id,
            raft: Raft::new(id, start.ballot, start.log, seed(), 0),
            began: Instant::now(),
            clock,
            trace,
            notices,
            jobs,
            setup,
            accounts,
            current: Arc::new(Current::new(Arc::clone(&book.today))),
            book,
            discarded_bytes: start.discarded_bytes,
            opening_applied: 0,
            applied: start.opening_through,
            committed: start.opening_through,
            last: start.end,
            oldest: start.oldest,
            last_time: start.last_time,
            recent: BTreeMap::new(),
            recent_bytes: 0,
            generation: 0,
            loading: false,
            held: Default::default(),
            pace: Pace::new(Instant::now()),
            writing: VecDeque::new(),
            saved: start.end,
            status: Arc::new(Mutex::new(Status {
                machine: id.index(),
                role: Role::Following,
                term: 0,
                saved: start.end,
                confirmed: start.opening_through,
            })),
            waiting: Vec::new(),
            leading: false,
            open: false,
            too_far_behind: [false; 3],
            points: VecDeque::new(),
            awaited: None,
            said_to_compare: Instant::now(),
            warned_of_the_clock: None,
        };
        driver.apply_opening(&start.opening, start.day == today)?;
        driver.publish();
        Ok(driver)
    }

    fn apply_opening(&mut self, opening: &[peer::Entry], check_setup: bool) -> Result<(), Error> {
        write_line(&mut self.trace, format_args!("day {}", self.book.today.day))?;
        let mut expected = self
            .setup
            .iter()
            .filter(|_| check_setup && !opening.is_empty());
        for entry in opening {
            let command = Command::decode(&entry.bytes).map_err(Error::Command)?;
            if expected.next().is_some_and(|expected| *expected != command) {
                return Err(Error::SetupChanged);
            }
            self.book
                .apply(self.book.today.day.engine_time(entry.time), &command);
            self.opening_applied += 1;
        }
        self.book.deliver();
        flush(&mut self.trace)
    }

    fn run(
        &mut self,
        gateway: &Gateway,
        peers: &Peers,
        events: &Receiver<Event>,
        commands: &Receiver<(Day, Command)>,
    ) -> Error {
        loop {
            if let Err(error) = self.turn(gateway, peers, events, commands) {
                return error;
            }
        }
    }

    fn turn(
        &mut self,
        gateway: &Gateway,
        peers: &Peers,
        events: &Receiver<Event>,
        commands: &Receiver<(Day, Command)>,
    ) -> Result<(), Error> {
        let wait = if self.applied < self.committed && !self.loading {
            Duration::ZERO
        } else {
            TICK
        };
        let first = match events.recv_timeout(wait) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Err(Error::Stopped),
        };

        let mut actions = Vec::new();
        let now = self.now();
        self.raft.tick(now, &mut actions);
        self.act(actions, None, gateway, peers)?;

        let more = std::iter::from_fn(|| events.try_recv().ok()).take(EVENTS_AT_ONCE);
        for event in first.into_iter().chain(more) {
            self.handle(event, gateway, peers)?;
        }
        self.apply()?;
        self.forget_old_batches();
        if self.leading {
            self.lead(gateway, peers, commands)?;
            self.say_to_compare(peers);
        } else {
            commands.try_iter().take(COMMANDS_WAITING).for_each(drop);
        }
        self.publish();
        Ok(())
    }

    fn publish(&self) {
        let role = match (self.leading, self.open) {
            (true, true) => Role::Trading,
            (true, false) => Role::Leading,
            (false, _) => Role::Following,
        };
        if let Ok(mut status) = self.status.try_lock() {
            *status = Status {
                machine: self.id.index(),
                role,
                term: self.raft.term(),
                saved: self.saved,
                confirmed: self.committed,
            };
        }
    }

    fn now(&self) -> u64 {
        u64::try_from(self.began.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn stamp(&mut self) -> u64 {
        self.last_time = (self.clock)().max(self.last_time);
        self.last_time
    }

    fn day_is_due(&mut self) -> bool {
        Day::of(self.stamp()) > self.book.today.day
    }

    fn handle(&mut self, event: Event, gateway: &Gateway, peers: &Peers) -> Result<(), Error> {
        let mut actions = Vec::new();
        let now = self.now();
        match event {
            Event::Peer(
                from,
                Frame::Raft {
                    message,
                    day,
                    entries,
                },
            ) => {
                self.notice_if_too_far_behind(from, message);
                self.raft.receive(now, from, message, &mut actions);
                return self.act(actions, Some((day, entries)), gateway, peers);
            }
            Event::Peer(from, Frame::Check { term, clock, state }) => {
                self.compare(from, term, clock, state)?;
            }
            Event::Peer(_, Frame::Hello(_)) | Event::Wake => {}
            Event::Disk(Done::Saved(ticket)) => {
                self.pace.saved(ticket, Instant::now());
                while let Some((_, through)) =
                    self.writing.pop_front_if(|(first, _)| *first <= ticket)
                {
                    self.saved = through;
                }
                self.raft.saved(now, ticket, &mut actions);
            }
            Event::Disk(Done::Loaded {
                from,
                generation,
                batches,
            }) => {
                if generation == self.generation {
                    self.loading = false;
                    for batch in batches {
                        self.keep(batch);
                    }
                    self.send_held(from, peers);
                }
            }
            Event::Disk(Done::Failed(error)) => return Err(error),
        }
        self.act(actions, None, gateway, peers)
    }

    fn notice_if_too_far_behind(&mut self, from: Id, message: Message) {
        let Message::Appended(reply) = message else {
            return;
        };
        if !self.leading || reply.term != self.raft.term() {
            return;
        }
        let behind = &mut self.too_far_behind[from.index()];
        if reply.accepted {
            *behind = false;
        } else if reply.through < self.oldest && !*behind {
            *behind = true;
            (self.notices)(&format!(
                "{from:?} is at message {} and the oldest this machine can send follows {}: \
                 copy this machine's folder to it",
                reply.through, self.oldest
            ));
        }
    }

    fn act(
        &mut self,
        actions: Vec<Action>,
        mut received: Option<(u32, Vec<peer::Entry>)>,
        gateway: &Gateway,
        peers: &Peers,
    ) -> Result<(), Error> {
        for action in actions {
            match action {
                Action::SaveBallot { ballot, ticket } => {
                    self.ask(Job::Ballot { ballot, ticket })?;
                }
                Action::Remove { from, ticket } => {
                    self.forget_from(from);
                    self.ask(Job::Remove { from, ticket })?;
                }
                Action::Save {
                    batch,
                    source,
                    ticket,
                } => {
                    let (day, entries) = match source {
                        Source::Empty => {
                            let time = self.stamp();
                            let empty = peer::Entry {
                                time,
                                bytes: Vec::new(),
                            };
                            (self.book.today.day.number(), vec![empty])
                        }
                        Source::Waiting => {
                            let time = self.stamp();
                            let entries = self
                                .waiting
                                .drain(..)
                                .map(|bytes| peer::Entry { time, bytes })
                                .collect();
                            (self.book.today.day.number(), entries)
                        }
                        Source::Received => {
                            let (day, entries) = received.take().ok_or_else(|| {
                                Error::Cluster("a batch to save came with no entries".into())
                            })?;
                            self.take_the_day_of_the_first_batch(batch.first, day, &entries)?;
                            (day, entries)
                        }
                    };
                    if entries.len() != batch.count as usize {
                        return Err(Error::Cluster(format!(
                            "the batch from message {} does not have its entries",
                            batch.first
                        )));
                    }
                    if let Some(entry) = entries.last() {
                        self.last_time = self.last_time.max(entry.time);
                    }
                    let saved = Arc::new(Batch {
                        day,
                        term: batch.term,
                        first: batch.first,
                        entries,
                    });
                    self.last = saved.last();
                    self.pace.asked(ticket, Instant::now());
                    self.writing.push_back((ticket, self.last));
                    self.keep(Arc::clone(&saved));
                    self.ask(Job::Save {
                        batch: saved,
                        ticket,
                    })?;
                }
                Action::Send { to, message } => self.send(to, message, peers),
                Action::Committed { through } => self.committed = self.committed.max(through),
                Action::Leading(leading) => self.set_leading(leading, gateway),
            }
        }
        Ok(())
    }

    fn ask(&self, job: Job) -> Result<(), Error> {
        self.jobs.send(job).map_err(|_| Error::Stopped)
    }

    fn set_leading(&mut self, leading: bool, gateway: &Gateway) {
        self.leading = leading;
        self.too_far_behind = [false; 3];
        self.waiting.clear();
        if leading {
            return;
        }
        if self.open {
            self.open = false;
            gateway.close();
        }
        self.held.iter_mut().for_each(VecDeque::clear);
        (self.notices)(&format!("not leading, term {}", self.raft.term()));
    }

    fn take_the_day_of_the_first_batch(
        &mut self,
        first: u64,
        day: u32,
        entries: &[peer::Entry],
    ) -> Result<(), Error> {
        let Some(day) = Day::numbered(day) else {
            return Ok(());
        };
        if first != 1 || self.applied != 0 || day <= self.book.today.day {
            return Ok(());
        }
        let begins_with_the_setup = self.setup.first().is_none_or(|&first| {
            entries
                .first()
                .is_some_and(|entry| entry.bytes == Entry::Command(first).encode())
        });
        if !begins_with_the_setup {
            return Err(Error::Cluster(format!(
                "the log began on {day}, on one machine, with an opening that is never sent: \
                 copy a healthy machine's folder to this one"
            )));
        }
        self.ask(Job::FirstDay(day))?;
        self.book = Book::new(day, &self.accounts);
        self.current.set(Arc::clone(&self.book.today));
        write_line(&mut self.trace, format_args!("day {day}"))
    }

    fn keep(&mut self, batch: Arc<Batch>) {
        self.recent_bytes += batch.size();
        if let Some(replaced) = self.recent.insert(batch.first, batch) {
            self.recent_bytes -= replaced.size();
        }
    }

    fn forget_from(&mut self, from: u64) {
        let removed = self.recent.split_off(&from);
        self.recent_bytes -= removed.values().map(|batch| batch.size()).sum::<usize>();
        self.last = from.saturating_sub(1);
        self.saved = self.saved.min(self.last);
        for (_, through) in &mut self.writing {
            *through = (*through).min(self.last);
        }
        self.generation += 1;
        self.loading = false;
        self.held.iter_mut().for_each(VecDeque::clear);
    }

    fn forget_old_batches(&mut self) {
        while self.recent_bytes > MOST_RECENT_BYTES
            && let Some(oldest) = self.recent.first_entry()
            && oldest.get().last() <= self.applied
        {
            self.recent_bytes -= oldest.remove().size();
        }
    }

    fn load(&mut self, from: u64) {
        if !self.loading {
            let generation = self.generation;
            self.loading = self.jobs.send(Job::Load { from, generation }).is_ok();
        }
    }

    fn send(&mut self, to: Id, message: Message, peers: &Peers) {
        let held = &self.held[to.index()];
        if held.is_empty() && self.try_send(to, message, peers) {
            return;
        }
        if self.held[to.index()].len() < MOST_HELD {
            self.held[to.index()].push_back(message);
        }
    }

    fn try_send(&mut self, to: Id, message: Message, peers: &Peers) -> bool {
        let mut frame = Vec::new();
        let wanted = match message {
            Message::Append(append) => append.batch,
            _ => None,
        };
        let Some(wanted) = wanted else {
            encode_raft(&mut frame, message, 0, std::iter::empty());
            peers.send(to, frame);
            return true;
        };
        if self.too_far_behind[to.index()] {
            return true;
        }
        let found = self.recent.get(&wanted.first).filter(|batch| {
            batch.term == wanted.term && batch.entries.len() == wanted.count as usize
        });
        let Some(batch) = found else {
            self.load(wanted.first);
            return false;
        };
        let entries = batch
            .entries
            .iter()
            .map(|entry| (entry.time, &entry.bytes[..]));
        encode_raft(&mut frame, message, batch.day, entries);
        peers.send(to, frame);
        true
    }

    fn send_held(&mut self, loaded_from: u64, peers: &Peers) {
        for to in self.id.others() {
            while let Some(&message) = self.held[to.index()].front() {
                if self.try_send(to, message, peers) {
                    self.held[to.index()].pop_front();
                    continue;
                }
                let not_to_be_had = matches!(
                    message,
                    Message::Append(append)
                        if append.batch.is_some_and(|batch| batch.first == loaded_from)
                );
                if !not_to_be_had {
                    break;
                }
                self.held[to.index()].pop_front();
            }
        }
    }

    fn apply(&mut self) -> Result<(), Error> {
        let mut left = APPLIED_AT_ONCE;
        while self.applied < self.committed && left > 0 {
            let next = self.applied + 1;
            let holding = self
                .recent
                .range(..=next)
                .next_back()
                .filter(|(_, batch)| batch.last() >= next)
                .map(|(_, batch)| Arc::clone(batch));
            let Some(batch) = holding else {
                self.load(next);
                break;
            };
            let from = (next - batch.first) as usize;
            let most = left.min(self.committed - self.applied);
            for entry in batch.entries.iter().skip(from).take(most as usize) {
                self.apply_one(entry)?;
                left -= 1;
            }
        }
        self.book.deliver();
        flush(&mut self.trace)
    }

    fn apply_one(&mut self, entry: &peer::Entry) -> Result<(), Error> {
        self.applied += 1;
        let number = self.applied;
        match Entry::decode(&entry.bytes).map_err(Error::Command)? {
            Entry::Empty => self.take_point(number)?,
            Entry::NewDay(day) => self.new_day(day, number, entry.time)?,
            Entry::Command(command) => {
                let time = self.book.today.day.engine_time(entry.time);
                self.book.apply(time, &command);
                write_state(&mut self.trace, number, &self.book.engine)?;
                if number.is_multiple_of(COMPARE_EVERY) {
                    self.take_point(number)?;
                }
            }
        }
        Ok(())
    }

    fn new_day(&mut self, day: Day, number: u64, time: u64) -> Result<(), Error> {
        if day <= self.book.today.day {
            return Ok(());
        }
        let mut opening = self.setup.clone();
        opening.extend(self.book.engine.carry_over());
        try_out(&opening).map_err(Error::NewDay)?;
        self.book.deliver();
        let ended = std::mem::replace(&mut self.book, Book::new(day, &self.accounts));
        write_line(&mut self.trace, format_args!("day {day}"))?;
        for command in &opening {
            self.book.apply(day.engine_time(time), command);
        }
        self.book.deliver();
        let opening = opening
            .into_iter()
            .map(|command| peer::Entry {
                time,
                bytes: Entry::Command(command).encode(),
            })
            .collect();
        self.ask(Job::NextDay {
            day,
            after: number,
            opening,
        })?;
        self.current.set(Arc::clone(&self.book.today));
        ended.today.end();
        Ok(())
    }

    fn lead(
        &mut self,
        gateway: &Gateway,
        peers: &Peers,
        commands: &Receiver<(Day, Command)>,
    ) -> Result<(), Error> {
        let caught_up = self.applied == self.last;
        let due = self.day_is_due();
        if !self.open && caught_up && !due {
            commands.try_iter().take(COMMANDS_WAITING).for_each(drop);
            self.open = true;
            gateway.open();
            (self.notices)(&format!("leading, term {}", self.raft.term()));
        }
        if self.pace.unsaved() >= MOST_UNSAVED {
            return Ok(());
        }
        if due {
            commands.try_iter().take(COMMANDS_WAITING).for_each(drop);
            if caught_up {
                let today = Day::of(self.stamp());
                let close = self
                    .book
                    .engine
                    .is_open()
                    .then_some(Entry::Command(Command::CloseMarket));
                self.waiting = close
                    .into_iter()
                    .chain([Entry::NewDay(today)])
                    .map(Entry::encode)
                    .collect();
                self.propose(gateway, peers)?;
            }
        } else if self.open
            && self.last - self.applied < MOST_UNCOMMITTED
            && !self.pace.rests(Instant::now(), |batches| {
                self.raft.a_follower_is_behind_by(batches)
            })
        {
            let day = self.book.today.day;
            self.waiting = commands
                .try_iter()
                .take(MOST_IN_A_BATCH)
                .filter(|&(sent_on, _)| sent_on == day)
                .map(|(_, command)| Entry::Command(command).encode())
                .collect();
            if !self.waiting.is_empty() {
                self.propose(gateway, peers)?;
            }
        }
        Ok(())
    }

    fn propose(&mut self, gateway: &Gateway, peers: &Peers) -> Result<(), Error> {
        let mut actions = Vec::new();
        let now = self.now();
        let count = u32::try_from(self.waiting.len()).unwrap_or(u32::MAX);
        self.raft.propose(now, count, &mut actions);
        self.act(actions, None, gateway, peers)?;
        self.waiting.clear();
        Ok(())
    }

    fn take_point(&mut self, number: u64) -> Result<(), Error> {
        let point = State {
            number,
            fingerprint: self.book.engine.fingerprint(),
        };
        if let Some(awaited) = self.awaited
            && awaited.number <= number
        {
            self.awaited = None;
            if awaited.number == number {
                agree(awaited, point)?;
            }
        }
        if self.points.len() == POINTS_KEPT {
            self.points.pop_front();
        }
        self.points.push_back(point);
        Ok(())
    }

    fn say_to_compare(&mut self, peers: &Peers) {
        if self.said_to_compare.elapsed() < SAY_TO_COMPARE_EVERY {
            return;
        }
        self.said_to_compare = Instant::now();
        let check = Frame::Check {
            term: self.raft.term(),
            clock: (self.clock)(),
            state: self.points.back().copied(),
        };
        for to in self.id.others() {
            let mut frame = Vec::new();
            check.encode(&mut frame);
            peers.send(to, frame);
        }
    }

    fn compare(
        &mut self,
        from: Id,
        term: u64,
        clock: u64,
        state: Option<State>,
    ) -> Result<(), Error> {
        let apart = (self.clock)().abs_diff(clock);
        let lately = self
            .warned_of_the_clock
            .is_some_and(|at| at.elapsed() < WARN_EVERY);
        if term == self.raft.term() && apart > FURTHEST_APART && !lately {
            self.warned_of_the_clock = Some(Instant::now());
            (self.notices)(&format!(
                "warning: this machine's clock and the leader {from:?}'s are {} milliseconds apart",
                apart / 1_000_000
            ));
        }
        let Some(theirs) = state else {
            return Ok(());
        };
        match self.points.iter().find(|ours| ours.number == theirs.number) {
            Some(&ours) => agree(theirs, ours)?,
            None if theirs.number > self.applied && self.awaited.is_none() => {
                self.awaited = Some(theirs);
            }
            None => {}
        }
        Ok(())
    }
}

fn agree(leader: State, ours: State) -> Result<(), Error> {
    if leader.fingerprint == ours.fingerprint {
        return Ok(());
    }
    Err(Error::Diverged {
        number: ours.number,
        ours: ours.fingerprint,
        leader: leader.fingerprint,
    })
}
