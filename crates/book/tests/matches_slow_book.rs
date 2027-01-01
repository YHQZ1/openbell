use openbell_book::{Book, BookError, Level, Order};
use openbell_protocol::itch::{Price, Side};
use proptest::prelude::*;

const ORDER_NUMBERS: u8 = 24;

#[derive(Default)]
struct SlowBook {
    waiting: Vec<Order>,
}

impl SlowBook {
    fn find(&self, id: u64) -> Result<usize, BookError> {
        self.waiting
            .iter()
            .position(|order| order.id == id)
            .ok_or(BookError::UnknownOrder(id))
    }

    fn add(&mut self, order: Order) -> Result<(), BookError> {
        if order.shares == 0 {
            return Err(BookError::ZeroShares(order.id));
        }
        if self.find(order.id).is_ok() {
            return Err(BookError::DuplicateOrder(order.id));
        }
        self.waiting.push(order);
        Ok(())
    }

    fn reduce(&mut self, id: u64, shares: u32) -> Result<(), BookError> {
        let at = self.find(id)?;
        let remaining = self.waiting[at].shares;
        if shares == 0 {
            return Err(BookError::ZeroShares(id));
        }
        if shares > remaining {
            return Err(BookError::TooManyShares {
                order: id,
                requested: shares,
                remaining,
            });
        }
        self.waiting[at].shares -= shares;
        self.waiting.retain(|order| order.shares > 0);
        Ok(())
    }

    fn delete(&mut self, id: u64) -> Result<(), BookError> {
        let at = self.find(id)?;
        self.waiting.remove(at);
        Ok(())
    }

    fn replace(&mut self, old: u64, new: u64, shares: u32, price: Price) -> Result<(), BookError> {
        let at = self.find(old)?;
        if self.find(new).is_ok() {
            return Err(BookError::DuplicateOrder(new));
        }
        if shares == 0 {
            return Err(BookError::ZeroShares(new));
        }
        let side = self.waiting.remove(at).side;
        self.waiting.push(Order {
            id: new,
            side,
            price,
            shares,
        });
        Ok(())
    }

    fn orders(&self, side: Side) -> Vec<Order> {
        let mut orders: Vec<Order> = self
            .waiting
            .iter()
            .copied()
            .filter(|order| order.side == side)
            .collect();
        orders.sort_by_key(|order| order.id);
        orders.sort_by(|a, b| match side {
            Side::Buy => b.price.cmp(&a.price),
            Side::Sell => a.price.cmp(&b.price),
        });
        orders
    }

    fn depth(&self, side: Side) -> Vec<Level> {
        self.orders(side)
            .chunk_by(|a, b| a.price == b.price)
            .map(|orders| Level {
                price: orders[0].price,
                shares: orders.iter().map(|order| u64::from(order.shares)).sum(),
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
enum Action {
    Add(Order),
    Reduce(u64, u32),
    Delete(u64),
    Replace(u64, u64, u32, Price),
}

fn action() -> impl Strategy<Value = Action> {
    let id = || 0..u64::from(ORDER_NUMBERS);
    let price = || (100u32..104).prop_map(Price);
    let shares = || 0u32..6;
    let side = prop_oneof![Just(Side::Buy), Just(Side::Sell)];
    prop_oneof![
        4 => (id(), side, price(), shares()).prop_map(|(id, side, price, shares)| {
            Action::Add(Order { id, side, price, shares })
        }),
        2 => (id(), shares()).prop_map(|(id, shares)| Action::Reduce(id, shares)),
        1 => id().prop_map(Action::Delete),
        1 => (id(), id(), shares(), price())
            .prop_map(|(old, new, shares, price)| Action::Replace(old, new, shares, price)),
    ]
}

proptest! {
    #[test]
    fn matches_the_slow_book(actions in prop::collection::vec(action(), 1..200)) {
        let mut fast = Book::default();
        let mut slow = SlowBook::default();
        for action in actions {
            let (got, want) = match action {
                Action::Add(order) => (fast.add(order), slow.add(order)),
                Action::Reduce(id, shares) => (fast.reduce(id, shares), slow.reduce(id, shares)),
                Action::Delete(id) => (fast.delete(id), slow.delete(id)),
                Action::Replace(old, new, shares, price) => (
                    fast.replace(old, new, shares, price),
                    slow.replace(old, new, shares, price),
                ),
            };
            prop_assert_eq!(got, want);
            for side in [Side::Buy, Side::Sell] {
                prop_assert_eq!(fast.orders(side).take(usize::from(ORDER_NUMBERS) + 1).collect::<Vec<_>>(), slow.orders(side));
                prop_assert_eq!(fast.first(side), slow.orders(side).first().copied());
                prop_assert_eq!(fast.depth(side).collect::<Vec<_>>(), slow.depth(side));
            }
            prop_assert_eq!(fast.best_bid(), slow.depth(Side::Buy).first().copied());
            prop_assert_eq!(fast.best_ask(), slow.depth(Side::Sell).first().copied());
        }
    }
}
