use std::collections::BTreeSet;

use openbell_engine::{Account, Command, Engine};
use openbell_raft::{Id, Raft};

use crate::disk::Disk;
use crate::journal::Journal;
use crate::world::{ACCOUNTS, CASH, SHARES, SYMBOL};

pub(crate) struct Clock {
    set_at: u64,
    reading: u64,
    percent: u64,
}

impl Clock {
    pub(crate) fn read(&self, now: u64) -> u64 {
        self.reading + (now - self.set_at) * self.percent / 100
    }

    pub(crate) fn set(&mut self, now: u64, jump: u64, percent: u64) {
        self.reading = self.read(now) + jump;
        self.set_at = now;
        self.percent = percent;
    }
}

pub(crate) struct Machine {
    pub(crate) id: Id,
    pub(crate) raft: Option<Raft>,
    pub(crate) life: u64,
    pub(crate) disk: Disk,
    pub(crate) log: Journal,
    pub(crate) engine: Engine,
    pub(crate) applied: u64,
    pub(crate) carried_out: BTreeSet<(Account, u32)>,
    pub(crate) queue: Vec<Command>,
    pub(crate) clock: Clock,
    pub(crate) frozen: bool,
    pub(crate) disk_busy: bool,
    pub(crate) leading: bool,
    pub(crate) heard_at: u64,
    pub(crate) shown: (u64, u64),
}

impl Machine {
    pub(crate) fn new(id: Id) -> Self {
        Self {
            id,
            raft: None,
            life: 0,
            disk: Disk::new(),
            log: Journal::default(),
            engine: opening(),
            applied: 0,
            carried_out: BTreeSet::new(),
            queue: Vec::new(),
            clock: Clock {
                set_at: 0,
                reading: 0,
                percent: 100,
            },
            frozen: false,
            disk_busy: false,
            leading: false,
            heard_at: 0,
            shown: (0, 0),
        }
    }

    pub(crate) fn start(&mut self, now: u64, seed: u64) {
        self.disk.open();
        self.log = self.disk.journal.clone();
        let time = self.clock.read(now);
        self.raft = Some(Raft::new(
            self.id,
            self.disk.ballot,
            self.log.log(),
            seed,
            time,
        ));
    }

    pub(crate) fn stop(&mut self) {
        self.raft = None;
        self.life += 1;
        self.engine = opening();
        self.applied = 0;
        self.carried_out.clear();
        self.queue.clear();
        self.frozen = false;
        self.disk_busy = false;
        self.leading = false;
        self.shown = (0, 0);
    }
}

fn opening() -> Engine {
    let mut engine = Engine::default();
    let mut events = Vec::new();
    let mut commands = vec![Command::AddStock { symbol: SYMBOL }];
    for account in ACCOUNTS {
        commands.push(Command::Join {
            account,
            amount: CASH,
        });
        commands.push(Command::DepositShares {
            account,
            symbol: SYMBOL,
            shares: SHARES,
        });
    }
    commands.push(Command::OpenMarket);
    for command in commands {
        engine.apply(0, &command, &mut events);
    }
    engine
}
