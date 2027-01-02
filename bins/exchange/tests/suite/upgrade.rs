use std::path::{Path, PathBuf};

use openbell_engine::{Command, RULES_VERSION};
use openbell_protocol::itch::Side;
use openbell_protocol::ouch::{Inbound, TimeInForce};
use openbell_sequencer::{Header, Log};

use crate::common::{
    Client, DOOR, Home, USERS, WEB, assert_same_books, enter, login, rebuild, replace,
};
use crate::failures::{Switch, serve};
use crate::version_one::one_log;

const PERSON: u32 = 1_000;
const PRICE: u64 = 2_000_000;

fn traded() -> Home {
    let home = Home::with_config(DOOR);
    let mut exchange = home.start();
    let door = Client::join(exchange.door, WEB, 1);
    door.join_person(PERSON, 10_000_000_000);
    door.told();
    let asha = Client::join(exchange.orders, USERS[0], 1);
    let sell = |user_ref, shares| {
        enter(
            user_ref,
            Side::Sell,
            shares,
            "MSFT",
            PRICE,
            TimeInForce::Day,
        )
    };
    asha.send(&sell(1, 40));
    asha.replies(1);
    let buy: Inbound = enter(1, Side::Buy, 10, "MSFT", PRICE, TimeInForce::Day);
    door.order_for(PERSON, &buy);
    door.messages(2);
    asha.replies(1);
    asha.send(&replace(1, 2, 25, PRICE + 100));
    asha.replies(1);
    exchange.kill();
    home
}

struct VersionOne {
    folder: PathBuf,
    bytes: Vec<u8>,
    commands: usize,
}

fn as_version_one(home: &Home) -> VersionOne {
    let header = Header {
        trading_day: home.day.number(),
        rules_version: RULES_VERSION,
    };
    let log = Log::open(&home.log(), header).unwrap();
    let mut opening = log.opening();
    let mut first = Vec::new();
    while let Some(entry) = opening.next_entry().unwrap() {
        first.push((entry.time, entry.bytes.to_vec()));
    }
    let mut batches = vec![first];
    let mut sent = log.batches_from(log.previous().number + 1).unwrap();
    while let Some(batch) = sent.next_batch().unwrap() {
        batches.push(
            batch
                .entries()
                .map(|entry| (entry.time, entry.bytes.to_vec()))
                .collect(),
        );
    }
    let folder = home.folder.path().join("version-one");
    std::fs::create_dir(&folder).unwrap();
    let bytes = one_log(home.day.number(), RULES_VERSION, &batches);
    std::fs::write(folder.join(home.log().file_name().unwrap()), &bytes).unwrap();
    VersionOne {
        folder,
        bytes,
        commands: batches.iter().map(Vec::len).sum(),
    }
}

fn kept(folder: &Path, home: &Home) -> Vec<u8> {
    std::fs::read(folder.join(format!("{}.log.v1", home.day))).unwrap()
}

struct Streams {
    replies: Vec<Vec<u8>>,
    feed: Vec<Vec<u8>>,
    door: Vec<Vec<u8>>,
}

fn everything(client: Client) -> Vec<Vec<u8>> {
    let mut all = Vec::new();
    client
        .socket
        .set_read_timeout(Some(std::time::Duration::from_millis(300)))
        .unwrap();
    while let Ok(message) = crate::common::next_message(&client.socket) {
        all.push(message);
    }
    all
}

fn streams(home: &Home, logs: &Path, time: u64) -> Streams {
    let server = serve(home, logs, &Switch::default(), Box::new(move || time));
    let replies = USERS
        .into_iter()
        .flat_map(|who| everything(login(server.orders, who, b"", 1).unwrap()))
        .collect();
    let feed = everything(Client::join(server.feed, crate::common::FEED, 1));
    let door = everything(Client::join(server.door.unwrap(), WEB, 1));
    Streams {
        replies,
        feed,
        door,
    }
}

fn assert_same_streams(home: &Home, old: &Path, time: u64) -> usize {
    let expected = streams(home, &home.logs(), time);
    let found = streams(home, old, time);
    assert!(!expected.feed.is_empty() && !expected.door.is_empty());
    assert_eq!(found.replies, expected.replies);
    assert_eq!(found.feed, expected.feed);
    assert_eq!(found.door, expected.door);
    expected.replies.len()
}

#[test]
fn a_version_one_log_gives_the_same_replies_feed_and_door_stream() {
    let home = traded();
    let old = as_version_one(&home);
    assert!(assert_same_streams(&home, &old.folder, home.at("130000")) > 0);
    assert_eq!(kept(&old.folder, &home), old.bytes);
}

#[test]
fn a_version_one_log_from_an_earlier_day_carries_everyone_into_the_new_day() {
    let home = traded();
    let old = as_version_one(&home);
    let next_day = home.at("120000") + 86_400_000_000_000;
    assert_same_streams(&home, &old.folder, next_day);
    assert_eq!(kept(&old.folder, &home), old.bytes);
    let after = format!("{}.log", openbell_exchange::Day::of(next_day));
    let header = Header {
        trading_day: openbell_exchange::Day::of(next_day).number(),
        rules_version: RULES_VERSION,
    };
    let copy = home.folder.path().join("new-day");
    std::fs::copy(old.folder.join(after), &copy).unwrap();
    let new = Log::open(&copy, header).unwrap();
    assert_eq!(new.previous().number, old.commands as u64 + 1);
}

#[test]
fn a_version_one_log_is_traded_on_and_replayed_again() {
    let home = traded();
    let old = as_version_one(&home);
    let log = old.folder.join(home.log().file_name().unwrap());
    std::fs::copy(log, home.log()).unwrap();

    let mut exchange = home.start();
    assert_eq!(exchange.replayed, old.commands as u64);
    let asha = Client::join(exchange.orders, USERS[0], 1);
    let heard = asha.messages(3);
    asha.send(&replace(1, 2, 25, PRICE + 100));
    asha.send(&enter(3, Side::Buy, 5, "AAPL", PRICE, TimeInForce::Day));
    let next = asha.messages(1);
    let state = exchange.replayed;
    exchange.kill();

    let mut exchange = home.start();
    assert_eq!(exchange.replayed, state + 2);
    let asha = Client::join(exchange.orders, USERS[0], 1);
    assert_eq!(asha.messages(4), [heard, next].concat());
    exchange.kill();
    let rebuilt = rebuild(&home.log(), home.day);
    assert_eq!(rebuilt.opening, 0);
    assert_same_books(&rebuilt.engine, &rebuilt.feed);
}

#[test]
fn a_version_one_log_that_lost_its_opening_is_given_the_setup_again() {
    let home = Home::new();
    std::fs::write(home.log(), one_log(home.day.number(), RULES_VERSION, &[])).unwrap();
    drop(home.start());
    let commands = rebuild(&home.log(), home.day).commands;
    assert_eq!(commands.last(), Some(&Command::OpenMarket));
}

#[test]
fn a_log_written_by_version_0_3_0_replays_to_the_state_it_had_then() {
    let home = Home::new();
    std::fs::write(home.log(), include_bytes!("../fixtures/v0.3.0.log")).unwrap();

    let exchange = home.start();

    assert_eq!(exchange.replayed, 300);
    assert_eq!(exchange.state, "fbdf06884a5b9a0b");
}
