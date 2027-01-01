use std::collections::{BTreeMap, HashMap, btree_map, hash_map};
use std::{fmt, iter};

use openbell_protocol::itch::{Price, Side};

pub mod hash;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub id: u64,
    pub side: Side,
    pub price: Price,
    pub shares: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    pub price: Price,
    pub shares: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BookError {
    UnknownOrder(u64),
    DuplicateOrder(u64),
    ZeroShares(u64),
    TooManyShares {
        order: u64,
        requested: u32,
        remaining: u32,
    },
}

impl fmt::Display for BookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::UnknownOrder(order) => write!(f, "order {order} is not in the book"),
            Self::DuplicateOrder(order) => write!(f, "order {order} is already in the book"),
            Self::ZeroShares(order) => write!(f, "zero shares given for order {order}"),
            Self::TooManyShares {
                order,
                requested,
                remaining,
            } => write!(
                f,
                "cannot remove {requested} shares from order {order}, which has {remaining}"
            ),
        }
    }
}

impl std::error::Error for BookError {}

#[derive(Debug)]
struct Slot {
    order: Order,
    prev: Option<usize>,
    next: Option<usize>,
}

#[derive(Debug)]
struct Queue {
    first: usize,
    last: usize,
    shares: u64,
}

#[derive(Debug, Default)]
pub struct Book {
    bids: BTreeMap<Price, Queue>,
    asks: BTreeMap<Price, Queue>,
    slots: Vec<Slot>,
    free: Vec<usize>,
    positions: HashMap<u64, usize>,
}

impl Book {
    pub fn add(&mut self, order: Order) -> Result<(), BookError> {
        if order.shares == 0 {
            return Err(BookError::ZeroShares(order.id));
        }
        let hash_map::Entry::Vacant(entry) = self.positions.entry(order.id) else {
            return Err(BookError::DuplicateOrder(order.id));
        };
        let position = self.free.pop().unwrap_or(self.slots.len());
        entry.insert(position);

        let queues = match order.side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        };
        let (mut prev, mut next) = (None, None);
        match queues.entry(order.price) {
            btree_map::Entry::Vacant(entry) => {
                entry.insert(Queue {
                    first: position,
                    last: position,
                    shares: u64::from(order.shares),
                });
            }
            btree_map::Entry::Occupied(entry) => {
                let queue = entry.into_mut();
                queue.shares = queue
                    .shares
                    .checked_add(u64::from(order.shares))
                    .expect("shares at one price fit in 64 bits");
                prev = Some(queue.last);
                while let Some(ahead) = prev.filter(|&ahead| self.slots[ahead].order.id > order.id)
                {
                    next = prev;
                    prev = self.slots[ahead].prev;
                }
                match prev {
                    Some(prev) => self.slots[prev].next = Some(position),
                    None => queue.first = position,
                }
                match next {
                    Some(next) => self.slots[next].prev = Some(position),
                    None => queue.last = position,
                }
            }
        }

        let slot = Slot { order, prev, next };
        if position == self.slots.len() {
            self.slots.push(slot);
        } else {
            self.slots[position] = slot;
        }
        Ok(())
    }

    pub fn reduce(&mut self, id: u64, shares: u32) -> Result<(), BookError> {
        let position = self.position(id)?;
        if shares == 0 {
            return Err(BookError::ZeroShares(id));
        }
        let order = &mut self.slots[position].order;
        let remaining = order
            .shares
            .checked_sub(shares)
            .ok_or(BookError::TooManyShares {
                order: id,
                requested: shares,
                remaining: order.shares,
            })?;
        if remaining == 0 {
            return self.delete(id);
        }
        order.shares = remaining;
        let Order { side, price, .. } = *order;
        self.queue_mut(side, price).subtract(shares);
        Ok(())
    }

    pub fn delete(&mut self, id: u64) -> Result<(), BookError> {
        let position = self.position(id)?;
        let Slot { order, prev, next } = self.slots[position];

        if let Some(prev) = prev {
            self.slots[prev].next = next;
        }
        if let Some(next) = next {
            self.slots[next].prev = prev;
        }
        let queue = self.queue_mut(order.side, order.price);
        queue.subtract(order.shares);
        match (prev, next) {
            (None, None) => {
                self.queues_mut(order.side).remove(&order.price);
            }
            (None, Some(next)) => queue.first = next,
            (Some(prev), None) => queue.last = prev,
            (Some(_), Some(_)) => {}
        }

        self.positions.remove(&id);
        self.free.push(position);
        Ok(())
    }

    pub fn replace(
        &mut self,
        old: u64,
        new: u64,
        shares: u32,
        price: Price,
    ) -> Result<(), BookError> {
        let side = self.slots[self.position(old)?].order.side;
        if self.positions.contains_key(&new) {
            return Err(BookError::DuplicateOrder(new));
        }
        if shares == 0 {
            return Err(BookError::ZeroShares(new));
        }
        self.delete(old)?;
        self.add(Order {
            id: new,
            side,
            price,
            shares,
        })
    }

    #[must_use]
    pub fn get(&self, id: u64) -> Option<Order> {
        self.positions
            .get(&id)
            .map(|&position| self.slots[position].order)
    }

    #[must_use]
    pub fn best_bid(&self) -> Option<Level> {
        self.best_queue(Side::Buy).map(level)
    }

    #[must_use]
    pub fn best_ask(&self) -> Option<Level> {
        self.best_queue(Side::Sell).map(level)
    }

    #[must_use]
    pub fn first(&self, side: Side) -> Option<Order> {
        self.best_queue(side)
            .map(|(_, queue)| self.slots[queue.first].order)
    }

    pub fn depth(&self, side: Side) -> impl Iterator<Item = Level> {
        self.queues(side).map(level)
    }

    pub fn orders(&self, side: Side) -> impl Iterator<Item = Order> {
        self.queues(side)
            .flat_map(|(_, queue)| {
                iter::successors(Some(queue.first), |&position| self.slots[position].next)
            })
            .map(|position| self.slots[position].order)
    }

    fn position(&self, id: u64) -> Result<usize, BookError> {
        self.positions
            .get(&id)
            .copied()
            .ok_or(BookError::UnknownOrder(id))
    }

    fn queues(&self, side: Side) -> Box<dyn Iterator<Item = (&Price, &Queue)> + '_> {
        match side {
            Side::Buy => Box::new(self.bids.iter().rev()),
            Side::Sell => Box::new(self.asks.iter()),
        }
    }

    fn best_queue(&self, side: Side) -> Option<(&Price, &Queue)> {
        match side {
            Side::Buy => self.bids.last_key_value(),
            Side::Sell => self.asks.first_key_value(),
        }
    }

    fn queues_mut(&mut self, side: Side) -> &mut BTreeMap<Price, Queue> {
        match side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        }
    }

    fn queue_mut(&mut self, side: Side, price: Price) -> &mut Queue {
        self.queues_mut(side)
            .get_mut(&price)
            .expect("every order has a queue at its price")
    }
}

fn level((&price, queue): (&Price, &Queue)) -> Level {
    Level {
        price,
        shares: queue.shares,
    }
}

impl Queue {
    fn subtract(&mut self, shares: u32) {
        self.shares = self
            .shares
            .checked_sub(u64::from(shares))
            .expect("a queue holds at least the shares of its orders");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freed_positions_are_reused() {
        let mut book = Book::default();
        for id in 0..1_000 {
            for id in [id * 2, id * 2 + 1] {
                book.add(Order {
                    id,
                    side: Side::Buy,
                    price: Price(100),
                    shares: 1,
                })
                .unwrap();
            }
            book.delete(id * 2).unwrap();
            book.reduce(id * 2 + 1, 1).unwrap();
        }
        assert_eq!(book.slots.len(), 2);
        assert_eq!(book.free.len(), 2);
        assert!(book.positions.is_empty());
    }
}
