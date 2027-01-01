use openbell_engine::{Account, Command};
use openbell_raft::Id;

use crate::world::{CLIENT_PAUSE, Happening, World};

impl World {
    pub(crate) fn client_acts(&mut self, client: usize) {
        let orders = self.clients[client].act(self.now, &mut self.random);
        let target = self.clients[client].target;
        if !orders.is_empty() && !self.random.one_in(self.weather.lost) {
            let delay = self.delay();
            self.after(delay, Happening::Orders(target, client, orders));
        }
        let pause = self.random.between(CLIENT_PAUSE / 2, CLIENT_PAUSE);
        self.after(pause, Happening::ClientActs(client));
    }

    pub(crate) fn orders(&mut self, id: Id, client: usize, orders: Vec<Command>) {
        let machine = &mut self.machines[id.index()];
        if !machine.raft.as_ref().is_some_and(|raft| raft.is_leading()) {
            return;
        }
        let account = self.clients[client].account;
        let mut already = Vec::new();
        for order in orders {
            let Command::Enter { request, .. } = order else {
                continue;
            };
            if machine.carried_out.contains(&(account, request)) {
                already.push(request);
            } else if !machine.queue.contains(&order) {
                machine.queue.push(order);
            }
        }
        for request in already {
            self.answer(account, request);
        }
        self.propose(id);
    }

    pub(crate) fn answer(&mut self, account: Account, request: u32) {
        let Some(client) = self.clients.iter().position(|c| c.account == account) else {
            return;
        };
        if self.random.one_in(self.weather.lost) {
            return;
        }
        let delay = self.delay();
        self.after(delay, Happening::Confirm(client, request));
    }

    pub(crate) fn confirm(&mut self, client: usize, request: u32) {
        let account = self.clients[client].account;
        self.checker.confirmed(account, request);
        self.tally.confirmed += 1;
        self.clients[client].hear(self.now, request);
        if let Some(recovery) = &mut self.recovery
            && request > recovery.orders_before[client]
        {
            recovery.traded = true;
        }
    }
}
