use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::process::Command as Process;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use openbell_engine::{Account, Command, Engine, Event, RULES_VERSION};
use openbell_exchange::{Clock, Day, Server, parse_time};
use openbell_protocol::door::Request;
use openbell_protocol::itch::Side;
use openbell_protocol::ouch::{Inbound, Outbound, TimeInForce};
use openbell_protocol::soup::{ClientPacket, RejectCode, ServerPacket};
use openbell_sequencer::{Header, Log};

use crate::common::{
    BINARY, Client, DOOR, Exchange, Home, PATIENCE, SHARES, States, Told, USERS, WEB, connect,
    encode, enter, login, read_packet, symbol, told,
};
use crate::crash::{Random, setting};
use crate::failures::{Switch, serve, try_serve};

const FIRST_PERSON: u32 = 1_000;
const DAY_NANOS: u64 = 86_400_000_000_000;
const PRICE: u64 = 2_000_000;
const STOCKS: [&str; 2] = ["AAPL", "MSFT"];
const ROUNDS: u64 = 20;

fn after(day: Day, days: u64) -> Day {
    let midnight = parse_time(&format!("{day}T000000")).unwrap();
    Day::of(midnight + days * DAY_NANOS)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Holdings {
    cash: u64,
    shares: [u64; 2],
}

fn holdings(engine: &Engine, account: u32) -> Holdings {
    let cash = engine.cash(Account(account)).unwrap();
    assert!(cash.set_aside <= cash.total);
    Holdings {
        cash: cash.total,
        shares: [1, 2].map(|locate| engine.shares(Account(account), locate).total),
    }
}

fn nothing_set_aside(engine: &Engine, account: u32) {
    assert_eq!(engine.cash(Account(account)).unwrap().set_aside, 0);
    for locate in [1, 2] {
        assert_eq!(engine.shares(Account(account), locate).set_aside, 0);
    }
}

#[derive(Default)]
struct Days {
    people: BTreeMap<u32, Holdings>,
    states: States,
    logs: Vec<(Day, Vec<Command>)>,
}

fn read_days(home: &Home) -> Days {
    let copies = tempfile::tempdir().unwrap();
    let mut names: Vec<_> = std::fs::read_dir(home.logs())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".log"))
        .collect();
    names.sort();
    let mut days = Days::default();
    let mut setup: Vec<Command> = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let day = Day::parse(name.strip_suffix(".log").unwrap()).unwrap();
        let copy = copies.path().join(name);
        std::fs::copy(home.logs().join(name), &copy).unwrap();
        let header = Header {
            trading_day: day.number(),
            rules_version: RULES_VERSION,
        };
        let log = Log::open(&copy, header).unwrap();
        let mut opening = log.opening();
        let mut entries = log.entries();
        let mut engine = Engine::default();
        let mut events = Vec::new();
        let mut commands = Vec::new();
        let mut joined = Vec::new();
        loop {
            let (number, time, bytes) = if let Some(entry) = opening.next_entry().unwrap() {
                (None, entry.time, entry.bytes)
            } else if let Some(stored) = entries.next_entry().unwrap() {
                (Some(stored.number), stored.time, stored.bytes)
            } else {
                break;
            };
            let command = Command::decode(bytes).unwrap();
            engine.apply(time, &command, &mut events);
            let refused = events
                .iter()
                .any(|event| matches!(event, Event::Refused { .. }));
            events.clear();
            if let Command::Join { account, .. } = command
                && !refused
            {
                joined.push(account.0);
            }
            commands.push(command);
            if let Some(number) = number {
                days.states.insert(
                    (day.number(), number),
                    format!("{:016x}", engine.fingerprint()),
                );
            }
        }
        let opened = commands
            .iter()
            .position(|&command| command == Command::OpenMarket)
            .unwrap();
        if index == 0 {
            setup = commands[..=opened].to_vec();
        } else {
            assert_eq!(commands[..setup.len()], setup, "{day}");
            let mut opening = setup.clone();
            for (&account, held) in &days.people {
                let account = Account(account);
                opening.push(Command::Join {
                    account,
                    amount: held.cash,
                });
                for (name, &shares) in STOCKS.into_iter().zip(&held.shares) {
                    if shares > 0 {
                        opening.push(Command::DepositShares {
                            account,
                            symbol: symbol(name),
                            shares,
                        });
                    }
                }
            }
            assert_eq!(commands[..opening.len()], opening, "{day}");
        }
        for account in joined {
            days.people.entry(account).or_default();
        }
        if index + 1 < names.len() {
            assert!(!engine.is_open(), "{day} was not closed");
            for &account in days.people.keys() {
                nothing_set_aside(&engine, account);
            }
        }
        for (account, held) in &mut days.people {
            *held = holdings(&engine, *account);
        }
        days.logs.push((day, commands));
    }
    days
}

fn opening_of(people: &BTreeMap<u32, Holdings>) -> Vec<Told> {
    let mut expected = Vec::new();
    for (&account, held) in people {
        expected.push(Told::Joined(account, held.cash));
        for (name, &shares) in STOCKS.into_iter().zip(&held.shares) {
            if shares > 0 {
                expected.push(Told::Holds(account, symbol(name), shares));
            }
        }
    }
    expected
}

fn movable(home: &Home) -> (Arc<AtomicU64>, Clock) {
    let now = Arc::new(AtomicU64::new(home.at("120000")));
    let reading = Arc::clone(&now);
    (now, Box::new(move || reading.load(Ordering::SeqCst)))
}

fn door_of(server: &Server, day: Day) -> Client {
    let session = format!("OB{day}");
    let started = Instant::now();
    loop {
        match login(server.door.unwrap(), WEB, b"", 1) {
            Ok(door) if door.session == session.as_bytes() => return door,
            Ok(_) | Err(RejectCode::SessionNotAvailable) => {}
            Err(code) => panic!("{code:?}"),
        }
        assert!(started.elapsed() < PATIENCE, "no day {day}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn wait_for_join(door: &Client, account: u32) {
    door.join_person(account, 0);
    loop {
        if door.told() == Told::Joined(account, 0) {
            return;
        }
    }
}

fn trade_for_a_day(
    server: &Server,
    day: Day,
    people: &BTreeMap<u32, Holdings>,
    random: &mut Random,
) {
    let door = door_of(server, day);
    let opening = opening_of(people);
    let heard: Vec<Told> = (0..opening.len()).map(|_| door.told()).collect();
    assert_eq!(heard, opening, "{day}");

    let newcomer = FIRST_PERSON + people.len() as u32;
    let newcomers = 1 + random.below(3) as u32;
    for account in newcomer..newcomer + newcomers {
        door.join_person(account, (50_000 + random.below(50_000)) * 10_000);
    }
    let asha = Client::join(server.orders, USERS[0], 1);
    for (user_ref, name) in (1..).zip(STOCKS) {
        asha.send(&enter(
            user_ref,
            Side::Sell,
            SHARES as u32 / 2,
            name,
            PRICE,
            TimeInForce::Day,
        ));
    }
    asha.replies(2);

    let mut user_refs = BTreeMap::new();
    for _ in 0..40 {
        let account = FIRST_PERSON + random.below(u64::from(newcomer + newcomers - 1_000)) as u32;
        let user_ref = user_refs.entry(account).or_insert(0_u32);
        *user_ref += 1;
        let side = if random.below(3) == 0 {
            Side::Sell
        } else {
            Side::Buy
        };
        let price = match (side, random.below(3)) {
            (Side::Buy, 0) => PRICE - 1_000,
            (Side::Sell, 0) => PRICE + 1_000,
            _ => PRICE,
        };
        let name = STOCKS[random.below(2) as usize];
        let shares = 1 + random.below(40) as u32;
        door.order_for(
            account,
            &enter(*user_ref, side, shares, name, price, TimeInForce::Day),
        );
    }
    wait_for_join(&door, newcomer + newcomers);
}

#[test]
fn money_and_shares_cross_every_midnight_unchanged() {
    let home = Home::with_config(DOOR);
    let seed = setting("OPENBELL_CRASH_SEED").unwrap_or(0x5eed);
    let mut random = Random(seed);
    let (now, clock) = movable(&home);
    let server = serve(&home, &home.logs(), &Switch::default(), clock);
    let mut day = home.day;
    let mut people = BTreeMap::new();
    let mut traded = false;
    for _ in 0..6 {
        trade_for_a_day(&server, day, &people, &mut random);
        let before = read_days(&home);
        day = after(day, 1 + random.below(3));
        now.store(
            parse_time(&format!("{day}T000000")).unwrap(),
            Ordering::SeqCst,
        );
        door_of(&server, day);
        let days = read_days(&home);
        assert_eq!(days.people, before.people, "{day}");
        traded |= days
            .people
            .values()
            .any(|held| held.shares.iter().any(|&shares| shares > 0));
        people = days.people;
        thread::sleep(Duration::from_millis(100));
    }
    assert!(traded, "nobody ever held a share");
    let cash: u64 = people.values().map(|held| held.cash).sum();
    assert!(cash < people.len() as u64 * 100_000 * 10_000);
    assert_eq!(read_days(&home).logs.len(), 7);
}

#[test]
fn the_day_ends_on_the_old_streams_and_begins_on_new_ones() {
    let home = Home::with_config(DOOR);
    let (now, clock) = movable(&home);
    let server = serve(&home, &home.logs(), &Switch::default(), clock);
    let door = Client::join(server.door.unwrap(), WEB, 1);
    door.join_person(FIRST_PERSON, 10_000_000_000);
    door.told();
    door.give_key(FIRST_PERSON, "alicekey");
    door.ask(&Request::KeysReady);
    wait_for_join(&door, FIRST_PERSON + 1);
    let alice = login(server.orders, ("1000", "alicekey"), b"", 1).unwrap();
    let asha = Client::join(server.orders, USERS[0], 1);
    let feed = Client::join(server.feed, crate::common::FEED, 1);
    alice.send(&enter(1, Side::Buy, 5, "AAPL", PRICE, TimeInForce::Day));
    alice.replies(1);
    door.told();

    let next = after(home.day, 1);
    now.store(
        parse_time(&format!("{next}T000000")).unwrap(),
        Ordering::SeqCst,
    );
    assert!(matches!(alice.replies(1)[0], Outbound::Canceled { .. }));
    assert!(matches!(
        door.told(),
        Told::Order(FIRST_PERSON, Outbound::Canceled { .. })
    ));
    for client in [&alice, &asha, &feed, &door] {
        client.has_been_ended();
    }
    let old = format!("OB{}", home.day);
    assert_eq!(
        login(server.feed, crate::common::FEED, old.as_bytes(), 1).unwrap_err(),
        RejectCode::SessionNotAvailable
    );

    let fresh = door_of(&server, next);
    assert_eq!(fresh.told(), Told::Joined(FIRST_PERSON, 10_000_000_000));
    assert_eq!(fresh.told(), Told::Joined(FIRST_PERSON + 1, 0));
    let alice = login(server.orders, ("1000", "alicekey"), b"", 1).unwrap();
    assert_eq!(alice.sequence, 1);
    alice.send(&enter(1, Side::Buy, 5, "AAPL", PRICE, TimeInForce::Day));
    assert!(matches!(alice.replies(1)[0], Outbound::Accepted { .. }));
    fresh.ask(&Request::KeyOff {
        account: FIRST_PERSON,
    });
    assert!(crate::common::is_closed(&alice.socket));
}

#[test]
fn a_disk_failure_at_any_step_of_the_change_of_day_loses_nobody() {
    let mut random = Random(11);
    for step in 0.. {
        assert!(step < 40, "the change of day never finished");
        let home = Home::with_config(DOOR);
        let switch = Switch::default();
        let (now, clock) = movable(&home);
        let server = serve(&home, &home.logs(), &switch, clock);
        trade_for_a_day(&server, home.day, &BTreeMap::new(), &mut random);
        let before = read_days(&home).people;

        switch.break_after(Some(step));
        let next = after(home.day, 1);
        let midnight = parse_time(&format!("{next}T000000")).unwrap();
        now.store(midnight, Ordering::SeqCst);
        let (stopped, ended) = channel();
        let address = server.door.unwrap();
        thread::spawn(move || stopped.send(server.wait()));
        let waiting = Instant::now();
        let finished = loop {
            assert!(waiting.elapsed() < PATIENCE, "step {step}: neither way");
            if ended.recv_timeout(Duration::from_millis(20)).is_ok() {
                break false;
            }
            if login(address, WEB, format!("OB{next}").as_bytes(), 1).is_ok() {
                break true;
            }
        };

        if finished {
            assert!(step >= 5, "only {step} steps could fail");
            break;
        }
        let again = serve(
            &home,
            &home.logs(),
            &Switch::default(),
            Box::new(move || midnight),
        );
        let door = door_of(&again, next);
        let opening = opening_of(&before);
        let heard: Vec<Told> = (0..opening.len()).map(|_| door.told()).collect();
        assert_eq!(heard, opening, "step {step}");
        door.hears_nothing_for(Duration::from_millis(50));
        let days = read_days(&home);
        assert_eq!(days.people, before, "step {step}");
        assert_eq!(days.logs.len(), 2, "step {step}");
        let closes = days.logs[0]
            .1
            .iter()
            .filter(|&&command| command == Command::CloseMarket)
            .count();
        assert_eq!(closes, 1, "step {step}");
    }
}

#[test]
fn a_disk_failure_while_starting_into_a_new_day_loses_nobody() {
    let mut random = Random(13);
    for step in 0.. {
        assert!(step < 40, "the start never finished");
        let home = Home::with_config(DOOR);
        let mut exchange = home.start();
        let door = Client::join(exchange.door, WEB, 1);
        door.join_person(FIRST_PERSON, (1 + random.below(1_000)) * 10_000);
        door.told();
        exchange.kill();
        let before = read_days(&home).people;

        let next = after(home.day, 1 + random.below(5));
        let midnight = parse_time(&format!("{next}T000000")).unwrap();
        let switch = Switch::default();
        switch.break_after(Some(step));
        let clock = Box::new(move || midnight);
        let finished = try_serve(&home, &home.logs(), &switch, clock).is_ok();
        if !finished {
            let clock = Box::new(move || midnight);
            serve(&home, &home.logs(), &Switch::default(), clock);
        }
        let days = read_days(&home);
        assert_eq!(days.people, before, "step {step}");
        assert_eq!(days.logs.len(), 2, "step {step}");
        assert_eq!(days.logs[0].1.last(), Some(&Command::CloseMarket));
        if finished {
            assert!(step >= 5, "only {step} steps could fail");
            break;
        }
    }
}

#[test]
fn being_switched_off_over_midnight_only_adds_the_missing_close() {
    let mut home = Home::with_config(DOOR);
    let first = home.day;
    let mut exchange = home.start();
    let door = Client::join(exchange.door, WEB, 1);
    door.join_person(FIRST_PERSON, 123_456);
    door.told();
    exchange.kill();
    let first_log = std::fs::read(home.log()).unwrap();

    home.day = after(first, 1);
    let mut exchange = home.start();
    assert_eq!(exchange.session, format!("OB{}", home.day));
    assert_eq!(
        exchange.replayed, 0,
        "only the messages of the new day count"
    );
    exchange.kill();
    let first_path = home.logs().join(format!("{first}.log"));
    let closed = std::fs::read(&first_path).unwrap();
    assert!(closed.len() > first_log.len() && closed.starts_with(&first_log));
    let second_log = std::fs::read(home.log()).unwrap();
    let second_path = home.log();

    home.day = after(first, 9);
    let mut exchange = home.start();
    let door = Client::join(exchange.door, WEB, 1);
    assert_eq!(door.told(), Told::Joined(FIRST_PERSON, 123_456));
    exchange.kill();
    assert_eq!(std::fs::read(&first_path).unwrap(), closed);
    assert!(
        std::fs::read(&second_path)
            .unwrap()
            .starts_with(&second_log)
    );
    let days = read_days(&home);
    assert_eq!(days.logs.len(), 3);
    assert_eq!(days.logs[1].1.last(), Some(&Command::CloseMarket));
}

#[test]
fn a_stock_that_someone_holds_cannot_leave_the_config_over_midnight() {
    let mut home = Home::with_config(DOOR);
    let mut exchange = home.start();
    let door = Client::join(exchange.door, WEB, 1);
    door.join_person(FIRST_PERSON, 10_000_000_000);
    door.told();
    let asha = Client::join(exchange.orders, USERS[0], 1);
    asha.send(&enter(1, Side::Sell, 10, "MSFT", PRICE, TimeInForce::Day));
    asha.replies(1);
    door.order_for(
        FIRST_PERSON,
        &enter(1, Side::Buy, 10, "MSFT", PRICE, TimeInForce::Day),
    );
    door.messages(2);
    exchange.kill();

    let config = std::fs::read_to_string(home.config()).unwrap();
    let without = config
        .replace("[\"AAPL\",\"MSFT\"]", "[\"AAPL\"]")
        .replace(&format!(",\"MSFT\":{SHARES}"), "");
    std::fs::write(home.config(), without).unwrap();
    home.day = after(home.day, 1);
    let mut process = Process::new(BINARY);
    process
        .args(home.arguments())
        .stderr(std::process::Stdio::piped());
    let mut refused = Exchange::spawn(process);
    assert_eq!(refused.exit_status().code(), Some(1));
    let mut error = String::new();
    std::io::Read::read_to_string(&mut refused.process.stderr.take().unwrap(), &mut error).unwrap();
    assert!(error.contains("cannot open the new day"), "{error}");
    assert!(!home.log().exists());

    std::fs::write(home.config(), config).unwrap();
    let exchange = home.start();
    let door = Client::join(exchange.door, WEB, 1);
    assert!(matches!(door.told(), Told::Joined(FIRST_PERSON, _)));
    assert_eq!(door.told(), Told::Holds(FIRST_PERSON, symbol("MSFT"), 10));
}

struct Load {
    sending: thread::JoinHandle<()>,
    listening: thread::JoinHandle<BTreeSet<u32>>,
    session: Vec<u8>,
}

fn listen(socket: TcpStream) -> thread::JoinHandle<BTreeSet<u32>> {
    thread::spawn(move || {
        let mut joined = BTreeSet::new();
        while let Ok(packet) = read_packet(&socket) {
            if let Ok(ServerPacket::SequencedData(message)) = ServerPacket::decode(&packet)
                && let Told::Joined(account, _) = told(message)
            {
                joined.insert(account);
            }
        }
        joined
    })
}

fn load_until_cut_off(
    orders: SocketAddr,
    door: SocketAddr,
    next_account: &Arc<AtomicU32>,
    mut random: Random,
) -> Option<Load> {
    let asha = sign_in(orders, USERS[0])?;
    for (user_ref, name) in (1..).zip(STOCKS) {
        let sell = enter(
            user_ref,
            Side::Sell,
            SHARES as u32 / 2,
            name,
            PRICE,
            TimeInForce::Day,
        );
        send(&asha, &sell).ok()?;
    }
    let web = sign_in(door, WEB)?;
    let session = web.session.clone();
    let listening = listen(web.socket.try_clone().unwrap());
    let next_account = Arc::clone(next_account);
    let sending = thread::spawn(move || {
        let _asha = asha;
        for user_ref in 1.. {
            let account = next_account.load(Ordering::SeqCst);
            let request = if user_ref == 1 || random.below(4) == 0 {
                next_account.store(account + 1, Ordering::SeqCst);
                let mut message = Vec::new();
                Request::Join {
                    account,
                    cash: 1_000_000_000,
                }
                .encode(&mut message);
                message
            } else {
                let person = FIRST_PERSON + random.below(u64::from(account - FIRST_PERSON)) as u32;
                let side = if random.below(3) == 0 {
                    Side::Sell
                } else {
                    Side::Buy
                };
                let name = STOCKS[random.below(2) as usize];
                let order = enter(user_ref, side, 3, name, PRICE, TimeInForce::Day);
                let mut inner = Vec::new();
                order.encode(&mut inner);
                let mut message = Vec::new();
                Request::Order {
                    account: person,
                    message: &inner,
                }
                .encode(&mut message);
                message
            };
            let packet = encode(&ClientPacket::UnsequencedData(&request));
            if (&web.socket).write_all(&packet).is_err() {
                return;
            }
            thread::sleep(Duration::from_micros(random.below(3_000)));
        }
    });
    Some(Load {
        sending,
        listening,
        session,
    })
}

fn sign_in(address: SocketAddr, (username, password): (&str, &str)) -> Option<Client> {
    let mut socket = connect(address);
    let request = ClientPacket::LoginRequest {
        username: username.as_bytes(),
        password: password.as_bytes(),
        session: b"",
        sequence: 1,
    };
    socket.write_all(&encode(&request)).ok()?;
    let packet = read_packet(&socket).ok()?;
    match ServerPacket::decode(&packet).unwrap() {
        ServerPacket::LoginAccepted { session, sequence } => Some(Client {
            session: session.to_vec(),
            sequence,
            socket,
        }),
        _ => None,
    }
}

fn send(client: &Client, order: &Inbound) -> std::io::Result<()> {
    let mut message = Vec::new();
    order.encode(&mut message);
    (&client.socket).write_all(&encode(&ClientPacket::UnsequencedData(&message)))
}

fn newest(home: &Home) -> Option<Day> {
    std::fs::read_dir(home.logs())
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            Day::parse(name.strip_suffix(".log")?)
        })
        .max()
}

#[test]
fn killing_it_around_midnight_loses_nobody_and_pays_nobody_twice() {
    let rounds = setting("OPENBELL_CRASH_ROUNDS").map_or(ROUNDS, |rounds| rounds * 3);
    let seed = setting("OPENBELL_CRASH_SEED").unwrap_or(0xda75);
    println!("OPENBELL_CRASH_SEED={seed}");
    let mut random = Random(seed);
    let home = Home::with_config(DOOR);
    let next_account = Arc::new(AtomicU32::new(FIRST_PERSON));
    let mut confirmed = BTreeSet::new();
    let mut states = States::new();
    let mut crossed = 0;
    for _ in 0..rounds {
        let mut day = newest(&home).unwrap_or(home.day);
        if random.below(5) == 0 {
            day = after(day, 1 + random.below(3));
        }
        let now = format!("{day}T235959.{:03}", 700 + random.below(280));
        let mut arguments = home.arguments();
        arguments[5] = now;
        let mut process = Process::new(BINARY);
        process.args(arguments).arg("--fingerprints");
        let mut exchange = Exchange::spawn(process);
        if random.below(5) == 0 {
            thread::sleep(Duration::from_micros(random.below(20_000)));
            exchange.kill();
            continue;
        }
        let mut exchange = exchange.ready();
        let lasts = Duration::from_millis(random.below(500));
        let started = Instant::now();
        let mut running = Vec::new();
        let fork = Random(random.below(u64::MAX - 1) + 1);
        running.extend(load_until_cut_off(
            exchange.orders,
            exchange.door,
            &next_account,
            fork,
        ));
        thread::sleep(lasts.saturating_sub(started.elapsed()));
        let session = format!("OB{}", after(day, 1));
        if newest(&home) > Some(day) {
            crossed += 1;
            let fork = Random(random.below(u64::MAX - 1) + 1);
            if let Some(again) =
                load_until_cut_off(exchange.orders, exchange.door, &next_account, fork)
            {
                assert_eq!(again.session, session.as_bytes());
                running.push(again);
                thread::sleep(Duration::from_millis(random.below(60)));
            }
        }
        exchange.kill();
        for load in running {
            load.sending.join().unwrap();
            confirmed.append(&mut load.listening.join().unwrap());
        }
        states.extend(exchange.states());
    }

    let mut last = home;
    last.day = newest(&last).unwrap();
    let home = last;
    let mut exchange = home.start();
    let door = Client::join(exchange.door, WEB, 1);
    let days = read_days(&home);
    for account in &confirmed {
        assert!(days.people.contains_key(account), "{account} was lost");
    }
    let joins: Vec<Told> = door
        .messages(days.people.len())
        .iter()
        .map(|message| told(message))
        .collect();
    assert!(
        joins
            .iter()
            .all(|told| !matches!(told, Told::JoinRefused(_)))
    );
    exchange.kill();
    for (key, state) in &states {
        assert_eq!(days.states.get(key), Some(state), "message {key:?}");
    }
    println!(
        "{rounds} kills around midnight, {} days, {} people, {crossed} kills after a midnight",
        days.logs.len(),
        days.people.len()
    );
    assert!(confirmed.len() > 20, "the load was too light");
    assert!(crossed > 0, "no midnight was ever crossed while running");
}

#[test]
fn a_client_that_stays_after_its_day_has_ended_is_closed_even_if_it_sends_heartbeats() {
    const IDLE: Duration = Duration::from_millis(600);
    let home = Home::with_config(&format!(r#"{DOOR},"idle_timeout_ms":{}"#, IDLE.as_millis()));
    let (now, clock) = movable(&home);
    let server = serve(&home, &home.logs(), &Switch::default(), clock);
    let asha = Client::join(server.orders, USERS[0], 1);
    let heartbeat = encode(&ClientPacket::Heartbeat);
    let beats_until_closed = |limit: Duration| {
        let started = Instant::now();
        while started.elapsed() < limit {
            if (&asha.socket).write_all(&heartbeat).is_err() {
                return true;
            }
            thread::sleep(Duration::from_millis(50));
        }
        false
    };
    assert!(!beats_until_closed(IDLE * 2), "closed during its day");
    now.fetch_add(DAY_NANOS, Ordering::SeqCst);
    asha.has_been_ended();
    assert!(beats_until_closed(PATIENCE), "it was let stay");
}
