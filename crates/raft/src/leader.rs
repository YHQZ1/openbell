use crate::message::{Action, Append, Appended, Batch, Id, Mark, Message, Proof, Source};
use crate::node::{Raft, Role};
use crate::{HEARTBEAT, LEADER_PATIENCE, MOST_IN_FLIGHT};

#[derive(Debug)]
pub(crate) struct Leadership {
    empty_message: u64,
    pub(crate) announced: bool,
    first_round: u64,
    round: u64,
    next_heartbeat: u64,
    stuck_since: Option<u64>,
    peers: [Peer; 3],
}

#[derive(Clone, Copy, Debug, Default)]
struct Peer {
    sent: u64,
    acked: u64,
    matched: u64,
    heard_at: u64,
    heard_round: u64,
    rewound_at: u64,
    searching: bool,
    sure: bool,
    asked: Option<Asked>,
}

#[derive(Clone, Copy, Debug)]
struct Asked {
    nonce: u64,
    round: u64,
    end: u64,
}

impl Leadership {
    pub(crate) fn progress(&self, peer: Id) -> (u64, u64) {
        let peer = self.peers[peer.index()];
        (peer.heard_at, peer.acked)
    }
}

impl Raft {
    pub(crate) fn take_the_lead(&mut self, out: &mut Vec<Action>) {
        let before = self.log.last().number;
        let Some(first) = before.checked_add(1) else {
            return;
        };
        let round = self.random.next() >> 1;
        let peer = Peer {
            sent: before,
            acked: before,
            heard_at: self.now,
            ..Peer::default()
        };
        self.role = Role::Leader(Box::new(Leadership {
            empty_message: first,
            announced: false,
            first_round: round,
            round,
            next_heartbeat: self.now.saturating_add(HEARTBEAT),
            stuck_since: None,
            peers: [peer; 3],
        }));
        let empty = Batch {
            term: self.ballot.term,
            first,
            count: 1,
        };
        self.save_batch(empty, Source::Empty, out);
        if self.ballot.unsure {
            self.mark_sure(out);
        }
        self.replicate_to_all(out);
    }

    pub(crate) fn lead(&mut self, out: &mut Vec<Action>) {
        let now = self.now;
        let others = self.id.others();
        let Role::Leader(leadership) = &mut self.role else {
            return;
        };
        let silent = others.iter().all(|peer| {
            now.saturating_sub(leadership.peers[peer.index()].heard_at) >= LEADER_PATIENCE
        });
        let stuck = others.iter().all(|peer| {
            let peer = leadership.peers[peer.index()];
            !peer.sure && peer.acked >= leadership.empty_message
        });
        leadership.stuck_since = stuck.then(|| leadership.stuck_since.unwrap_or(now));
        let stuck_too_long = leadership
            .stuck_since
            .is_some_and(|since| now.saturating_sub(since) >= LEADER_PATIENCE);
        if silent || stuck_too_long {
            self.step_down(out);
            return;
        }
        if now < leadership.next_heartbeat {
            return;
        }
        leadership.next_heartbeat = now.saturating_add(HEARTBEAT);
        for peer in others {
            self.send_append(peer, None, out);
            self.replicate(peer, out);
        }
    }

    pub(crate) fn replicate_to_all(&mut self, out: &mut Vec<Action>) {
        for peer in self.id.others() {
            self.replicate(peer, out);
        }
    }

    fn replicate(&mut self, to: Id, out: &mut Vec<Action>) {
        loop {
            let Role::Leader(leadership) = &self.role else {
                return;
            };
            let peer = leadership.peers[to.index()];
            let limit = if peer.searching { 1 } else { MOST_IN_FLIGHT };
            if self.log.batches_between(peer.acked, peer.sent) >= limit {
                return;
            }
            let Some(batch) = self.log.batch_after(peer.sent) else {
                return;
            };
            self.send_append(to, Some(batch), out);
        }
    }

    fn send_append(&mut self, to: Id, batch: Option<Batch>, out: &mut Vec<Action>) {
        let Role::Leader(leadership) = &mut self.role else {
            return;
        };
        leadership.round = leadership.round.saturating_add(1);
        let peer = leadership.peers[to.index()];
        let third = leadership.peers[self.id.third(to).index()];
        let proof = peer
            .asked
            .filter(|asked| third.heard_round > asked.round)
            .map(|asked| Proof {
                nonce: asked.nonce,
                end: asked.end,
                third_is_sure: third.sure,
            });
        let Some(term) = self.log.term_at(peer.sent) else {
            return;
        };
        let previous = Mark {
            term,
            number: peer.sent,
        };
        if let Some(last) = batch.and_then(Batch::last) {
            leadership.peers[to.index()].sent = last;
        }
        out.push(Action::Send {
            to,
            message: Message::Append(Append {
                term: self.ballot.term,
                round: leadership.round,
                previous,
                batch,
                committed: self.committed,
                proof,
            }),
        });
    }

    pub(crate) fn appended(&mut self, from: Id, reply: Appended, out: &mut Vec<Action>) {
        let Appended {
            round,
            accepted,
            through,
            sure,
            nonce,
            ..
        } = reply;
        let Role::Leader(leadership) = &mut self.role else {
            return;
        };
        if round < leadership.first_round || round > leadership.round {
            return;
        }
        let now_round = leadership.round;
        let peer = &mut leadership.peers[from.index()];
        peer.heard_at = self.now;
        if round >= peer.heard_round {
            peer.heard_round = round;
            peer.sure = sure;
        }
        if sure {
            peer.asked = None;
        } else if peer.asked.is_none_or(|asked| asked.nonce != nonce) {
            peer.asked = Some(Asked {
                nonce,
                round: now_round,
                end: self.log.last().number,
            });
        }
        if accepted {
            let through = self.log.boundary(through);
            if sure {
                peer.matched = peer.matched.max(through);
            }
            peer.acked = peer.acked.max(through);
            peer.sent = peer.sent.max(through);
            peer.searching = false;
        } else if round > peer.rewound_at {
            peer.rewound_at = now_round;
            peer.searching = true;
            let back = self.log.boundary(through.min(peer.sent));
            peer.sent = back;
            peer.acked = back;
            peer.matched = peer.matched.min(back);
        }
        self.advance_commit(out);
        self.replicate(from, out);
    }

    pub(crate) fn advance_commit(&mut self, out: &mut Vec<Action>) {
        let own = self.is_sure().then_some(self.disk.durable);
        let Role::Leader(leadership) = &mut self.role else {
            return;
        };
        let mut held = [own, None, None];
        for (slot, peer) in held[1..].iter_mut().zip(self.id.others()) {
            *slot = Some(leadership.peers[peer.index()].matched);
        }
        held.sort_unstable_by(|first, second| second.cmp(first));
        let Some(through) = held[1] else {
            return;
        };
        if through > self.committed && self.log.term_at(through) == Some(self.ballot.term) {
            self.committed = through;
            out.push(Action::Committed { through });
        }
        if !leadership.announced && self.committed >= leadership.empty_message {
            leadership.announced = true;
            out.push(Action::Leading(true));
        }
    }
}
