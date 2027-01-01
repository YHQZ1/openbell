use openbell_raft::Id;

use crate::faults::Fault;
use crate::world::{Happening, World};

impl World {
    pub(crate) fn fault(&mut self) {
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

    pub(crate) fn strike(&mut self, fault: Fault) {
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

    pub(crate) fn leader(&mut self) -> Option<Id> {
        let leading: Vec<Id> = self
            .machines
            .iter()
            .filter(|machine| machine.leading)
            .map(|machine| machine.id)
            .collect();
        let count = leading.len() as u64;
        (count > 0).then(|| leading[self.random.below(count) as usize])
    }

    pub(crate) fn kill(&mut self, id: Id) {
        let machine = &mut self.machines[id.index()];
        machine.disk.interrupt(&mut self.random);
        machine.stop();
        self.parked[id.index()].clear();
        let (ballot, log) = (machine.disk.ballot, &machine.disk.journal);
        self.checker.on_disk(id, ballot, log, 1);
    }

    pub(crate) fn thaw(&mut self, id: Id) {
        self.machines[id.index()].frozen = false;
        for happening in std::mem::take(&mut self.parked[id.index()]) {
            let delay = self.random.between(0, 2);
            self.after(delay, happening);
        }
    }
}
