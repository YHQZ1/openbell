use std::hash::Hash;

use openbell_engine::{Event as EngineEvent, ReplyBody};
use openbell_raft::{Action, Id, Source};

use crate::disk::Write;
use crate::journal::Entry;
use crate::world::{Happening, MOST_PER_BATCH, MOST_SAVES_WAITING, TICK, World};

impl World {
    pub(crate) fn start(&mut self, id: Id) {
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

    pub(crate) fn tick(&mut self, id: Id, life: u64) {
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

    pub(crate) fn written(&mut self, id: Id, life: u64) {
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

    pub(crate) fn write_next(&mut self, id: Id) {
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

    pub(crate) fn propose(&mut self, id: Id) {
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

    pub(crate) fn carry_out(&mut self, id: Id, actions: Vec<Action>, received: Vec<Entry>) {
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

    pub(crate) fn apply(&mut self, id: Id, through: u64) {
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
}
