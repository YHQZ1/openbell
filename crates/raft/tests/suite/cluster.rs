use std::collections::VecDeque;

use openbell_raft::{Action, Ballot, Batch, Id, Log, Mark, Message, Raft};

pub(crate) use openbell_raft::Id::{A, B, C};

enum Write {
    Ballot(Ballot),
    Remove(u64),
    Save(Batch),
}

pub(crate) struct Machine {
    pub(crate) raft: Raft,
    pub(crate) ballot: Ballot,
    pub(crate) saved: Vec<Batch>,
    pub(crate) committed: u64,
    pub(crate) leading: bool,
    pub(crate) holds_saves: bool,
    waiting: VecDeque<(u64, Write)>,
    outbox: VecDeque<(Id, Message)>,
}

pub(crate) struct Cluster {
    pub(crate) now: u64,
    machines: [Machine; 3],
    cut: Vec<Id>,
}

fn start(id: Id, ballot: Ballot, saved: Vec<Batch>, now: u64) -> Machine {
    let mut log = Log::new(Mark::default());
    for &batch in &saved {
        assert!(log.push(batch));
    }
    Machine {
        raft: Raft::new(id, ballot, log, id.index() as u64 + now, now),
        ballot,
        saved,
        committed: 0,
        leading: false,
        holds_saves: false,
        waiting: VecDeque::new(),
        outbox: VecDeque::new(),
    }
}

impl Cluster {
    pub(crate) fn new() -> Self {
        Self {
            now: 0,
            machines: Id::ALL.map(|id| start(id, Ballot::LOST, Vec::new(), 0)),
            cut: Vec::new(),
        }
    }

    pub(crate) fn led_by_a() -> Self {
        let mut cluster = Self::new();
        cluster.elect(A);
        cluster.heartbeats(A, 3);
        assert!(cluster.on(A).leading);
        assert!(Id::ALL.iter().all(|&id| !cluster.on(id).ballot.unsure));
        cluster
    }

    pub(crate) fn on(&self, id: Id) -> &Machine {
        &self.machines[id.index()]
    }

    pub(crate) fn last(&self, id: Id) -> u64 {
        self.on(id)
            .saved
            .last()
            .and_then(|batch| batch.last())
            .unwrap_or(0)
    }

    pub(crate) fn cut_off(&mut self, id: Id) {
        self.cut.push(id);
    }

    pub(crate) fn heal(&mut self) {
        self.cut.clear();
    }

    pub(crate) fn hold_saves(&mut self, id: Id) {
        self.machines[id.index()].holds_saves = true;
    }

    pub(crate) fn finish_saves(&mut self, id: Id) {
        self.machines[id.index()].holds_saves = false;
        self.save(id);
    }

    pub(crate) fn restart(&mut self, id: Id) {
        let machine = &self.machines[id.index()];
        self.machines[id.index()] = start(id, machine.ballot, machine.saved.clone(), self.now);
    }

    pub(crate) fn lose_disk(&mut self, id: Id) {
        self.machines[id.index()] = start(id, Ballot::LOST, Vec::new(), self.now);
    }

    pub(crate) fn run(&mut self, id: Id, call: impl FnOnce(&mut Raft, u64, &mut Vec<Action>)) {
        let mut actions = Vec::new();
        call(&mut self.machines[id.index()].raft, self.now, &mut actions);
        self.carry_out(id, actions);
        self.save(id);
    }

    fn carry_out(&mut self, id: Id, actions: Vec<Action>) {
        let machine = &mut self.machines[id.index()];
        for action in actions {
            match action {
                Action::SaveBallot { ballot, ticket } => {
                    machine.waiting.push_back((ticket, Write::Ballot(ballot)));
                }
                Action::Remove { from, ticket } => {
                    machine.waiting.push_back((ticket, Write::Remove(from)));
                }
                Action::Save { batch, ticket, .. } => {
                    machine.waiting.push_back((ticket, Write::Save(batch)));
                }
                Action::Send { to, message } => machine.outbox.push_back((to, message)),
                Action::Committed { through } => machine.committed = through,
                Action::Leading(leading) => machine.leading = leading,
            }
        }
    }

    fn save(&mut self, id: Id) {
        while !self.machines[id.index()].holds_saves {
            let machine = &mut self.machines[id.index()];
            let Some((ticket, write)) = machine.waiting.pop_front() else {
                return;
            };
            match write {
                Write::Ballot(ballot) => machine.ballot = ballot,
                Write::Remove(from) => machine.saved.retain(|batch| batch.first < from),
                Write::Save(batch) => machine.saved.push(batch),
            }
            let mut actions = Vec::new();
            machine.raft.saved(self.now, ticket, &mut actions);
            self.carry_out(id, actions);
        }
    }

    pub(crate) fn take(&mut self, from: Id) -> Vec<(Id, Message)> {
        self.machines[from.index()].outbox.drain(..).collect()
    }

    pub(crate) fn deliver(&mut self, from: Id, to: Id, message: Message) {
        self.run(to, |raft, now, out| raft.receive(now, from, message, out));
    }

    pub(crate) fn deliver_from(&mut self, from: Id) {
        for (to, message) in self.take(from) {
            if !self.cut.contains(&from) && !self.cut.contains(&to) {
                self.deliver(from, to, message);
            }
        }
    }

    pub(crate) fn settle(&mut self) {
        for _ in 0..1_000 {
            if self
                .machines
                .iter()
                .all(|machine| machine.outbox.is_empty())
            {
                return;
            }
            for id in Id::ALL {
                self.deliver_from(id);
            }
        }
        panic!("the machines never stop talking");
    }

    pub(crate) fn tick_after(&mut self, id: Id, wait: u64) {
        self.now += wait;
        self.run(id, Raft::tick);
    }

    pub(crate) fn elect(&mut self, id: Id) {
        self.tick_after(id, 700);
        self.settle();
    }

    pub(crate) fn heartbeats(&mut self, leader: Id, count: u32) {
        for _ in 0..count {
            self.tick_after(leader, 50);
            self.settle();
        }
    }

    pub(crate) fn propose(&mut self, id: Id, count: u32) {
        self.run(id, |raft, now, out| raft.propose(now, count, out));
    }
}
