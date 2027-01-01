#[path = "../../../crates/book/benches/common/random.rs"]
mod random;

use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, Criterion, SamplingMode, Throughput, criterion_group, criterion_main};
use openbell_book::{Book, Order};
use openbell_protocol::frame::FrameReader;
use openbell_protocol::itch::{self, Body, Message, Price, Side};
use openbell_replay::Market;
use random::Random;

const SEED: u64 = 7;
const STOCKS: usize = 1_600;
const BUSY_STOCKS: usize = 100;
const BUSY_PERCENT: usize = 85;
const ADDS: usize = 70_132;
const DELETES: usize = 60_048;
const CANCELS: usize = 13_198;
const REPLACES: usize = 6_037;
const EXECUTIONS: usize = 186;
const MESSAGES: usize = ADDS + DELETES + CANCELS + REPLACES + EXECUTIONS;

#[derive(Clone, Copy)]
struct Live {
    locate: u16,
    id: u64,
    side: Side,
    shares: u32,
}

struct Generator {
    random: Random,
    books: Vec<Book>,
    live: Vec<Live>,
    bytes: Vec<u8>,
    sent: u64,
    next_id: u64,
}

impl Generator {
    fn send(&mut self, kind: u8, locate: u16, fields: &[&[u8]]) {
        self.sent += 1;
        let length = 11 + fields.iter().map(|field| field.len()).sum::<usize>();
        self.bytes.extend((length as u16).to_be_bytes());
        self.bytes.push(kind);
        self.bytes.extend(locate.to_be_bytes());
        self.bytes.extend([0; 2]);
        self.bytes.extend(&self.sent.to_be_bytes()[2..]);
        for field in fields {
            self.bytes.extend(*field);
        }
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn price(&mut self, locate: u16, side: Side) -> Price {
        let middle = 100_000 + u32::from(locate) * 1_000;
        let distance = (self.random.below(20) as u32 + 1) * 100;
        match side {
            Side::Buy => Price(middle - distance),
            Side::Sell => Price(middle + distance),
        }
    }

    fn lots(&mut self) -> u32 {
        (self.random.below(10) as u32 + 1) * 100
    }

    fn add(&mut self) {
        let among = if self.random.below(100) < BUSY_PERCENT {
            BUSY_STOCKS
        } else {
            STOCKS
        };
        let locate = self.random.below(among) as u16;
        let side = if self.random.below(2) == 0 {
            Side::Buy
        } else {
            Side::Sell
        };
        let order = Order {
            id: self.new_id(),
            side,
            price: self.price(locate, side),
            shares: self.lots(),
        };
        self.books[usize::from(locate)].add(order).unwrap();
        self.live.push(Live {
            locate,
            id: order.id,
            side,
            shares: order.shares,
        });
        let letter = match side {
            Side::Buy => b"B",
            Side::Sell => b"S",
        };
        self.send(
            b'A',
            locate,
            &[
                &order.id.to_be_bytes(),
                letter,
                &order.shares.to_be_bytes(),
                b"OPENBELL",
                &order.price.0.to_be_bytes(),
            ],
        );
    }

    fn pick(&mut self) -> usize {
        self.random.below(self.live.len())
    }

    fn delete(&mut self) {
        let at = self.pick();
        let Live { locate, id, .. } = self.live.swap_remove(at);
        self.books[usize::from(locate)].delete(id).unwrap();
        self.send(b'D', locate, &[&id.to_be_bytes()]);
    }

    fn reduce(&mut self, at: usize, shares: u32) {
        let Live { locate, id, .. } = self.live[at];
        self.books[usize::from(locate)].reduce(id, shares).unwrap();
        self.live[at].shares -= shares;
        if self.live[at].shares == 0 {
            self.live.swap_remove(at);
        }
    }

    fn cancel(&mut self) {
        let mut at = self.pick();
        while self.live[at].shares < 2 {
            at = self.pick();
        }
        let Live {
            locate,
            id,
            shares: held,
            ..
        } = self.live[at];
        let shares = self.random.below(held as usize - 1) as u32 + 1;
        self.reduce(at, shares);
        self.send(b'X', locate, &[&id.to_be_bytes(), &shares.to_be_bytes()]);
    }

    fn execute(&mut self) {
        let at = self.pick();
        let Live { locate, side, .. } = self.live[at];
        let first = self.books[usize::from(locate)].first(side).unwrap();
        let at = self
            .live
            .iter()
            .position(|live| live.id == first.id)
            .unwrap();
        let shares = if self.random.below(2) == 0 {
            first.shares
        } else {
            first.shares.div_ceil(2)
        };
        self.reduce(at, shares);
        let match_number = self.sent;
        self.send(
            b'E',
            locate,
            &[
                &first.id.to_be_bytes(),
                &shares.to_be_bytes(),
                &match_number.to_be_bytes(),
            ],
        );
    }

    fn replace(&mut self) {
        let at = self.pick();
        let Live {
            locate,
            id: old,
            side,
            ..
        } = self.live[at];
        let new = self.new_id();
        let shares = self.lots();
        let price = self.price(locate, side);
        self.books[usize::from(locate)]
            .replace(old, new, shares, price)
            .unwrap();
        self.live[at] = Live {
            locate,
            id: new,
            side,
            shares,
        };
        self.send(
            b'U',
            locate,
            &[
                &old.to_be_bytes(),
                &new.to_be_bytes(),
                &shares.to_be_bytes(),
                &price.0.to_be_bytes(),
            ],
        );
    }
}

fn generate() -> Vec<u8> {
    let mut generator = Generator {
        random: Random(SEED),
        books: empty_books(),
        live: Vec::new(),
        bytes: Vec::new(),
        sent: 0,
        next_id: 0,
    };
    let actions = [
        Generator::add,
        Generator::delete,
        Generator::cancel,
        Generator::replace,
        Generator::execute,
    ];
    let mut left = [ADDS, DELETES, CANCELS, REPLACES, EXECUTIONS];
    for remaining in (1..=MESSAGES).rev() {
        let mut draw = generator.random.below(remaining);
        let mut kind = 0;
        while draw >= left[kind] {
            draw -= left[kind];
            kind += 1;
        }
        if generator.live.is_empty() {
            kind = 0;
        }
        left[kind] -= 1;
        actions[kind](&mut generator);
    }
    generator.bytes
}

fn frames(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut reader = FrameReader::new(bytes);
    let mut frames = Vec::new();
    while let Some(frame) = reader.next_frame().unwrap() {
        frames.push(frame.to_vec());
    }
    frames
}

fn empty_books() -> Vec<Book> {
    (0..STOCKS).map(|_| Book::default()).collect()
}

fn apply(books: &mut [Book], message: &Message) {
    let book = &mut books[usize::from(message.locate)];
    match message.body {
        Body::AddOrder {
            order,
            side,
            shares,
            price,
            ..
        } => book.add(Order {
            id: order,
            side,
            price,
            shares,
        }),
        Body::OrderExecuted { order, shares, .. } | Body::OrderCancelled { order, shares } => {
            book.reduce(order, shares)
        }
        Body::OrderDeleted { order } => book.delete(order),
        Body::OrderReplaced {
            old,
            new,
            shares,
            price,
        } => book.replace(old, new, shares, price),
        _ => unreachable!("the generator only sends book changes"),
    }
    .unwrap();
}

fn check(messages: &[Message]) {
    let mut market = Market::default();
    for message in messages {
        market.apply(message);
    }
    let stats = market.stats();
    assert!(stats.refused.is_empty());
    assert_eq!(stats.changes, MESSAGES as u64);
    assert_eq!(stats.executions, EXECUTIONS as u64);
    assert_eq!(stats.out_of_turn.count, 0);
    assert_eq!(stats.locked.count + stats.crossed.count, 0);
}

fn mix(criterion: &mut Criterion) {
    let bytes = generate();
    assert_eq!(bytes, generate());
    let frames = frames(&bytes);
    let messages: Vec<Message> = frames
        .iter()
        .map(|frame| itch::parse(frame).unwrap())
        .collect();
    assert_eq!(messages.len(), MESSAGES);
    check(&messages);

    let mut group = criterion.benchmark_group("mix");
    group.sampling_mode(SamplingMode::Flat);
    group.throughput(Throughput::Elements(MESSAGES as u64));
    group.bench_function("parse", |bencher| {
        bencher.iter(|| {
            for frame in &frames {
                black_box(itch::parse(black_box(frame)).unwrap());
            }
        });
    });
    group.bench_function("book", |bencher| {
        bencher.iter_batched_ref(
            empty_books,
            |books| {
                for message in &messages {
                    apply(books, black_box(message));
                }
            },
            BatchSize::LargeInput,
        );
    });
    group.bench_function("market", |bencher| {
        bencher.iter_batched_ref(
            Market::default,
            |market| {
                for message in &messages {
                    market.apply(black_box(message));
                }
            },
            BatchSize::LargeInput,
        );
    });
    group.bench_function("frames_parse_market", |bencher| {
        bencher.iter_batched_ref(
            Market::default,
            |market| {
                let mut reader = FrameReader::new(black_box(bytes.as_slice()));
                while let Some(frame) = reader.next_frame().unwrap() {
                    market.apply(&itch::parse(frame).unwrap());
                }
            },
            BatchSize::LargeInput,
        );
    });
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(30)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(2));
    targets = mix
}
criterion_main!(benches);
