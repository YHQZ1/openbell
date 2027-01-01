#[path = "common/random.rs"]
mod random;

use std::collections::VecDeque;
use std::hint::black_box;
use std::time::{Duration, Instant};

use criterion::{Bencher, Criterion, criterion_group, criterion_main};
use openbell_book::{Book, Order};
use openbell_protocol::itch::{Price, Side};
use random::Random;

const BATCH: usize = 64;
const MIDDLE: u32 = 10_000_000;
const SPACING: u32 = 200;
const QUEUE_PRICE: Price = Price(MIDDLE - 100);
const SHARES: u32 = 1_000_000_000;

#[derive(Clone, Copy)]
struct Size {
    name: &'static str,
    levels: usize,
    orders_per_level: usize,
    queue: usize,
}

const SIZES: [Size; 2] = [
    Size {
        name: "small",
        levels: 100,
        orders_per_level: 10,
        queue: 1_000,
    },
    Size {
        name: "large",
        levels: 10_000,
        orders_per_level: 20,
        queue: 100_000,
    },
];

#[derive(Clone, Copy)]
enum From {
    Front,
    Middle,
    Back,
}

struct Fixture {
    book: Book,
    levels: usize,
    resting: Vec<Order>,
    ahead: VecDeque<u64>,
    behind: VecDeque<u64>,
    next_id: u64,
    random: Random,
}

fn price(side: Side, level: usize) -> Price {
    let distance = (level as u32 + 1) * SPACING;
    match side {
        Side::Buy => Price(MIDDLE - distance),
        Side::Sell => Price(MIDDLE + distance),
    }
}

fn side(number: usize) -> Side {
    if number.is_multiple_of(2) {
        Side::Buy
    } else {
        Side::Sell
    }
}

fn queued(id: u64) -> Order {
    Order {
        id,
        side: Side::Buy,
        price: QUEUE_PRICE,
        shares: SHARES,
    }
}

fn timed(action: impl FnOnce()) -> Duration {
    let start = Instant::now();
    action();
    start.elapsed()
}

fn batched(bencher: &mut Bencher, mut round: impl FnMut() -> Duration) {
    bencher.iter_custom(|iterations| {
        let rounds = iterations.div_ceil(BATCH as u64);
        let total: Duration = (0..rounds).map(|_| round()).sum();
        total.mul_f64(iterations as f64 / (rounds * BATCH as u64) as f64)
    });
}

impl Fixture {
    fn new(size: Size) -> Self {
        let mut fixture = Self {
            book: Book::default(),
            levels: size.levels,
            resting: Vec::new(),
            ahead: VecDeque::new(),
            behind: VecDeque::new(),
            next_id: 0,
            random: Random(1),
        };
        for _ in 0..size.orders_per_level {
            for number in 0..size.levels * 2 {
                let order = fixture.new_order(side(number), price(side(number), number / 2));
                fixture.book.add(order).unwrap();
                fixture.resting.push(order);
            }
        }
        for position in 0..size.queue {
            let order = queued(fixture.new_id());
            fixture.book.add(order).unwrap();
            if position < size.queue / 2 {
                fixture.ahead.push_back(order.id);
            } else {
                fixture.behind.push_back(order.id);
            }
        }
        fixture
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn new_order(&mut self, side: Side, price: Price) -> Order {
        Order {
            id: self.new_id(),
            side,
            price,
            shares: SHARES,
        }
    }

    fn spread(&mut self, count: usize) -> impl Iterator<Item = usize> + use<> {
        let start = self.random.below(count);
        let stride = (count / BATCH) | 1;
        (0..BATCH).map(move |step| (start + step * stride) % count)
    }

    fn add_and_undo(&mut self, orders: &[Order]) -> Duration {
        let elapsed = timed(|| {
            for &order in orders {
                self.book.add(black_box(order)).unwrap();
            }
        });
        for order in orders {
            self.book.delete(order.id).unwrap();
        }
        elapsed
    }

    fn add_at_existing_price(&mut self) -> Duration {
        let orders: Vec<Order> = (0..BATCH)
            .map(|_| {
                let number = self.random.below(self.levels * 2);
                self.new_order(side(number), price(side(number), number / 2))
            })
            .collect();
        self.add_and_undo(&orders)
    }

    fn add_at_new_price(&mut self) -> Duration {
        let orders: Vec<Order> = self
            .spread(self.levels * 2)
            .map(|number| {
                let Price(existing) = price(side(number), number / 2);
                self.new_order(side(number), Price(existing + SPACING / 2))
            })
            .collect();
        self.add_and_undo(&orders)
    }

    fn delete_from_queue(&mut self, from: From) -> Duration {
        let targets: Vec<u64> = match from {
            From::Front => self.ahead.range(..BATCH).copied().collect(),
            From::Middle => self.behind.range(..BATCH).copied().collect(),
            From::Back => self.behind.iter().rev().take(BATCH).copied().collect(),
        };
        let elapsed = timed(|| {
            for &id in &targets {
                self.book.delete(black_box(id)).unwrap();
            }
        });
        match from {
            From::Front => {
                for &id in &targets {
                    self.book.add(queued(id)).unwrap();
                }
                self.ahead.drain(..BATCH);
                self.behind.extend(targets);
                self.ahead.extend(self.behind.drain(..BATCH));
            }
            From::Middle => {
                for &id in &targets {
                    self.book.add(queued(id)).unwrap();
                }
                self.behind.drain(..BATCH);
                self.behind.extend(targets);
            }
            From::Back => {
                for &id in targets.iter().rev() {
                    self.book.add(queued(id)).unwrap();
                }
            }
        }
        elapsed
    }

    fn reduce(&mut self) -> Duration {
        let targets: Vec<u64> = (0..BATCH)
            .map(|_| self.resting[self.random.below(self.resting.len())].id)
            .collect();
        timed(|| {
            for &id in &targets {
                self.book.reduce(black_box(id), 1).unwrap();
            }
        })
    }

    fn replace(&mut self) -> Duration {
        let changes: Vec<(usize, Order)> = self
            .spread(self.resting.len())
            .map(|index| {
                let side = self.resting[index].side;
                let level = self.random.below(self.levels);
                (index, self.new_order(side, price(side, level)))
            })
            .collect();
        let elapsed = timed(|| {
            for &(index, new) in &changes {
                let old = self.resting[index].id;
                self.book
                    .replace(black_box(old), new.id, new.shares, new.price)
                    .unwrap();
            }
        });
        for (index, new) in changes {
            self.resting[index] = new;
        }
        elapsed
    }
}

fn book(criterion: &mut Criterion) {
    for size in SIZES {
        let mut fixture = Fixture::new(size);
        let mut group = criterion.benchmark_group(format!("book/{}", size.name));
        group.bench_function("add_at_existing_price", |bencher| {
            batched(bencher, || fixture.add_at_existing_price());
        });
        group.bench_function("add_at_new_price", |bencher| {
            batched(bencher, || fixture.add_at_new_price());
        });
        for (name, from) in [
            ("delete_from_front", From::Front),
            ("delete_from_middle", From::Middle),
            ("delete_from_back", From::Back),
        ] {
            group.bench_function(name, |bencher| {
                batched(bencher, || fixture.delete_from_queue(from));
            });
        }
        group.bench_function("reduce", |bencher| {
            batched(bencher, || fixture.reduce());
        });
        group.bench_function("replace", |bencher| {
            batched(bencher, || fixture.replace());
        });
        group.bench_function("best_bid_and_ask", |bencher| {
            bencher.iter(|| {
                let book = black_box(&fixture.book);
                (book.best_bid(), book.best_ask())
            });
        });
        group.finish();
    }
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(30)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(1));
    targets = book
}
criterion_main!(benches);
