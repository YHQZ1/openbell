use std::hash::Hash;

use openbell_raft::{Id, Message};

use crate::journal::Entry;
use crate::world::{Happening, REMEMBERED, World};

#[derive(Clone)]
pub(crate) struct Packet {
    pub(crate) from: Id,
    pub(crate) message: Message,
    pub(crate) entries: Vec<Entry>,
}

impl World {
    pub(crate) fn send(&mut self, from: Id, term: u64, to: Id, message: Message) {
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

    pub(crate) fn echo(&mut self, id: Id) {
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

    pub(crate) fn delay(&mut self) -> u64 {
        if self.random.one_in(self.weather.late) {
            let most = [30, 300, 3_000][self.random.below(3) as usize];
            return self.random.between(5, most);
        }
        self.random.between(1, 4)
    }

    pub(crate) fn arrive(&mut self, id: Id, packet: Packet) {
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
