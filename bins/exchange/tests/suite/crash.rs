use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::process::{Command as Process, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use openbell_engine::Account;
use openbell_protocol::itch::Side;
use openbell_protocol::ouch::{Inbound, Outbound, TimeInForce};
use openbell_protocol::soup::ClientPacket;

use crate::common::{
    BINARY, Client, Exchange, FEED, Home, States, USERS, assert_nothing_made_or_lost,
    assert_same_books, cancel, decode_replies, encode, enter, next_message, rebuild, replace,
};

const ROUNDS: u64 = 6;
const ROUNDS_PER_LOG: u64 = 8;
const LONGEST_LOAD_MS: u64 = 250;
const RESENT: usize = 40;

pub(crate) struct Random(pub(crate) u64);

impl Random {
    pub(crate) fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }

    fn fork(&mut self) -> Self {
        Self(self.below(u64::MAX - 1) + 1)
    }

    fn order(&mut self, next: &mut u32) -> Inbound {
        let quantity = 1 + self.below(60) as u32;
        let price = 1_990_000 + 100 * self.below(200);
        let earlier = 1 + next.saturating_sub(self.below(12) as u32);
        match self.below(10) {
            0 => cancel(earlier, self.below(30) as u32),
            choice => {
                *next += 1;
                if choice == 1 {
                    replace(earlier.min(*next - 1), *next, quantity, price)
                } else {
                    let side = if self.below(2) == 0 {
                        Side::Buy
                    } else {
                        Side::Sell
                    };
                    let stock = if self.below(3) == 0 { "MSFT" } else { "AAPL" };
                    let lasting = if self.below(4) == 0 {
                        TimeInForce::Ioc
                    } else {
                        TimeInForce::Day
                    };
                    enter(*next, side, quantity, stock, price, lasting)
                }
            }
        }
    }
}

#[derive(Default)]
struct Trader {
    next: u32,
    sent: Vec<Inbound>,
    heard: Vec<Vec<u8>>,
}

fn collect(socket: TcpStream) -> thread::JoinHandle<Vec<Vec<u8>>> {
    thread::spawn(move || {
        let mut heard = Vec::new();
        while let Ok(message) = next_message(&socket) {
            heard.push(message);
        }
        heard
    })
}

fn send_until_cut_off(socket: TcpStream, mut random: Random, mut trader: Trader) -> Trader {
    let start = trader.sent.len().saturating_sub(RESENT);
    let again: Vec<Inbound> = trader.sent[start..].to_vec();
    let mut fresh = again.into_iter();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(20) {
        let mut bytes = Vec::new();
        for _ in 0..=random.below(8) {
            let order = fresh.next().unwrap_or_else(|| {
                let order = random.order(&mut trader.next);
                trader.sent.push(order);
                order
            });
            let mut message = Vec::new();
            order.encode(&mut message);
            bytes.extend(encode(&ClientPacket::UnsequencedData(&message)));
        }
        if (&socket).write_all(&bytes).is_err() {
            break;
        }
        thread::sleep(Duration::from_micros(random.below(1_000)));
    }
    trader
}

#[derive(Default)]
struct World {
    traders: [Trader; 3],
    feed: Vec<Vec<u8>>,
    states: States,
}

impl World {
    fn check_states(&mut self, exchange: &Exchange) {
        for (number, state) in exchange.states() {
            let before = self.states.entry(number).or_insert_with(|| state.clone());
            assert_eq!(*before, state, "message {number:?} gave another state");
        }
    }

    fn check_history(&self, orders: SocketAddr, feed: SocketAddr) {
        for (who, trader) in USERS.into_iter().zip(&self.traders) {
            let client = Client::join(orders, who, 1);
            assert_eq!(client.messages(trader.heard.len()), trader.heard, "{who:?}");
        }
        let client = Client::join(feed, FEED, 1);
        assert_eq!(client.messages(self.feed.len()), self.feed);
    }

    fn load(&mut self, home: &Home, random: &mut Random) {
        let mut exchange = home.start();
        self.check_states(&exchange);
        self.check_history(exchange.orders, exchange.feed);

        let mut readers = Vec::new();
        let mut senders = Vec::new();
        for (who, trader) in USERS.into_iter().zip(&mut self.traders) {
            let client = Client::join(exchange.orders, who, trader.heard.len() as u64 + 1);
            assert_eq!(client.sequence, trader.heard.len() as u64 + 1);
            readers.push(collect(client.socket.try_clone().unwrap()));
            let (random, trader) = (random.fork(), std::mem::take(trader));
            senders.push(thread::spawn(move || {
                send_until_cut_off(client.socket, random, trader)
            }));
        }
        let feed = Client::join(exchange.feed, FEED, self.feed.len() as u64 + 1);
        assert_eq!(feed.sequence, self.feed.len() as u64 + 1);
        let feed = collect(feed.socket);

        thread::sleep(Duration::from_micros(random.below(LONGEST_LOAD_MS * 1_000)));
        exchange.kill();

        for (trader, (sender, reader)) in self
            .traders
            .iter_mut()
            .zip(senders.into_iter().zip(readers))
        {
            *trader = sender.join().unwrap();
            trader.heard.extend(reader.join().unwrap());
        }
        self.feed.extend(feed.join().unwrap());
        self.check_states(&exchange);
    }

    fn finish(&mut self, home: &Home) -> Totals {
        let mut exchange = home.start();
        self.check_states(&exchange);
        self.check_history(exchange.orders, exchange.feed);
        let replayed = exchange.replayed;
        exchange.kill();

        let rebuilt = rebuild(&home.log(), home.day);
        assert_eq!((rebuilt.commands.len() - rebuilt.opening) as u64, replayed);
        assert_nothing_made_or_lost(&rebuilt.engine);
        assert_same_books(&rebuilt.engine, &rebuilt.feed);
        assert!(rebuilt.feed.starts_with(&self.feed));

        let exchange = home.start();
        let mut totals = Totals {
            commands: replayed,
            ..Totals::default()
        };
        for ((who, trader), id) in USERS.into_iter().zip(&self.traders).zip(1..) {
            let all = rebuilt.replies.get(&Account(id)).copied().unwrap_or(0);
            let replies = Client::join(exchange.orders, who, 1).messages(all);
            assert!(replies.starts_with(&trader.heard));
            totals.heard += trader.heard.len() as u64;
            totals.trades += check_once_each(&decode_replies(&replies));
        }
        let published = Client::join(exchange.feed, FEED, 1).messages(rebuilt.feed.len());
        assert_eq!(published, rebuilt.feed);
        totals
    }
}

fn check_once_each(replies: &[Outbound]) -> u64 {
    let mut answered = BTreeSet::new();
    let mut open = BTreeMap::new();
    let mut trades = 0;
    for reply in replies {
        match *reply {
            Outbound::Accepted { order, .. } | Outbound::Replaced { order, .. } => {
                assert!(answered.insert(order.user_ref), "executed twice: {reply:?}");
                open.insert(order.user_ref, order.quantity);
            }
            Outbound::Rejected { user_ref, .. } => {
                assert!(answered.insert(user_ref), "answered twice: {reply:?}");
            }
            Outbound::Executed {
                user_ref, quantity, ..
            } => {
                trades += 1;
                let left = open.get_mut(&user_ref).unwrap();
                *left = left
                    .checked_sub(quantity)
                    .expect("filled more than ordered");
            }
            _ => {}
        }
    }
    trades
}

#[derive(Default)]
struct Totals {
    commands: u64,
    heard: u64,
    trades: u64,
}

fn kill_during_start_up(home: &Home, random: &mut Random) {
    let mut starting = Process::new(BINARY)
        .args(home.arguments())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_micros(random.below(30_000)));
    starting.kill().unwrap();
    starting.wait().unwrap();
}

pub(crate) fn setting(name: &str) -> Option<u64> {
    std::env::var(name).ok().map(|text| text.parse().unwrap())
}

#[test]
fn killing_it_under_load_loses_no_confirmed_order() {
    let rounds = setting("OPENBELL_CRASH_ROUNDS").unwrap_or(ROUNDS);
    let seed = setting("OPENBELL_CRASH_SEED").unwrap_or_else(|| {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        since.as_nanos() as u64 | 1
    });
    println!("OPENBELL_CRASH_SEED={seed}");
    let mut random = Random(seed);
    let mut totals = Totals::default();
    let mut done = 0;
    while done < rounds {
        let home = Home::new();
        let mut world = World::default();
        kill_during_start_up(&home, &mut random);
        for _ in 0..ROUNDS_PER_LOG.min(rounds - done) {
            world.load(&home, &mut random);
            done += 1;
        }
        let log = world.finish(&home);
        totals.commands += log.commands;
        totals.heard += log.heard;
        totals.trades += log.trades;
    }
    println!(
        "{done} kills under load, {} commands logged, {} replies heard, {} fills",
        totals.commands, totals.heard, totals.trades
    );
    assert!(
        totals.heard > 20 * done,
        "the load was too light to mean much"
    );
    assert!(totals.trades > 0);
}
