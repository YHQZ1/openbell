use std::collections::BTreeSet;
use std::sync::Arc;

use openbell_engine::{Account, Command, Engine, Event};
use openbell_protocol::door;

use crate::clock::Day;
use crate::today::{To, Today};
use crate::translate::outbound;

#[derive(Default)]
struct Outbox {
    bytes: Vec<u8>,
    messages: Vec<(To, usize)>,
}

impl Outbox {
    fn put(&mut self, to: To, write: impl FnOnce(&mut Vec<u8>)) {
        write(&mut self.bytes);
        self.messages.push((to, self.bytes.len()));
    }

    fn deliver(&mut self, today: &Today) {
        let mut start = 0;
        let mut touched = BTreeSet::new();
        for &(to, end) in &self.messages {
            today.stream(to).push(&self.bytes[start..end]);
            touched.insert(to);
            start = end;
        }
        for to in touched {
            today.stream(to).announce();
        }
        self.bytes.clear();
        self.messages.clear();
    }
}

pub(crate) struct Book {
    pub(crate) today: Arc<Today>,
    pub(crate) engine: Engine,
    events: Vec<Event>,
    outbox: Outbox,
}

impl Book {
    pub(crate) fn new(day: Day, accounts: &[Account]) -> Self {
        Self {
            today: Arc::new(Today::new(day, accounts.iter().copied())),
            engine: Engine::default(),
            events: Vec::new(),
            outbox: Outbox::default(),
        }
    }

    pub(crate) fn apply(&mut self, time: u64, command: &Command) {
        self.engine.apply(time, command, &mut self.events);
        route(command, &self.engine, &mut self.events, &mut self.outbox);
    }

    pub(crate) fn deliver(&mut self) {
        self.outbox.deliver(&self.today);
    }
}

fn route(command: &Command, engine: &Engine, events: &mut Vec<Event>, outbox: &mut Outbox) {
    let refused = events
        .iter()
        .any(|event| matches!(event, Event::Refused { .. }));
    match *command {
        Command::Join { account, amount } => {
            let account_number = account.0;
            let reply = if refused {
                door::Reply::JoinRefused {
                    account: account_number,
                }
            } else {
                door::Reply::Joined {
                    account: account_number,
                    cash: amount,
                }
            };
            outbox.put(To::Door, |bytes| reply.encode(bytes));
        }
        Command::DepositShares {
            account,
            symbol,
            shares,
        } if !refused && engine.joined(account) => {
            let reply = door::Reply::Holds {
                account: account.0,
                symbol,
                shares,
            };
            outbox.put(To::Door, |bytes| reply.encode(bytes));
        }
        _ => {}
    }
    for event in events.drain(..) {
        match event {
            Event::Reply(reply) => {
                let mut message = Vec::new();
                outbound(&reply).encode(&mut message);
                let account = reply.account;
                let through_the_door = account.0 >= door::FIRST_ACCOUNT;
                if !through_the_door || engine.joined(account) {
                    outbox.put(To::Account(account), |bytes| {
                        bytes.extend_from_slice(&message);
                    });
                }
                if through_the_door {
                    let reply = door::Reply::Order {
                        account: account.0,
                        message: &message,
                    };
                    outbox.put(To::Door, |bytes| reply.encode(bytes));
                }
            }
            Event::Feed(message) => outbox.put(To::Feed, |bytes| {
                message
                    .encode(bytes)
                    .expect("the engine publishes only what ITCH can carry");
            }),
            Event::Refused { .. } => {}
        }
    }
}
