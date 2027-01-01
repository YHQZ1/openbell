use crate::SHORTEST_WAIT;
use crate::message::{Action, Id, Mark, Message};
use crate::node::{Raft, Role};

#[derive(Debug)]
pub(crate) struct Candidacy {
    trial: bool,
    number: u64,
    votes: [Option<bool>; 3],
}

impl Candidacy {
    fn wins(&self) -> bool {
        let granted = self.votes.iter().flatten();
        let from_sure = granted.clone().filter(|&&sure| sure).count();
        from_sure >= 2 || granted.count() == 3
    }
}

impl Raft {
    pub(crate) fn stand(&mut self, trial: bool, out: &mut Vec<Action>) {
        let term = self.ballot.term.saturating_add(1);
        if !trial {
            self.enter(term, Some(self.id), out);
        }
        let mut votes = [None; 3];
        votes[self.id.index()] = Some(!self.ballot.unsure);
        let candidacy = self.random.next();
        self.role = Role::Candidate(Candidacy {
            trial,
            number: candidacy,
            votes,
        });
        self.following.leader = None;
        self.wait_again();
        for to in self.id.others() {
            let message = Message::AskVote {
                term,
                trial,
                last: self.log.last(),
                candidacy,
            };
            self.send_after_saving(to, message, out);
        }
    }

    pub(crate) fn asked_for_vote(
        &mut self,
        from: Id,
        term: u64,
        trial: bool,
        last: Mark,
        candidacy: u64,
        out: &mut Vec<Action>,
    ) {
        let complete = last >= self.log.last();
        let granted = if trial {
            term > self.ballot.term && complete && !self.hears_a_leader()
        } else {
            self.meet(term, out);
            let free = self.ballot.vote.is_none_or(|vote| vote == from);
            let granted = term == self.ballot.term && free && complete;
            if granted {
                self.ballot.vote = Some(from);
                self.remember_backing(from);
                self.save_ballot(out);
                self.wait_again();
            }
            granted
        };
        let vote = Message::Vote {
            term: self.ballot.term,
            trial,
            granted,
            sure: !self.ballot.unsure,
            candidacy,
        };
        self.send_after_saving(from, vote, out);
    }

    fn hears_a_leader(&self) -> bool {
        matches!(self.role, Role::Leader(_))
            || self
                .following
                .heard_at
                .is_some_and(|at| self.now.saturating_sub(at) < SHORTEST_WAIT)
    }

    pub(crate) fn count_vote(
        &mut self,
        from: Id,
        trial: bool,
        sure: bool,
        number: u64,
        out: &mut Vec<Action>,
    ) {
        let Role::Candidate(candidacy) = &mut self.role else {
            return;
        };
        if candidacy.trial != trial || candidacy.number != number {
            return;
        }
        candidacy.votes[from.index()] = Some(sure);
        if !candidacy.wins() {
            return;
        }
        if trial {
            self.stand(false, out);
        } else {
            self.take_the_lead(out);
        }
    }
}
