use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};

use openbell_engine::{Account, Command, Event as EngineEvent, ReplyBody};
use openbell_protocol::itch::Symbol;
use openbell_raft::{Action, Id, Message, Source};

use crate::check::Checker;
use crate::client::Client;
use crate::disk::Write;
use crate::faults::{Fault, Weather};
use crate::journal::Entry;
use crate::machine::Machine;
use crate::random::Random;

pub(crate) const ACCOUNTS: [Account; 3] = [Account(1), Account(2), Account(3)];
pub(crate) const SYMBOL: Symbol = Symbol(*b"OPEN    ");
pub(crate) const CASH: u64 = 1_000_000_000_000;
pub(crate) const SHARES: u64 = 1_000_000;

const TICK: u64 = 10;
const CLIENT_PAUSE: u64 = 40;
const RECOVERY: u64 = 6_000;
const MOST_PER_BATCH: usize = 4;
const MOST_SAVES_WAITING: usize = 3;
const HISTORY: usize = 400;
const MOST_STEPS: u64 = 400_000;
const REMEMBERED: usize = 64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub milliseconds: u64,
    pub steps: u64,
    pub committed: u64,
    pub confirmed: u64,
    pub leaderships: u64,
    pub kills: u64,
    pub power_cuts: u64,
    pub failed_writes: u64,
    pub damaged: u64,
    pub sure_again: u64,
    pub removed: u64,
    pub one_left_dead: u64,
}

impl Tally {
    pub fn add(&mut self, other: &Self) {
        self.milliseconds += other.milliseconds;
        self.steps += other.steps;
        self.committed += other.committed;
        self.confirmed += other.confirmed;
        self.leaderships += other.leaderships;
        self.kills += other.kills;
        self.power_cuts += other.power_cuts;
        self.failed_writes += other.failed_writes;
        self.damaged += other.damaged;
        self.sure_again += other.sure_again;
        self.removed += other.removed;
        self.one_left_dead += other.one_left_dead;
    }
}

#[derive(Clone)]
struct Packet {
    from: Id,
    message: Message,
    entries: Vec<Entry>,
}

enum Happening {
    Tick(Id, u64),
    Written(Id, u64),
    Arrive(Id, Packet),
    ClientActs(usize),
    Orders(Id, usize, Vec<Command>),
    Confirm(usize, u32),
    Fault,
    FaultsStop,
    Start(Id),
}

struct Hashed(u64);

impl Hasher for Hashed {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

struct Recovery {
    deadline: u64,
    orders_before: [u32; 3],
    traded: bool,
    dead: Option<Id>,
}

pub(crate) struct World {
    now: u64,
    sequence: u64,
    agenda: BTreeMap<(u64, u64), Happening>,
    random: Random,
    weather: Weather,
    machines: [Machine; 3],
    parked: [Vec<Happening>; 3],
    cut: [[bool; 3]; 3],
    clients: [Client; 3],
    checker: Checker,
    damaged: Option<Id>,
    old_packets: [Vec<Packet>; 3],
    recovery: Option<Recovery>,
    fingerprint: Hashed,
    tally: Tally,
    record: bool,
    history: Vec<String>,
}

impl World {
    pub(crate) fn new(seed: u64, record: bool) -> Self {
        let mut random = Random::new(seed);
        let weather = Weather::new(&mut random);
        let mut world = Self {
            now: 0,
            sequence: 0,
            agenda: BTreeMap::new(),
            weather,
            machines: Id::ALL.map(Machine::new),
            parked: [Vec::new(), Vec::new(), Vec::new()],
            cut: [[false; 3]; 3],
            clients: ACCOUNTS.map(Client::new),
            checker: Checker::default(),
            damaged: None,
            old_packets: [Vec::new(), Vec::new(), Vec::new()],
            recovery: None,
            fingerprint: Hashed(0xcbf2_9ce4_8422_2325),
            tally: Tally::default(),
            record,
            history: Vec::new(),
            random,
        };
        for id in Id::ALL {
            world.start(id);
        }
        for client in 0..world.clients.len() {
            world.after(client as u64, Happening::ClientActs(client));
        }
        let first_fault = world.random.between(200, 1_500);
        world.after(first_fault, Happening::Fault);
        let faults_for = world.random.between(1_000, 5_000);
        world.after(faults_for, Happening::FaultsStop);
        world
    }

    pub(crate) fn run(&mut self) {
        while self.checker.violation.is_none() {
            let Some(((at, _), happening)) = self.agenda.pop_first() else {
                break;
            };
            self.now = at;
            self.tally.steps += 1;
            if self.tally.steps > MOST_STEPS {
                self.checker
                    .fail(format!("the run did not end after {MOST_STEPS} steps"));
            }
            self.step(happening);
            if self.recovered() {
                break;
            }
        }
        self.tally.milliseconds = self.now;
        self.tally.committed = self.checker.committed_count();
    }

    pub(crate) fn violation(&self) -> Option<String> {
        self.checker.violation.clone()
    }

    pub(crate) fn into_results(self) -> (u64, Tally, Vec<String>) {
        (self.fingerprint.0, self.tally, self.history)
    }

    fn note(&mut self, line: impl FnOnce() -> String) {
        if self.record {
            if self.history.len() >= HISTORY {
                self.history.drain(..HISTORY / 4);
            }
            self.history.push(format!("{:>6} ms  {}", self.now, line()));
        }
    }

    fn after(&mut self, delay: u64, happening: Happening) {
        self.sequence += 1;
        self.agenda
            .insert((self.now + delay, self.sequence), happening);
    }

    fn start(&mut self, id: Id) {
        let seed = self.random.next();
        let machine = &mut self.machines[id.index()];
        machine.start(self.now, seed);
        let life = machine.life;
        let ballot = machine.disk.ballot;
        let log = &machine.disk.journal;
        self.checker.on_disk(id, ballot, log, 1);
        let messages = log.last();
        self.after(TICK, Happening::Tick(id, life));
        self.note(|| {
            format!(
                "{id:?} starts in term {} with {messages} messages{}",
                ballot.term,
                if ballot.unsure { ", unsure" } else { "" }
            )
        });
    }

    fn step(&mut self, happening: Happening) {
        let owner = match &happening {
            Happening::Tick(id, _) | Happening::Written(id, _) | Happening::Orders(id, ..) => {
                Some(*id)
            }
            Happening::Arrive(id, _) => Some(*id),
            _ => None,
        };
        if let Some(id) = owner
            && self.machines[id.index()].frozen
        {
            if let Happening::Tick(id, life) = happening {
                self.after(TICK, Happening::Tick(id, life));
            } else {
                self.parked[id.index()].push(happening);
            }
            return;
        }
        match happening {
            Happening::Tick(id, life) => self.tick(id, life),
            Happening::Written(id, life) => self.written(id, life),
            Happening::Arrive(id, packet) => self.arrive(id, packet),
            Happening::ClientActs(client) => self.client_acts(client),
            Happening::Orders(id, client, orders) => self.orders(id, client, orders),
            Happening::Confirm(client, request) => self.confirm(client, request),
            Happening::Fault => self.fault(),
            Happening::FaultsStop => self.faults_stop(),
            Happening::Start(id) => {
                if self.machines[id.index()].raft.is_none() {
                    self.start(id);
                }
            }
        }
    }

    fn tick(&mut self, id: Id, life: u64) {
        let machine = &mut self.machines[id.index()];
        let time = machine.clock.read(self.now);
        let (true, Some(raft)) = (machine.life == life, machine.raft.as_mut()) else {
            return;
        };
        let mut actions = Vec::new();
        raft.tick(time, &mut actions);
        self.carry_out(id, actions, Vec::new());
        let machine = &self.machines[id.index()];
        if machine.leading {
            self.checker
                .still_leading(id, time.saturating_sub(machine.heard_at));
        }
        self.propose(id);
        self.after(TICK, Happening::Tick(id, life));
    }

    fn written(&mut self, id: Id, life: u64) {
        let failed = self.random.one_in(self.weather.failed_write);
        let machine = &mut self.machines[id.index()];
        if machine.life != life || machine.raft.is_none() {
            return;
        }
        if failed {
            self.tally.failed_writes += 1;
            self.note(|| format!("a write fails on {id:?}, which stops"));
            self.kill(id);
            return;
        }
        machine.disk_busy = false;
        let was_unsure = machine.disk.ballot.unsure;
        let before = machine.disk.journal.last();
        let Some(ticket) = machine.disk.finish_one() else {
            return;
        };
        let ballot = machine.disk.ballot;
        let log = &machine.disk.journal;
        if was_unsure && !ballot.unsure {
            self.checker.became_sure(id, log);
            self.tally.sure_again += 1;
            if self.damaged == Some(id) {
                self.damaged = None;
            }
        } else {
            self.checker.on_disk(id, ballot, log, before + 1);
        }
        if was_unsure && !ballot.unsure {
            self.note(|| format!("{id:?} is sure again"));
        }
        let machine = &mut self.machines[id.index()];
        let time = machine.clock.read(self.now);
        let Some(raft) = machine.raft.as_mut() else {
            return;
        };
        let mut actions = Vec::new();
        raft.saved(time, ticket, &mut actions);
        self.carry_out(id, actions, Vec::new());
        self.write_next(id);
        self.propose(id);
    }

    fn write_next(&mut self, id: Id) {
        let machine = &mut self.machines[id.index()];
        if machine.disk_busy || machine.disk.is_idle() {
            return;
        }
        machine.disk_busy = true;
        let life = machine.life;
        let mut delay = self.random.between(1, 3);
        if self.random.one_in(20) {
            delay = self.random.between(1, self.weather.slow_disk);
        }
        self.after(delay, Happening::Written(id, life));
    }

    fn arrive(&mut self, id: Id, packet: Packet) {
        let machine = &mut self.machines[id.index()];
        let time = machine.clock.read(self.now);
        let Some(raft) = machine.raft.as_mut() else {
            return;
        };
        (id, packet.from, packet.message).hash(&mut self.fingerprint);
        if let Message::Append(append) = packet.message {
            let previous = append.previous;
            let matches = previous.number == 0
                || machine
                    .log
                    .get(previous.number)
                    .is_some_and(|entry| entry.term == previous.term);
            if append.term > machine.shown.0 {
                machine.shown = (append.term, 0);
            }
            if append.term == machine.shown.0 && matches {
                let count = append.batch.map_or(0, |batch| u64::from(batch.count));
                machine.shown.1 = machine.shown.1.max(previous.number + count);
            }
        }
        let mut actions = Vec::new();
        raft.receive(time, packet.from, packet.message, &mut actions);
        machine.heard_at = time;
        self.carry_out(id, actions, packet.entries);
        self.propose(id);
    }

    fn propose(&mut self, id: Id) {
        let machine = &mut self.machines[id.index()];
        let time = machine.clock.read(self.now);
        let count = machine.queue.len().min(MOST_PER_BATCH);
        if count == 0 || machine.disk.saves_waiting() >= MOST_SAVES_WAITING {
            return;
        }
        let Some(raft) = machine.raft.as_mut() else {
            return;
        };
        let mut actions = Vec::new();
        raft.propose(time, count as u32, &mut actions);
        self.carry_out(id, actions, Vec::new());
    }

    fn carry_out(&mut self, id: Id, actions: Vec<Action>, received: Vec<Entry>) {
        for action in actions {
            if self.random.one_in(self.weather.sudden_death) {
                self.tally.kills += 1;
                self.note(|| format!("{id:?} dies before it does: {action:?}"));
                self.kill(id);
                let delay = self.random.between(1, 200);
                self.after(delay, Happening::Start(id));
                return;
            }
            let machine = &mut self.machines[id.index()];
            let Some(raft) = machine.raft.as_ref() else {
                return;
            };
            let term = raft.term();
            (self.now, id, action).hash(&mut self.fingerprint);
            match action {
                Action::SaveBallot { ballot, ticket } => {
                    machine.disk.queue(ticket, Write::Ballot(ballot));
                }
                Action::Remove { from, ticket } => {
                    self.checker.removing(id, from, &machine.log);
                    self.tally.removed += 1;
                    machine.log.remove_from(from);
                    machine.disk.queue(ticket, Write::Remove(from));
                    self.note(|| format!("{id:?} removes its log from {from}"));
                }
                Action::Save {
                    batch,
                    source,
                    ticket,
                } => {
                    let last = machine.log.get(machine.log.last()).map_or(0, |e| e.time);
                    let time = machine.clock.read(self.now).max(last);
                    let stamp = |command| Entry {
                        term: batch.term,
                        time,
                        command,
                    };
                    let entries: Vec<Entry> = match source {
                        Source::Empty => vec![stamp(None)],
                        Source::Waiting => machine
                            .queue
                            .drain(..batch.count as usize)
                            .map(|command| stamp(Some(command)))
                            .collect(),
                        Source::Received => received.clone(),
                    };
                    machine.log.push(batch, &entries);
                    machine.disk.queue(ticket, Write::Save(batch, entries));
                }
                Action::Send { to, message } => self.send(id, term, to, message),
                Action::Committed { through } => {
                    if self.checker.has_led(id, machine.life, term) {
                        self.checker.leader_commits(id, term, through, &machine.log);
                    } else {
                        self.checker.follower_commits(id, through, machine.shown.1);
                    }
                    self.apply(id, through);
                }
                Action::Leading(true) => {
                    machine.leading = true;
                    self.checker
                        .announced(id, term, &machine.log, machine.applied);
                    self.tally.leaderships += 1;
                    self.note(|| format!("{id:?} leads term {term}"));
                }
                Action::Leading(false) => {
                    machine.leading = false;
                    machine.queue.clear();
                    self.note(|| format!("{id:?} stops leading"));
                }
            }
        }
        self.write_next(id);
    }

    fn send(&mut self, from: Id, term: u64, to: Id, message: Message) {
        let machine = &self.machines[from.index()];
        let mut entries = Vec::new();
        if let Message::Append(append) = message {
            self.checker.leads(from, machine.life, term);
            if let Some(batch) = append.batch {
                entries = machine.log.read(batch);
            }
        }
        self.note(|| format!("{from:?} -> {to:?}  {}", describe(&message)));
        let packet = Packet {
            from,
            message,
            entries,
        };
        let old = &mut self.old_packets[to.index()];
        if old.len() < REMEMBERED {
            old.push(packet.clone());
        } else if self.random.one_in(4) {
            old[self.random.below(REMEMBERED as u64) as usize] = packet.clone();
        }
        if self.cut[from.index()][to.index()] || self.random.one_in(self.weather.lost) {
            return;
        }
        if self.random.one_in(self.weather.repeated) {
            let delay = self.delay();
            self.after(delay, Happening::Arrive(to, packet.clone()));
        }
        let delay = self.delay();
        self.after(delay, Happening::Arrive(to, packet));
    }

    fn echo(&mut self, id: Id) {
        for _ in 0..self.random.between(1, 24) {
            let count = self.old_packets[id.index()].len() as u64;
            if count == 0 {
                return;
            }
            let packet = self.old_packets[id.index()][self.random.below(count) as usize].clone();
            if !self.cut[packet.from.index()][id.index()] {
                let delay = self.random.between(1, 40);
                self.after(delay, Happening::Arrive(id, packet));
            }
        }
    }

    fn delay(&mut self) -> u64 {
        if self.random.one_in(self.weather.late) {
            let most = [30, 300, 3_000][self.random.below(3) as usize];
            return self.random.between(5, most);
        }
        self.random.between(1, 4)
    }

    fn apply(&mut self, id: Id, through: u64) {
        let mut events = Vec::new();
        while self.machines[id.index()].applied < through {
            let machine = &mut self.machines[id.index()];
            let number = machine.applied + 1;
            let Some(&entry) = machine.log.get(number) else {
                self.checker.fail(format!(
                    "{id:?} is told that message {number} is committed and does not have it"
                ));
                return;
            };
            machine.applied = number;
            events.clear();
            if let Some(command) = entry.command {
                machine.engine.apply(entry.time, &command, &mut events);
            }
            self.checker
                .applied(id, number, entry, &machine.engine, &events);
            let leading = machine.raft.as_ref().is_some_and(|raft| raft.is_leading());
            let mut answers = Vec::new();
            for event in &events {
                let EngineEvent::Reply(reply) = event else {
                    continue;
                };
                if let ReplyBody::Accepted { request, .. } | ReplyBody::Rejected { request, .. } =
                    reply.body
                {
                    machine.carried_out.insert((reply.account, request));
                    if leading {
                        answers.push((reply.account, request));
                    }
                }
            }
            for (account, request) in answers {
                self.answer(account, request);
            }
        }
        self.note(|| format!("{id:?} has applied through {through}"));
    }

    fn answer(&mut self, account: Account, request: u32) {
        let Some(client) = self.clients.iter().position(|c| c.account == account) else {
            return;
        };
        if self.random.one_in(self.weather.lost) {
            return;
        }
        let delay = self.delay();
        self.after(delay, Happening::Confirm(client, request));
    }

    fn client_acts(&mut self, client: usize) {
        let orders = self.clients[client].act(self.now, &mut self.random);
        let target = self.clients[client].target;
        if !orders.is_empty() && !self.random.one_in(self.weather.lost) {
            let delay = self.delay();
            self.after(delay, Happening::Orders(target, client, orders));
        }
        let pause = self.random.between(CLIENT_PAUSE / 2, CLIENT_PAUSE);
        self.after(pause, Happening::ClientActs(client));
    }

    fn orders(&mut self, id: Id, client: usize, orders: Vec<Command>) {
        let machine = &mut self.machines[id.index()];
        if !machine.raft.as_ref().is_some_and(|raft| raft.is_leading()) {
            return;
        }
        let account = self.clients[client].account;
        let mut already = Vec::new();
        for order in orders {
            let Command::Enter { request, .. } = order else {
                continue;
            };
            if machine.carried_out.contains(&(account, request)) {
                already.push(request);
            } else if !machine.queue.contains(&order) {
                machine.queue.push(order);
            }
        }
        for request in already {
            self.answer(account, request);
        }
        self.propose(id);
    }

    fn confirm(&mut self, client: usize, request: u32) {
        let account = self.clients[client].account;
        self.checker.confirmed(account, request);
        self.tally.confirmed += 1;
        self.clients[client].hear(self.now, request);
        if let Some(recovery) = &mut self.recovery
            && request > recovery.orders_before[client]
        {
            recovery.traded = true;
        }
    }

    fn fault(&mut self) {
        if self.recovery.is_some() {
            return;
        }
        let fault = Fault::pick(&mut self.random);
        self.strike(fault);
        let pause = self.random.between(
            self.weather.between_faults / 3,
            self.weather.between_faults * 2,
        );
        self.after(pause.max(1), Happening::Fault);
    }

    fn strike(&mut self, fault: Fault) {
        self.note(|| format!("fault: {fault:?}"));
        match fault {
            Fault::Kill(id) => {
                if self.machines[id.index()].raft.is_some() {
                    self.tally.kills += 1;
                    self.kill(id);
                }
            }
            Fault::Restart(id) => {
                if self.machines[id.index()].raft.is_none() {
                    self.start(id);
                }
            }
            Fault::PowerCutAll => {
                self.tally.power_cuts += 1;
                for id in Id::ALL {
                    if self.machines[id.index()].raft.is_some() {
                        self.kill(id);
                    }
                }
                for id in Id::ALL {
                    let delay = self.random.between(1, 400);
                    self.after(delay, Happening::Start(id));
                }
            }
            Fault::Freeze(id) => self.machines[id.index()].frozen = true,
            Fault::Thaw(id) => self.thaw(id),
            Fault::Isolate(id) => {
                let both = self.random.below(3);
                for other in id.others() {
                    if both != 1 {
                        self.cut[id.index()][other.index()] = true;
                    }
                    if both != 2 {
                        self.cut[other.index()][id.index()] = true;
                    }
                }
            }
            Fault::CutLink(from, to) => self.cut[from.index()][to.index()] = true,
            Fault::Heal => self.cut = [[false; 3]; 3],
            Fault::Clock(id) => {
                let jump = if self.random.one_in(2) {
                    self.random.between(1, 2_000)
                } else {
                    0
                };
                let percent = self.random.between(25, 400);
                self.machines[id.index()].clock.set(self.now, jump, percent);
            }
            Fault::KillLeader => {
                if let Some(id) = self.leader() {
                    self.strike(Fault::Kill(id));
                    let delay = self.random.between(1, 900);
                    self.after(delay, Happening::Start(id));
                }
            }
            Fault::IsolateLeader => {
                if let Some(id) = self.leader() {
                    self.strike(Fault::Isolate(id));
                }
            }
            Fault::Echo(id) => self.echo(id),
            Fault::Damage(id) => {
                if self.damaged.is_none() {
                    if self.machines[id.index()].raft.is_some() {
                        self.kill(id);
                    }
                    self.damaged = Some(id);
                    self.tally.damaged += 1;
                    let disk = &mut self.machines[id.index()].disk;
                    disk.damage(&mut self.random);
                    let (left, term) = (disk.journal.last(), disk.ballot.term);
                    self.note(|| {
                        format!("{id:?}'s disk is damaged: {left} messages left, term {term}")
                    });
                }
            }
        }
    }

    fn leader(&mut self) -> Option<Id> {
        let leading: Vec<Id> = self
            .machines
            .iter()
            .filter(|machine| machine.leading)
            .map(|machine| machine.id)
            .collect();
        let count = leading.len() as u64;
        (count > 0).then(|| leading[self.random.below(count) as usize])
    }

    fn kill(&mut self, id: Id) {
        let machine = &mut self.machines[id.index()];
        machine.disk.interrupt(&mut self.random);
        machine.stop();
        self.parked[id.index()].clear();
        let (ballot, log) = (machine.disk.ballot, &machine.disk.journal);
        self.checker.on_disk(id, ballot, log, 1);
    }

    fn thaw(&mut self, id: Id) {
        self.machines[id.index()].frozen = false;
        for happening in std::mem::take(&mut self.parked[id.index()]) {
            let delay = self.random.between(0, 2);
            self.after(delay, happening);
        }
    }

    fn faults_stop(&mut self) {
        self.note(|| "the faults stop".to_owned());
        self.weather = Weather::calm();
        self.cut = [[false; 3]; 3];
        for id in Id::ALL {
            self.thaw(id);
            let now = self.now;
            self.machines[id.index()].clock.set(now, 0, 100);
            if self.machines[id.index()].raft.is_none() {
                self.start(id);
            }
        }
        let mut dead = None;
        if self.random.one_in(4) {
            let id = Id::ALL[self.random.below(3) as usize];
            let others_sure = id
                .others()
                .iter()
                .all(|other| !self.machines[other.index()].disk.ballot.unsure);
            if others_sure {
                self.note(|| format!("{id:?} stays dead"));
                self.kill(id);
                self.tally.one_left_dead += 1;
                dead = Some(id);
            }
        }
        self.recovery = Some(Recovery {
            deadline: self.now + RECOVERY,
            orders_before: std::array::from_fn(|i| self.clients[i].last_request()),
            traded: false,
            dead,
        });
    }

    fn recovered(&mut self) -> bool {
        let Some(recovery) = &self.recovery else {
            return false;
        };
        let caught_up = self
            .machines
            .iter()
            .filter(|machine| Some(machine.id) != recovery.dead)
            .all(|machine| {
                !machine.disk.ballot.unsure
                    && machine.applied + 20 >= self.checker.committed_count()
            });
        if recovery.traded && caught_up {
            return true;
        }
        if self.now > recovery.deadline {
            let what = if recovery.traded {
                "a machine did not catch up"
            } else {
                "trading did not resume"
            };
            let state: Vec<String> = self
                .machines
                .iter()
                .map(|machine| {
                    format!(
                        "{:?} {} term {} unsure {} messages {} applied {}",
                        machine.id,
                        if machine.raft.is_some() { "up" } else { "dead" },
                        machine.disk.ballot.term,
                        machine.disk.ballot.unsure,
                        machine.log.last(),
                        machine.applied
                    )
                })
                .collect();
            self.checker.fail(format!(
                "{what} within {RECOVERY} ms of the faults stopping: {}",
                state.join("; ")
            ));
        }
        false
    }
}

fn describe(message: &Message) -> String {
    match *message {
        Message::AskVote {
            term, trial, last, ..
        } => format!(
            "{} for term {term}, log ends {}:{}",
            if trial { "could I win?" } else { "vote for me" },
            last.term,
            last.number
        ),
        Message::Vote {
            term,
            trial,
            granted,
            sure,
            ..
        } => format!(
            "{}{} (term {term}{})",
            if trial { "you could: " } else { "vote: " },
            if granted { "yes" } else { "no" },
            if sure { "" } else { ", unsure" }
        ),
        Message::Append(append) => format!(
            "append term {} after {}:{}, {} messages, committed {}{}",
            append.term,
            append.previous.term,
            append.previous.number,
            append.batch.map_or(0, |batch| batch.count),
            append.committed,
            append
                .proof
                .map_or_else(String::new, |proof| format!(", proof to {}", proof.end))
        ),
        Message::Appended(reply) => format!(
            "appended term {}: {} through {}{}",
            reply.term,
            if reply.accepted { "yes" } else { "no" },
            reply.through,
            if reply.sure { "" } else { ", unsure" }
        ),
    }
}
