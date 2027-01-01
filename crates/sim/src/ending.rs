use openbell_raft::Id;

use crate::faults::Weather;
use crate::world::{RECOVERY, World};

pub(crate) struct Recovery {
    pub(crate) deadline: u64,
    pub(crate) orders_before: [u32; 3],
    pub(crate) traded: bool,
    pub(crate) dead: Option<Id>,
}

impl World {
    pub(crate) fn faults_stop(&mut self) {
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

    pub(crate) fn recovered(&mut self) -> bool {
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
