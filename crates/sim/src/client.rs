use std::collections::VecDeque;

use openbell_engine::{Account, ClientOrderId, Command, TimeInForce};
use openbell_protocol::itch::Side;
use openbell_raft::Id;

use crate::random::Random;
use crate::world::SYMBOL;

const MOST_UNANSWERED: usize = 3;
const PATIENCE: u64 = 400;

pub(crate) struct Client {
    pub(crate) account: Account,
    pub(crate) target: Id,
    unanswered: VecDeque<(u32, Command)>,
    next_request: u32,
    heard_at: u64,
    sent_at: u64,
}

impl Client {
    pub(crate) fn new(account: Account) -> Self {
        Self {
            account,
            target: Id::A,
            unanswered: VecDeque::new(),
            next_request: 1,
            heard_at: 0,
            sent_at: 0,
        }
    }

    pub(crate) fn act(&mut self, now: u64, random: &mut Random) -> Vec<Command> {
        if now.saturating_sub(self.heard_at) > PATIENCE {
            self.target = Id::ALL[random.below(3) as usize];
            self.heard_at = now;
            self.sent_at = 0;
        }
        let mut fresh = false;
        if self.unanswered.len() < MOST_UNANSWERED && random.one_in(2) {
            let order = self.order(random);
            self.unanswered.push_back((self.next_request, order));
            self.next_request += 1;
            fresh = true;
        }
        if !fresh && now.saturating_sub(self.sent_at) < PATIENCE / 2 {
            return Vec::new();
        }
        self.sent_at = now;
        self.unanswered.iter().map(|&(_, order)| order).collect()
    }

    pub(crate) fn hear(&mut self, now: u64, request: u32) {
        self.heard_at = now;
        self.unanswered.retain(|&(waiting, _)| waiting > request);
    }

    pub(crate) fn last_request(&self) -> u32 {
        self.next_request - 1
    }

    fn order(&self, random: &mut Random) -> Command {
        Command::Enter {
            account: self.account,
            request: self.next_request,
            side: if random.one_in(2) {
                Side::Buy
            } else {
                Side::Sell
            },
            shares: random.between(1, 50) as u32,
            symbol: SYMBOL,
            price: random.between(99, 101) * 10_000,
            time_in_force: if random.one_in(3) {
                TimeInForce::Day
            } else {
                TimeInForce::ImmediateOrCancel
            },
            client_order_id: ClientOrderId([b' '; 14]),
        }
    }
}
