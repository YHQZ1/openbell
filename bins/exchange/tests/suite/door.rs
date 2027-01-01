use std::io::Write;
use std::net::Ipv4Addr;
use std::thread;
use std::time::{Duration, Instant};

use openbell_engine::{Account, Command};
use openbell_exchange::{Config, ConfigError};
use openbell_protocol::door::Request;
use openbell_protocol::itch::Side;
use openbell_protocol::ouch::{Inbound, Outbound, RejectReason, TimeInForce};
use openbell_protocol::soup::{ClientPacket, RejectCode, ServerPacket};

use crate::common::{
    Client, DOOR, Exchange, FEED, Home, PATIENCE, Told, USERS, WEB, config_text, connect, encode,
    enter, is_closed, login, read_packet, rebuild,
};

const CASH: u64 = 1_000_000_000;
const ALICE: u32 = 1_000;
const BOB: u32 = 999_999;

fn home() -> Home {
    Home::with_config(DOOR)
}

fn open(exchange: &Exchange) -> Client {
    Client::join(exchange.door, WEB, 1)
}

fn bid(user_ref: u32) -> Inbound {
    enter(user_ref, Side::Buy, 10, "AAPL", 1_000_000, TimeInForce::Day)
}

fn accepted(reply: &Outbound) -> u32 {
    match reply {
        Outbound::Accepted { order, .. } => order.user_ref,
        other => panic!("{other:?}"),
    }
}

fn accepted_for(told: &Told) -> (u32, u32) {
    match told {
        Told::Order(account, reply) => (*account, accepted(reply)),
        other => panic!("{other:?}"),
    }
}

fn bot(exchange: &Exchange, account: u32, key: &str) -> Result<Client, RejectCode> {
    login(exchange.orders, (&account.to_string(), key), b"", 1)
}

fn hung_up_without_an_answer(exchange: &Exchange, account: &str, key: &str) -> bool {
    let mut socket = connect(exchange.orders);
    socket
        .write_all(&encode(&ClientPacket::LoginRequest {
            username: account.as_bytes(),
            password: key.as_bytes(),
            session: b"",
            sequence: 1,
        }))
        .unwrap();
    read_packet(&socket).is_err()
}

fn joined_with_keys(exchange: &Exchange) -> Client {
    let door = open(exchange);
    door.join_person(ALICE, CASH);
    door.join_person(BOB, CASH);
    assert_eq!(door.told(), Told::Joined(ALICE, CASH));
    assert_eq!(door.told(), Told::Joined(BOB, CASH));
    door.give_key(ALICE, "alicekey");
    door.give_key(BOB, "bobkey");
    door.ask(&Request::KeysReady);
    door
}

fn settled(door: &Client) {
    door.join_person(5_000, 1);
    loop {
        if door.told() == Told::Joined(5_000, 1) {
            break;
        }
    }
}

#[test]
fn an_account_is_opened_once_with_its_cash() {
    let home = home();
    let mut exchange = home.start();
    let door = open(&exchange);
    door.join_person(ALICE, CASH);
    door.join_person(ALICE, CASH);
    door.join_person(ALICE, 7);
    door.join_person(BOB, u64::MAX);
    door.join_person(BOB, 0);
    let heard: Vec<Told> = (0..5).map(|_| door.told()).collect();
    assert_eq!(
        heard,
        [
            Told::Joined(ALICE, CASH),
            Told::JoinRefused(ALICE),
            Told::JoinRefused(ALICE),
            Told::JoinRefused(BOB),
            Told::Joined(BOB, 0),
        ]
    );
    exchange.kill();

    let exchange = home.start();
    let door = open(&exchange);
    let again: Vec<Told> = (0..5).map(|_| door.told()).collect();
    assert_eq!(again, heard);
    door.join_person(ALICE, CASH);
    assert_eq!(door.told(), Told::JoinRefused(ALICE));
}

#[test]
fn a_bots_replies_go_to_the_bot_and_to_the_door() {
    let home = home();
    let exchange = home.start();
    let door = joined_with_keys(&exchange);
    settled(&door);
    let alice = bot(&exchange, ALICE, "alicekey").unwrap();
    assert_eq!(alice.sequence, 1);

    alice.send(&bid(1));
    assert_eq!(accepted(&alice.replies(1)[0]), 1);
    assert_eq!(accepted_for(&door.told()), (ALICE, 1));

    door.order_for(ALICE, &bid(2));
    assert_eq!(accepted(&alice.replies(1)[0]), 2);
    assert_eq!(accepted_for(&door.told()), (ALICE, 2));

    door.order_for(BOB, &bid(1));
    assert_eq!(accepted_for(&door.told()), (BOB, 1));
    alice.hears_nothing_for(Duration::from_millis(100));
    let bob = bot(&exchange, BOB, "bobkey").unwrap();
    assert_eq!(accepted(&bob.replies(1)[0]), 1);

    let asha = Client::join(exchange.orders, USERS[0], 1);
    asha.send(&bid(1));
    asha.replies(1);
    door.order_for(2_000, &bid(1));
    assert!(matches!(
        door.told(),
        Told::Order(
            2_000,
            Outbound::Rejected {
                user_ref: 1,
                reason: RejectReason::Other,
                ..
            }
        )
    ));
}

#[test]
fn until_the_list_is_complete_a_bot_is_hung_up_on_and_not_rejected() {
    let home = home();
    let exchange = home.start();
    assert!(hung_up_without_an_answer(&exchange, "1000", "alicekey"));
    let door = open(&exchange);
    door.join_person(ALICE, CASH);
    door.told();
    door.give_key(ALICE, "alicekey");
    settled(&door);
    assert!(hung_up_without_an_answer(&exchange, "1000", "alicekey"));
    assert!(hung_up_without_an_answer(&exchange, "1000", "wrong"));
    assert!(login(exchange.orders, USERS[0], b"", 1).is_ok());
    assert_eq!(
        login(exchange.orders, ("asha", "wrong"), b"", 1).unwrap_err(),
        RejectCode::NotAuthorized
    );

    door.ask(&Request::KeysReady);
    door.join_person(5_001, 1);
    door.told();
    assert!(bot(&exchange, ALICE, "alicekey").is_ok());
    assert!(bot(&exchange, ALICE, "ALICEKEY").is_ok());
    for (account, key) in [
        ("1000", "alicekez"),
        ("1000", ""),
        ("1001", "alicekey"),
        ("01000", "alicekey"),
        ("999", "alicekey"),
    ] {
        assert_eq!(
            login(exchange.orders, (account, key), b"", 1).unwrap_err(),
            RejectCode::NotAuthorized,
            "{account} {key}"
        );
    }
}

#[test]
fn a_key_that_is_taken_away_or_replaced_disconnects_its_bot_and_its_orders_stay() {
    let home = home();
    let exchange = home.start();
    let door = joined_with_keys(&exchange);
    settled(&door);
    let alice = bot(&exchange, ALICE, "alicekey").unwrap();
    let bob = bot(&exchange, BOB, "bobkey").unwrap();
    alice.send(&bid(1));
    alice.replies(1);

    door.give_key(ALICE, "alicekey");
    alice.hears_nothing_for(Duration::from_millis(300));
    alice.send(&bid(2));
    alice.replies(1);

    door.give_key(ALICE, "newkey");
    assert!(is_closed(&alice.socket));
    assert_eq!(
        bot(&exchange, ALICE, "alicekey").unwrap_err(),
        RejectCode::NotAuthorized
    );
    bob.hears_nothing_for(Duration::from_millis(100));
    let alice = bot(&exchange, ALICE, "newkey").unwrap();
    let kept: Vec<u32> = alice.replies(2).iter().map(accepted).collect();
    assert_eq!(kept, [1, 2]);

    door.ask(&Request::KeyOff { account: ALICE });
    assert!(is_closed(&alice.socket));
    assert_eq!(
        bot(&exchange, ALICE, "newkey").unwrap_err(),
        RejectCode::NotAuthorized
    );
    bob.hears_nothing_for(Duration::from_millis(100));

    door.give_key(ALICE, "third");
    door.order_for(ALICE, &bid(3));
    loop {
        if let Told::Order(ALICE, reply) = door.told()
            && matches!(&reply, Outbound::Accepted { order, .. } if order.user_ref == 3)
        {
            break;
        }
    }
    let alice = bot(&exchange, ALICE, "third").unwrap();
    let replies = alice.replies(3);
    assert_eq!(replies.iter().map(accepted).collect::<Vec<_>>(), [1, 2, 3]);
    alice.hears_nothing_for(Duration::from_millis(100));
}

#[test]
fn keys_stay_valid_without_the_service_until_the_next_complete_list() {
    let home = home();
    let exchange = home.start();
    let door = joined_with_keys(&exchange);
    settled(&door);
    drop(door);
    thread::sleep(Duration::from_millis(200));
    let alice = bot(&exchange, ALICE, "alicekey").unwrap();
    let bob = bot(&exchange, BOB, "bobkey").unwrap();

    let door = open(&exchange);
    door.give_key(ALICE, "halfway");
    drop(door);
    thread::sleep(Duration::from_millis(200));
    alice.hears_nothing_for(Duration::from_millis(100));
    assert!(bot(&exchange, ALICE, "alicekey").is_ok());
    assert!(bot(&exchange, ALICE, "halfway").is_err());

    let door = open(&exchange);
    door.ask(&Request::KeysReady);
    assert!(is_closed(&alice.socket));
    assert!(is_closed(&bob.socket));
    assert!(bot(&exchange, ALICE, "alicekey").is_err());
    assert!(bot(&exchange, BOB, "bobkey").is_err());
    drop(door);
    thread::sleep(Duration::from_millis(200));

    let door = open(&exchange);
    door.give_key(ALICE, "alicekey");
    door.give_key(BOB, "bobkey");
    door.ask(&Request::KeysReady);
    door.join_person(5_001, 1);
    while door.told() != Told::Joined(5_001, 1) {}
    let alice = bot(&exchange, ALICE, "alicekey").unwrap();
    let bob = bot(&exchange, BOB, "bobkey").unwrap();
    drop(door);
    thread::sleep(Duration::from_millis(200));

    let door = open(&exchange);
    door.give_key(ALICE, "alicekey");
    door.give_key(BOB, "changed");
    assert!(bot(&exchange, ALICE, "alicekey").is_ok());
    assert!(bot(&exchange, BOB, "changed").is_err());
    bob.hears_nothing_for(Duration::from_millis(200));
    door.ask(&Request::KeysReady);
    assert!(is_closed(&bob.socket));
    alice.hears_nothing_for(Duration::from_millis(200));
    assert!(bot(&exchange, BOB, "changed").is_ok());
}

#[test]
fn a_key_taken_away_in_the_middle_of_a_list_is_not_brought_back_by_it() {
    let home = home();
    let exchange = home.start();
    let door = joined_with_keys(&exchange);
    drop(door);
    thread::sleep(Duration::from_millis(200));
    let door = open(&exchange);
    door.give_key(ALICE, "alicekey");
    door.ask(&Request::KeyOff { account: ALICE });
    door.join_person(5_001, 1);
    while door.told() != Told::Joined(5_001, 1) {}
    assert!(bot(&exchange, ALICE, "alicekey").is_err());
    door.ask(&Request::KeysReady);
    door.join_person(5_002, 1);
    door.told();
    assert!(bot(&exchange, ALICE, "alicekey").is_err());
}

#[test]
fn the_door_takes_one_connection_and_only_its_own_login() {
    let home = home();
    let exchange = home.start();
    for who in [USERS[0], FEED, ("web", "wrong"), ("1000", "fake-web")] {
        assert_eq!(
            login(exchange.door, who, b"", 1).unwrap_err(),
            RejectCode::NotAuthorized,
            "{who:?}"
        );
    }
    for address in [exchange.orders, exchange.feed] {
        assert_eq!(
            login(address, WEB, b"", 1).unwrap_err(),
            RejectCode::NotAuthorized
        );
    }
    let door = open(&exchange);
    assert_eq!(
        login(exchange.door, WEB, b"", 1).unwrap_err(),
        RejectCode::SessionNotAvailable
    );
    door.join_person(ALICE, CASH);
    assert_eq!(door.told(), Told::Joined(ALICE, CASH));
    drop(door);
    let started = Instant::now();
    while login(exchange.door, WEB, b"", 1).is_err() {
        assert!(started.elapsed() < PATIENCE);
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(exchange.door.ip(), Ipv4Addr::LOCALHOST);
}

#[test]
fn without_a_door_in_the_config_there_is_none() {
    let home = Home::new();
    let exchange = home.start();
    assert_eq!(exchange.door.port(), 0);
    assert_eq!(
        login(exchange.orders, ("1000", "anything"), b"", 1).unwrap_err(),
        RejectCode::NotAuthorized
    );
}

#[test]
fn a_request_the_door_may_not_make_closes_it_and_changes_nothing() {
    let home = home();
    let mut exchange = home.start();
    let mut order = Vec::new();
    bid(1).encode(&mut order);
    let mut requests = Vec::new();
    for account in [0, 1, 999, 1_000_000, u32::MAX] {
        requests.extend([
            Request::Join { account, cash: 5 },
            Request::Order {
                account,
                message: &order,
            },
            Request::Key {
                account,
                hash: [1; 32],
            },
            Request::KeyOff { account },
        ]);
    }
    requests.push(Request::Order {
        account: ALICE,
        message: b"not an order",
    });
    let messages = requests
        .iter()
        .map(|request| {
            let mut message = Vec::new();
            request.encode(&mut message);
            message
        })
        .chain([b"?".to_vec(), b"J".to_vec()]);
    for message in messages {
        let started = Instant::now();
        let door = loop {
            match login(exchange.door, WEB, b"", 1) {
                Ok(door) => break door,
                Err(code) => assert!(started.elapsed() < PATIENCE, "{code:?}"),
            }
            thread::sleep(Duration::from_millis(5));
        };
        door.send_bytes(&message);
        door.join_person(ALICE, CASH);
        assert!(is_closed(&door.socket), "{message:?}");
    }
    let replayed = exchange.replayed;
    exchange.kill();
    let rebuilt = rebuild(&home.log(), home.day);
    assert_eq!((rebuilt.commands.len() - rebuilt.opening) as u64, replayed);
    assert!(!rebuilt.commands.contains(&Command::Join {
        account: Account(ALICE),
        amount: CASH,
    }));
}

#[test]
fn the_door_can_be_joined_in_the_middle_of_its_stream() {
    let home = home();
    let exchange = home.start();
    let door = open(&exchange);
    for account in 1_000..1_020 {
        door.join_person(account, u64::from(account));
    }
    let all = door.messages(20);
    drop(door);
    thread::sleep(Duration::from_millis(200));
    let door = Client::join(exchange.door, WEB, 11);
    assert_eq!(door.sequence, 11);
    assert_eq!(door.messages(10), all[10..]);
    door.hears_nothing_for(Duration::from_millis(100));
    drop(door);
    thread::sleep(Duration::from_millis(200));
    let door = Client::join(exchange.door, WEB, 0);
    assert_eq!(door.sequence, 20);
    assert_eq!(door.messages(1), all[19..]);
}

#[test]
fn a_service_that_stops_reading_holds_up_nobody_else() {
    const ORDERS: u32 = 20_000;
    let home = Home::with_config(&format!(r#"{DOOR},"idle_timeout_ms":60000"#));
    let exchange = home.start();
    let door = open(&exchange);
    door.join_person(ALICE, CASH);
    door.told();
    for user_ref in 1..=ORDERS {
        let rejected = enter(user_ref, Side::Buy, 1, "NONE", 1_000_000, TimeInForce::Day);
        door.order_for(ALICE, &rejected);
    }

    let asha = Client::join(exchange.orders, USERS[0], 1);
    for user_ref in 1..=50 {
        let sent = Instant::now();
        asha.send(&bid(user_ref));
        asha.replies(1);
        assert!(sent.elapsed() < Duration::from_secs(5), "{user_ref}");
    }
    let mut heard = 1;
    let last = 1 + u64::from(ORDERS);
    while heard < last {
        let packet = read_packet(&door.socket).unwrap();
        if matches!(
            ServerPacket::decode(&packet).unwrap(),
            ServerPacket::SequencedData(_)
        ) {
            heard += 1;
        }
    }
    door.hears_nothing_for(Duration::from_millis(100));
}

#[test]
fn account_numbers_of_the_config_and_of_the_door_never_meet() {
    let good = config_text(DOOR);
    assert!(Config::parse(&good).is_ok());
    let change = |from: &str, to: &str| Config::parse(&good.replacen(from, to, 1)).map(drop);
    assert_eq!(
        change("\"id\":2", "\"id\":0").unwrap_err(),
        ConfigError::AccountNumber(0)
    );
    assert_eq!(
        change("\"id\":2", "\"id\":1000").unwrap_err(),
        ConfigError::AccountNumber(1_000)
    );
    assert!(change("\"id\":2", "\"id\":999").is_ok());
    for reserved in ["1000", "999999"] {
        assert_eq!(
            change("\"ben\"", &format!("\"{reserved}\"")).unwrap_err(),
            ConfigError::ReservedUsername(reserved.into())
        );
    }
    for free in ["999", "0100", "01000", "1e3"] {
        assert!(change("\"ben\"", &format!("\"{free}\"")).is_ok(), "{free}");
    }
    assert!(matches!(
        change("\"fake-web\"", "\"far-too-long\""),
        Err(ConfigError::Password(_))
    ));
}
