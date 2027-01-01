use crate::message::{Action, Append, Appended, Batch, Id, Mark, Message, Proof, Source};
use crate::node::{Raft, Role};

#[derive(Debug)]
pub(crate) struct Following {
    pub(crate) leader: Option<Id>,
    pub(crate) heard_at: Option<u64>,
    matched: u64,
    leader_committed: u64,
    nonce: u64,
    backed: Option<Id>,
    sure_once_through: Option<u64>,
}

impl Following {
    pub(crate) fn new(nonce: u64) -> Self {
        Self {
            leader: None,
            heard_at: None,
            matched: 0,
            leader_committed: 0,
            nonce,
            backed: None,
            sure_once_through: None,
        }
    }
}

impl Raft {
    pub(crate) fn remember_backing(&mut self, candidate: Id) {
        if self.ballot.unsure {
            self.following.backed = Some(candidate);
        }
    }

    pub(crate) fn append(&mut self, from: Id, append: Append, out: &mut Vec<Action>) {
        let Append {
            term,
            round,
            previous,
            batch,
            committed,
            proof,
        } = append;
        if term < self.ballot.term {
            self.answer(from, round, false, 0, out);
            return;
        }
        self.meet(term, out);
        if matches!(self.role, Role::Leader(_)) || !well_formed(term, previous, batch) {
            return;
        }
        self.role = Role::Follower;
        self.following.leader = Some(from);
        self.following.heard_at = Some(self.now);
        self.wait_again();

        let start = self.log.start().number;
        let through = if previous.number < start {
            start
        } else if previous.number > self.log.last().number {
            let through = self.log.last().number;
            self.answer(from, round, false, through, out);
            return;
        } else if self.log.term_at(previous.number) != Some(previous.term) {
            let through = self.log.boundary_before(previous.number);
            self.answer(from, round, false, through, out);
            return;
        } else {
            self.take(previous, batch, out)
        };

        self.following.matched = self.following.matched.max(through);
        self.following.leader_committed = self.following.leader_committed.max(committed);
        self.follow_commit(out);
        if let Some(proof) = proof {
            self.weigh(from, proof);
        }
        self.become_sure_if_caught_up(out);
        self.answer(from, round, true, through, out);
    }

    fn take(&mut self, previous: Mark, batch: Option<Batch>, out: &mut Vec<Action>) -> u64 {
        let Some((batch, last)) = batch.and_then(|batch| Some((batch, batch.last()?))) else {
            return previous.number;
        };
        if self.log.term_at(last) != Some(batch.term) {
            if self.log.last().number > previous.number {
                self.remove_from(batch.first, out);
            }
            if !self.save_batch(batch, Source::Received, out) {
                return previous.number;
            }
        }
        last
    }

    fn answer(&mut self, to: Id, round: u64, accepted: bool, through: u64, out: &mut Vec<Action>) {
        let message = Message::Appended(Appended {
            term: self.ballot.term,
            round,
            accepted,
            through,
            sure: !self.ballot.unsure,
            nonce: self.following.nonce,
        });
        self.send_after_saving(to, message, out);
    }

    pub(crate) fn follow_commit(&mut self, out: &mut Vec<Action>) {
        let through = self
            .following
            .leader_committed
            .min(self.following.matched)
            .min(self.disk.durable);
        if through > self.committed {
            self.committed = through;
            out.push(Action::Committed { through });
        }
    }

    fn weigh(&mut self, leader: Id, proof: Proof) {
        let backed = self.following.backed == Some(leader);
        if proof.nonce == self.following.nonce && (proof.third_is_sure || backed) {
            self.following.sure_once_through = Some(proof.end);
        }
    }

    pub(crate) fn become_sure_if_caught_up(&mut self, out: &mut Vec<Action>) {
        let caught_up = self
            .following
            .sure_once_through
            .is_some_and(|end| end <= self.following.matched && end <= self.disk.durable);
        if self.ballot.unsure && caught_up {
            self.mark_sure(out);
        }
    }
}

fn well_formed(term: u64, previous: Mark, batch: Option<Batch>) -> bool {
    batch.is_none_or(|batch| {
        previous.number.checked_add(1) == Some(batch.first)
            && batch.term >= previous.term
            && batch.term <= term
            && batch.last().is_some()
    })
}
