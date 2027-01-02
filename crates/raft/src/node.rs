use std::collections::VecDeque;

use crate::election::Candidacy;
use crate::follower::Following;
use crate::leader::Leadership;
use crate::log::Log;
use crate::message::{Action, Ballot, Batch, Id, Message, Source};
use crate::random::Random;
use crate::{LEADER_PATIENCE, LONGEST_WAIT, SHORTEST_WAIT};

#[derive(Debug)]
pub(crate) enum Role {
    Follower,
    Candidate(Candidacy),
    Leader(Box<Leadership>),
}

#[derive(Debug, Default)]
pub(crate) struct Disk {
    ticket: u64,
    saved: u64,
    pub(crate) durable: u64,
    saving: VecDeque<(u64, u64)>,
    held: VecDeque<(u64, Id, Message)>,
    sure_after: u64,
}

#[derive(Debug)]
pub struct Raft {
    pub(crate) id: Id,
    pub(crate) now: u64,
    pub(crate) ballot: Ballot,
    pub(crate) log: Log,
    pub(crate) committed: u64,
    pub(crate) role: Role,
    pub(crate) following: Following,
    pub(crate) deadline: u64,
    pub(crate) random: Random,
    pub(crate) disk: Disk,
}

impl Raft {
    #[must_use]
    pub fn new(id: Id, ballot: Ballot, log: Log, seed: u64, now: u64) -> Self {
        let mut ballot = ballot;
        if log.last().term > ballot.term {
            ballot.term = log.last().term;
            ballot.vote = None;
        }
        let mut random = Random::new(seed);
        let following = Following::new(random.next());
        let disk = Disk {
            durable: log.last().number,
            ..Disk::default()
        };
        let mut raft = Self {
            id,
            now,
            ballot,
            committed: log.start().number,
            log,
            role: Role::Follower,
            following,
            deadline: 0,
            random,
            disk,
        };
        raft.wait_again();
        raft
    }

    pub fn tick(&mut self, now: u64, out: &mut Vec<Action>) {
        self.advance(now);
        if matches!(self.role, Role::Leader(_)) {
            self.lead(out);
        } else if self.now >= self.deadline {
            self.stand(true, out);
        }
    }

    pub fn receive(&mut self, now: u64, from: Id, message: Message, out: &mut Vec<Action>) {
        self.advance(now);
        if from == self.id {
            return;
        }
        match message {
            Message::AskVote {
                term,
                trial,
                last,
                candidacy,
            } => self.asked_for_vote(from, term, trial, last, candidacy, out),
            Message::Vote {
                term,
                trial,
                granted,
                sure,
                candidacy,
            } => {
                if !self.meet(term, out) && granted {
                    self.count_vote(from, trial, sure, candidacy, out);
                }
            }
            Message::Append(append) => self.append(from, append, out),
            Message::Appended(reply) => {
                if !self.meet(reply.term, out) && reply.term == self.ballot.term {
                    self.appended(from, reply, out);
                }
            }
        }
    }

    pub fn propose(&mut self, now: u64, count: u32, out: &mut Vec<Action>) {
        self.advance(now);
        let Some(first) = self.log.last().number.checked_add(1) else {
            return;
        };
        let batch = Batch {
            term: self.ballot.term,
            first,
            count,
        };
        if self.is_leading() && batch.last().is_some() {
            self.save_batch(batch, Source::Waiting, out);
            self.replicate_to_all(out);
        }
    }

    pub fn saved(&mut self, now: u64, ticket: u64, out: &mut Vec<Action>) {
        self.advance(now);
        if ticket <= self.disk.saved || ticket > self.disk.ticket {
            return;
        }
        self.disk.saved = ticket;
        while let Some(&(waiting, last)) = self.disk.saving.front() {
            if waiting > ticket {
                break;
            }
            self.disk.durable = last;
            self.disk.saving.pop_front();
        }
        while let Some(&(waiting, to, message)) = self.disk.held.front() {
            if waiting > ticket {
                break;
            }
            out.push(Action::Send { to, message });
            self.disk.held.pop_front();
        }
        if matches!(self.role, Role::Leader(_)) {
            self.advance_commit(out);
        } else {
            self.follow_commit(out);
            self.become_sure_if_caught_up(out);
        }
    }

    #[must_use]
    pub fn term(&self) -> u64 {
        self.ballot.term
    }

    #[must_use]
    pub fn is_leading(&self) -> bool {
        matches!(&self.role, Role::Leader(leadership) if leadership.announced)
    }

    #[must_use]
    pub fn a_follower_is_behind_by(&self, batches: usize) -> bool {
        let Role::Leader(leadership) = &self.role else {
            return false;
        };
        let end = self.log.last().number;
        self.id.others().iter().any(|peer| {
            let (heard_at, acked) = leadership.progress(*peer);
            self.now.saturating_sub(heard_at) < LEADER_PATIENCE
                && self.log.batches_between(acked, end) > batches
        })
    }

    pub(crate) fn is_sure(&self) -> bool {
        !self.ballot.unsure && self.disk.saved >= self.disk.sure_after
    }

    fn advance(&mut self, now: u64) {
        self.now = self.now.max(now);
    }

    pub(crate) fn wait_again(&mut self) {
        let spread = LONGEST_WAIT.saturating_sub(SHORTEST_WAIT).saturating_add(1);
        let extra = self.random.next().checked_rem(spread).unwrap_or_default();
        self.deadline = self.now.saturating_add(SHORTEST_WAIT).saturating_add(extra);
    }

    pub(crate) fn meet(&mut self, term: u64, out: &mut Vec<Action>) -> bool {
        let newer = term > self.ballot.term;
        if newer {
            self.enter(term, None, out);
        }
        newer
    }

    pub(crate) fn enter(&mut self, term: u64, vote: Option<Id>, out: &mut Vec<Action>) {
        self.step_down(out);
        self.ballot.term = term;
        self.ballot.vote = vote;
        self.following = Following::new(self.random.next());
        self.save_ballot(out);
    }

    pub(crate) fn step_down(&mut self, out: &mut Vec<Action>) {
        if matches!(self.role, Role::Follower) {
            return;
        }
        if self.is_leading() {
            out.push(Action::Leading(false));
        }
        self.role = Role::Follower;
        self.wait_again();
    }

    fn next_ticket(&mut self) -> u64 {
        self.disk.ticket = self.disk.ticket.saturating_add(1);
        let last = self.log.last().number;
        self.disk.saving.push_back((self.disk.ticket, last));
        self.disk.ticket
    }

    pub(crate) fn save_ballot(&mut self, out: &mut Vec<Action>) {
        let ticket = self.next_ticket();
        out.push(Action::SaveBallot {
            ballot: self.ballot,
            ticket,
        });
    }

    pub(crate) fn mark_sure(&mut self, out: &mut Vec<Action>) {
        self.ballot.unsure = false;
        self.save_ballot(out);
        self.disk.sure_after = self.disk.ticket;
    }

    pub(crate) fn save_batch(
        &mut self,
        batch: Batch,
        source: Source,
        out: &mut Vec<Action>,
    ) -> bool {
        if !self.log.push(batch) {
            return false;
        }
        let ticket = self.next_ticket();
        out.push(Action::Save {
            batch,
            source,
            ticket,
        });
        true
    }

    pub(crate) fn remove_from(&mut self, from: u64, out: &mut Vec<Action>) {
        self.log.remove_from(from);
        let last = self.log.last().number;
        self.disk.durable = self.disk.durable.min(last);
        for (_, saving) in &mut self.disk.saving {
            *saving = (*saving).min(last);
        }
        let ticket = self.next_ticket();
        out.push(Action::Remove { from, ticket });
    }

    pub(crate) fn send_after_saving(&mut self, to: Id, message: Message, out: &mut Vec<Action>) {
        if self.disk.saved >= self.disk.ticket {
            out.push(Action::Send { to, message });
        } else {
            self.disk.held.push_back((self.disk.ticket, to, message));
        }
    }
}
