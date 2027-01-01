use std::collections::VecDeque;

use openbell_raft::{Ballot, Batch};

use crate::journal::{Entry, Journal};
use crate::random::Random;

pub(crate) enum Write {
    Ballot(Ballot),
    Remove(u64),
    Save(Batch, Vec<Entry>),
}

pub(crate) struct Disk {
    pub(crate) ballot: Ballot,
    pub(crate) journal: Journal,
    waiting: VecDeque<(u64, Write)>,
    torn: bool,
}

impl Disk {
    pub(crate) fn new() -> Self {
        Self {
            ballot: Ballot::LOST,
            journal: Journal::default(),
            waiting: VecDeque::new(),
            torn: false,
        }
    }

    pub(crate) fn queue(&mut self, ticket: u64, write: Write) {
        self.waiting.push_back((ticket, write));
    }

    pub(crate) fn saves_waiting(&self) -> usize {
        self.waiting
            .iter()
            .filter(|(_, write)| matches!(write, Write::Save(..)))
            .count()
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.waiting.is_empty()
    }

    pub(crate) fn finish_one(&mut self) -> Option<u64> {
        let (ticket, write) = self.waiting.pop_front()?;
        self.perform(write);
        Some(ticket)
    }

    fn perform(&mut self, write: Write) {
        match write {
            Write::Ballot(ballot) => self.ballot = ballot,
            Write::Remove(from) => self.journal.remove_from(from),
            Write::Save(batch, entries) => self.journal.push(batch, &entries),
        }
    }

    pub(crate) fn interrupt(&mut self, random: &mut Random) {
        let finished = random.below(self.waiting.len() as u64 + 1);
        for _ in 0..finished {
            self.finish_one();
        }
        if let Some((_, Write::Save(..))) = self.waiting.front() {
            self.torn = random.one_in(2);
        }
        self.waiting.clear();
    }

    pub(crate) fn open(&mut self) {
        if self.torn {
            self.ballot.unsure = true;
            self.torn = false;
        }
    }

    pub(crate) fn damage(&mut self, random: &mut Random) {
        let batches = self.journal.batches().len() as u64;
        if batches == 0 || random.one_in(2) {
            self.journal = Journal::default();
            self.ballot = Ballot::LOST;
        } else {
            let most = batches.min(1 + random.below(8));
            let lost = random.between(1, most);
            let first = self.journal.batches()[(batches - lost) as usize].first;
            self.journal.remove_from(first);
            self.ballot.unsure = true;
        }
    }
}
