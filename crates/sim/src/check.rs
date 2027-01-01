use std::collections::{BTreeMap, BTreeSet};

use openbell_engine::{Account, Engine, Event, ReplyBody};
use openbell_raft::{Ballot, Id, LEADER_PATIENCE};

use crate::journal::{Entry, Journal};
use crate::world::{ACCOUNTS, CASH, SHARES};

type Held = (u64, u64, u64);

#[derive(Default)]
pub(crate) struct Checker {
    committed: Vec<(Entry, u64)>,
    carried_out: BTreeMap<(Account, u32), u64>,
    held_while_sure: [BTreeSet<Held>; 3],
    held_ever: [BTreeSet<Held>; 3],
    leaders: BTreeMap<u64, (Id, u64)>,
    pub(crate) violation: Option<String>,
}

fn held(number: u64, entry: &Entry) -> Held {
    (number, entry.term, entry.time)
}

impl Checker {
    pub(crate) fn fail(&mut self, what: String) {
        self.violation.get_or_insert(what);
    }

    pub(crate) fn committed_count(&self) -> u64 {
        self.committed.len() as u64
    }

    pub(crate) fn leads(&mut self, id: Id, life: u64, term: u64) {
        let claim = (id, life);
        let first = *self.leaders.entry(term).or_insert(claim);
        if first != claim {
            self.fail(format!(
                "term {term} has two leaders: {:?} and {id:?}",
                first.0
            ));
        }
    }

    pub(crate) fn has_led(&self, id: Id, life: u64, term: u64) -> bool {
        self.leaders.get(&term) == Some(&(id, life))
    }

    pub(crate) fn announced(&mut self, id: Id, term: u64, log: &Journal, applied: u64) {
        if log.get(applied).is_none_or(|entry| entry.term != term) {
            self.fail(format!(
                "{id:?} takes orders before applying a message of its own term {term}"
            ));
        }
        for (number, (entry, _)) in (1..).zip(&self.committed) {
            if entry.term <= term && log.get(number) != Some(entry) {
                self.fail(format!(
                    "{id:?} leads term {term} without committed message {number} of term {}",
                    entry.term
                ));
                return;
            }
        }
    }

    pub(crate) fn still_leading(&mut self, id: Id, silence: u64) {
        if silence >= LEADER_PATIENCE {
            self.fail(format!(
                "{id:?} still leads after hearing from neither follower for {silence} ms"
            ));
        }
    }

    pub(crate) fn leader_commits(&mut self, id: Id, term: u64, through: u64, log: &Journal) {
        if log.get(through).is_none_or(|entry| entry.term != term) {
            self.fail(format!(
                "{id:?} leads term {term} and commits through {through}, which is not of its term"
            ));
        }
    }

    pub(crate) fn follower_commits(&mut self, id: Id, through: u64, shown: u64) {
        if through > shown {
            self.fail(format!(
                "{id:?} commits through {through} and was shown to match only through {shown}"
            ));
        }
    }

    pub(crate) fn removing(&mut self, id: Id, from: u64, log: &Journal) {
        for number in from..=log.last() {
            let committed = self.committed.get(number as usize - 1);
            if committed.is_some_and(|(entry, _)| log.get(number) == Some(entry)) {
                self.fail(format!("{id:?} removes committed message {number}"));
                return;
            }
        }
    }

    pub(crate) fn on_disk(&mut self, id: Id, ballot: Ballot, log: &Journal, from: u64) {
        for number in from..=log.last() {
            let Some(entry) = log.get(number) else {
                continue;
            };
            self.held_ever[id.index()].insert(held(number, entry));
            if !ballot.unsure {
                self.held_while_sure[id.index()].insert(held(number, entry));
            }
        }
    }

    pub(crate) fn became_sure(&mut self, id: Id, log: &Journal) {
        for (number, (entry, _)) in (1..).zip(&self.committed) {
            if self.held_ever[id.index()].contains(&held(number, entry))
                && log.get(number) != Some(entry)
            {
                self.fail(format!(
                    "{id:?} counts again without committed message {number}, which it once saved"
                ));
                return;
            }
        }
        self.on_disk(
            id,
            Ballot {
                term: 0,
                vote: None,
                unsure: false,
            },
            log,
            1,
        );
    }

    pub(crate) fn applied(
        &mut self,
        id: Id,
        number: u64,
        entry: Entry,
        engine: &Engine,
        events: &[Event],
    ) {
        let fingerprint = engine.fingerprint();
        match self.committed.get(number as usize - 1) {
            Some(&(first, _)) if first != entry => {
                self.fail(format!(
                    "committed message {number} changed: {id:?} applied one of term {} where one of term {} was",
                    entry.term, first.term
                ));
            }
            Some(&(_, expected)) if expected != fingerprint => {
                self.fail(format!(
                    "engines differ after message {number}: {id:?} has {fingerprint:016x}, not {expected:016x}"
                ));
            }
            Some(_) => {}
            None if number == self.committed_count() + 1 => {
                self.first_commit(number, &entry);
                self.committed.push((entry, fingerprint));
                self.carry_out(number, events);
            }
            None => self.fail(format!(
                "{id:?} applied message {number} with a gap before it"
            )),
        }
        self.money(id, engine);
    }

    fn first_commit(&mut self, number: u64, entry: &Entry) {
        let holders = self
            .held_while_sure
            .iter()
            .filter(|disk| disk.contains(&held(number, entry)))
            .count();
        if holders < 2 {
            self.fail(format!(
                "message {number} was committed with {holders} sure disk(s) having saved it"
            ));
        }
    }

    fn carry_out(&mut self, number: u64, events: &[Event]) {
        for event in events {
            let Event::Reply(reply) = event else {
                continue;
            };
            let (ReplyBody::Accepted { request, .. } | ReplyBody::Rejected { request, .. }) =
                reply.body
            else {
                continue;
            };
            if let Some(first) = self.carried_out.insert((reply.account, request), number) {
                self.fail(format!(
                    "order {request} of account {} was carried out twice, at {first} and {number}",
                    reply.account.0
                ));
            }
        }
    }

    pub(crate) fn confirmed(&mut self, account: Account, request: u32) {
        if !self.carried_out.contains_key(&(account, request)) {
            self.fail(format!(
                "order {request} of account {} was confirmed but is not committed",
                account.0
            ));
        }
    }

    fn money(&mut self, id: Id, engine: &Engine) {
        let mut cash = 0;
        let mut shares = 0;
        for account in ACCOUNTS {
            cash += engine.cash(account).map_or(0, |held| held.total);
            shares += engine.shares(account, 1).total;
        }
        let accounts = ACCOUNTS.len() as u64;
        if cash != accounts * CASH || shares != accounts * SHARES {
            self.fail(format!(
                "cash or shares no longer add up on {id:?}: {cash} and {shares}"
            ));
        }
    }
}
