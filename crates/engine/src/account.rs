use std::collections::BTreeMap;

use openbell_protocol::itch::Side;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Holding {
    pub total: u64,
    pub set_aside: u64,
}

impl Holding {
    #[must_use]
    pub fn available(self) -> u64 {
        self.total
            .checked_sub(self.set_aside)
            .expect("no more is set aside than is held")
    }

    pub(crate) fn set_aside(&mut self, amount: u64) {
        assert!(amount <= self.available(), "only what is free is set aside");
        self.set_aside = self
            .set_aside
            .checked_add(amount)
            .expect("what is set aside is part of the total");
    }

    pub(crate) fn release(&mut self, amount: u64) {
        self.set_aside = self
            .set_aside
            .checked_sub(amount)
            .expect("only what was set aside is released");
    }

    pub(crate) fn receive(&mut self, amount: u64) {
        self.total = self
            .total
            .checked_add(amount)
            .expect("everything deposited fits in 64 bits");
    }

    pub(crate) fn pay(&mut self, amount: u64) {
        assert!(amount <= self.available(), "only what is free is paid out");
        self.total = self
            .total
            .checked_sub(amount)
            .expect("what is free is part of the total");
    }
}

#[derive(Debug, Default)]
pub(crate) struct AccountState {
    pub(crate) joined: bool,
    pub(crate) cash: Holding,
    pub(crate) shares: BTreeMap<u16, Holding>,
    pub(crate) last_request: u32,
    pub(crate) live: BTreeMap<u32, u64>,
}

impl AccountState {
    pub(crate) fn backing(&mut self, side: Side, locate: u16) -> &mut Holding {
        match side {
            Side::Buy => &mut self.cash,
            Side::Sell => self.shares.entry(locate).or_default(),
        }
    }

    pub(crate) fn free(&self, side: Side, locate: u16) -> u64 {
        match side {
            Side::Buy => self.cash,
            Side::Sell => self.shares.get(&locate).copied().unwrap_or_default(),
        }
        .available()
    }
}

pub(crate) fn needed(side: Side, shares: u32, price: u32) -> u64 {
    match side {
        Side::Buy => cost(shares, price),
        Side::Sell => u64::from(shares),
    }
}

pub(crate) fn cost(shares: u32, price: u32) -> u64 {
    u64::from(shares)
        .checked_mul(u64::from(price))
        .expect("two 32-bit numbers multiply within 64 bits")
}
