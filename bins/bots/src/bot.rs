use openbell_protocol::ouch::{Inbound, Outbound};

use crate::maker::Maker;
use crate::portfolio::{Mismatch, Portfolio};
use crate::taker::Taker;
use crate::view::View;

pub enum Strategy {
    Maker(Maker),
    Taker(Taker),
}

pub struct Bot {
    pub portfolio: Portfolio,
    strategy: Strategy,
}

impl Bot {
    #[must_use]
    pub fn new(portfolio: Portfolio, strategy: Strategy) -> Self {
        Self {
            portfolio,
            strategy,
        }
    }

    pub fn step(&mut self, view: &View) -> Vec<Inbound> {
        match &mut self.strategy {
            Strategy::Maker(maker) => maker.step(view, &mut self.portfolio),
            Strategy::Taker(taker) => taker.step(view, &mut self.portfolio),
        }
    }

    pub fn hear(&mut self, reply: &Outbound) -> Result<(), Mismatch> {
        self.portfolio.hear(reply)
    }
}
