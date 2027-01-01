use std::collections::BTreeMap;
use std::hash::Hasher;

use openbell_engine::{Account, Command};
use openbell_protocol::itch::Symbol;
use openbell_raft::Id;

use crate::check::Checker;
use crate::client::Client;
use crate::ending::Recovery;
use crate::faults::Weather;
use crate::machine::Machine;
use crate::network::Packet;
use crate::random::Random;
use crate::tally::Tally;

pub(crate) const ACCOUNTS: [Account; 3] = [Account(1), Account(2), Account(3)];
pub(crate) const SYMBOL: Symbol = Symbol(*b"OPEN    ");
pub(crate) const CASH: u64 = 1_000_000_000_000;
pub(crate) const SHARES: u64 = 1_000_000;

pub(crate) const TICK: u64 = 10;
pub(crate) const CLIENT_PAUSE: u64 = 40;
pub(crate) const RECOVERY: u64 = 6_000;
pub(crate) const MOST_PER_BATCH: usize = 4;
pub(crate) const MOST_SAVES_WAITING: usize = 3;
const HISTORY: usize = 400;
const MOST_STEPS: u64 = 400_000;
pub(crate) const REMEMBERED: usize = 64;

pub(crate) enum Happening {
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

pub(crate) struct Hashed(u64);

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

pub(crate) struct World {
    pub(crate) now: u64,
    pub(crate) sequence: u64,
    pub(crate) agenda: BTreeMap<(u64, u64), Happening>,
    pub(crate) random: Random,
    pub(crate) weather: Weather,
    pub(crate) machines: [Machine; 3],
    pub(crate) parked: [Vec<Happening>; 3],
    pub(crate) cut: [[bool; 3]; 3],
    pub(crate) clients: [Client; 3],
    pub(crate) checker: Checker,
    pub(crate) damaged: Option<Id>,
    pub(crate) old_packets: [Vec<Packet>; 3],
    pub(crate) recovery: Option<Recovery>,
    pub(crate) fingerprint: Hashed,
    pub(crate) tally: Tally,
    pub(crate) record: bool,
    pub(crate) history: Vec<String>,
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

    pub(crate) fn note(&mut self, line: impl FnOnce() -> String) {
        if self.record {
            if self.history.len() >= HISTORY {
                self.history.drain(..HISTORY / 4);
            }
            self.history.push(format!("{:>6} ms  {}", self.now, line()));
        }
    }

    pub(crate) fn after(&mut self, delay: u64, happening: Happening) {
        self.sequence += 1;
        self.agenda
            .insert((self.now + delay, self.sequence), happening);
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
}
