use std::io::Read;
use std::process::{Command as Process, Stdio};

use openbell_engine::{Account, ClientOrderId, Command, RULES_VERSION};
use openbell_protocol::itch::Side;
use openbell_protocol::ouch::TimeInForce;
use openbell_sequencer::{Entry, Header, Log};

use crate::common::{
    BINARY, Client, Exchange, FEED, Home, USERS, config_text, enter, rebuild, replace, symbol,
};

const DAY: TimeInForce = TimeInForce::Day;
const LARGE_BATCH: u32 = 10_000;

fn resting_order(request: u32) -> Command {
    Command::Enter {
        account: Account(1),
        request,
        side: Side::Buy,
        shares: 1,
        symbol: symbol("AAPL"),
        price: 100,
        time_in_force: openbell_engine::TimeInForce::Day,
        client_order_id: ClientOrderId([b' '; 14]),
    }
}

#[test]
fn a_restart_gives_the_same_state_replies_and_feed() {
    let home = Home::new();
    let mut exchange = home.start();
    let asha = Client::join(exchange.orders, USERS[0], 1);
    let ben = Client::join(exchange.orders, USERS[1], 1);
    let feed = Client::join(exchange.feed, FEED, 1);
    ben.send(&enter(1, Side::Sell, 50, "AAPL", 2_000_200, DAY));
    ben.replies(1);
    asha.send(&enter(1, Side::Buy, 30, "AAPL", 2_000_500, DAY));
    asha.send(&enter(2, Side::Buy, 5, "MSFT", 1_000_000, DAY));
    asha.send(&replace(2, 3, 7, 1_010_000));
    let asha_heard = asha.messages(4);
    let published = feed.messages(7);
    exchange.kill();
    let before = exchange.states();
    let (&(_, last), state) = before.last_key_value().unwrap();
    let state = state.clone();

    let exchange = home.start();
    assert_eq!(exchange.replayed, last);
    assert_eq!(exchange.state, state);
    assert_eq!(
        exchange.states(),
        before,
        "the same state after every message"
    );

    let asha = Client::join(exchange.orders, USERS[0], 1);
    assert_eq!(asha.messages(4), asha_heard);
    let feed = Client::join(exchange.feed, FEED, 1);
    assert_eq!(feed.messages(7), published);

    asha.send(&enter(3, Side::Buy, 30, "AAPL", 2_000_500, DAY));
    asha.send(&enter(4, Side::Buy, 10, "AAPL", 2_000_500, DAY));
    let after = asha.messages(2);
    assert!(
        matches!(
            crate::common::decode_replies(&after)[0],
            openbell_protocol::ouch::Outbound::Accepted { order, .. } if order.user_ref == 4
        ),
        "a number used before the restart is still used"
    );
}

#[test]
fn setup_goes_through_the_log_once() {
    let home = Home::new();
    let first = home.start();
    let (count, state) = (first.replayed, first.state.clone());
    drop(first);
    let second = home.start();
    assert_eq!((second.replayed, &second.state), (count, &state));
    drop(second);

    let rebuilt = rebuild(&home.log(), home.day);
    assert_eq!(count, 0, "the opening has no message numbers");
    let commands = rebuilt.commands;
    assert_eq!(commands.len(), rebuilt.opening);
    let opened = commands
        .iter()
        .filter(|&&command| command == Command::OpenMarket)
        .count();
    assert_eq!(opened, 1);
    assert_eq!(commands.last(), Some(&Command::OpenMarket));
}

fn refusal(home: &Home) -> String {
    let mut process = Process::new(BINARY);
    process.args(home.arguments()).stderr(Stdio::piped());
    let mut exchange = Exchange::spawn(process);
    let status = exchange.exit_status();
    let mut error = String::new();
    let mut stderr = exchange.process.stderr.take().unwrap();
    stderr.read_to_string(&mut error).unwrap();
    assert_eq!(status.code(), Some(1));
    assert!(!exchange.said_anything(), "it must not start listening");
    error
}

#[test]
fn a_log_started_with_other_accounts_is_refused() {
    let home = Home::new();
    drop(home.start());
    let original = config_text("");
    for changed in [
        original.replacen("\"dollars\":1000000", "\"dollars\":1000001", 1),
        original.replace("[\"AAPL\",\"MSFT\"]", "[\"AAPL\",\"MSFT\",\"TSLA\"]"),
        original.replacen("\"shares\":{\"AAPL\":10000,", "\"shares\":{", 1),
        original.replacen("\"id\":3", "\"id\":4", 1),
    ] {
        assert_ne!(changed, original);
        std::fs::write(home.config(), changed).unwrap();
        let error = refusal(&home);
        assert!(error.contains("differ from the ones this log"), "{error}");
    }
    std::fs::write(home.config(), original.replace("fake-asha", "fake-new")).unwrap();
    let exchange = home.start();
    assert!(crate::common::login(exchange.orders, ("asha", "fake-new"), b"", 1).is_ok());
}

#[test]
fn a_log_holding_something_that_is_not_a_command_is_refused() {
    let home = Home::new();
    drop(home.start());
    let header = Header {
        trading_day: home.day.number(),
        rules_version: RULES_VERSION,
    };
    let mut log = Log::open(&home.log(), header).unwrap();
    let entry = Entry {
        time: 0,
        bytes: b"?",
    };
    log.append(1, &[entry]).unwrap();
    drop(log);
    let error = refusal(&home);
    assert!(
        error.contains("a message in the log cannot be read"),
        "{error}"
    );
}

#[test]
fn a_second_exchange_cannot_use_the_same_log() {
    let home = Home::new();
    let _first = home.start();
    let error = refusal(&home);
    assert!(
        error.contains("another process has the log open"),
        "{error}"
    );
}

#[test]
fn a_clock_before_the_newest_log_is_refused() {
    let mut home = Home::new();
    drop(home.start());
    home.day = openbell_exchange::Day::parse("20260105").unwrap();
    let error = refusal(&home);
    assert!(error.contains("already a log for 20270104"), "{error}");
}

#[test]
fn a_log_under_the_name_of_another_day_is_refused() {
    let mut home = Home::new();
    drop(home.start());
    let first = home.log();
    home.day = openbell_exchange::Day::parse("20270105").unwrap();
    std::fs::rename(first, home.log()).unwrap();
    let error = refusal(&home);
    assert!(error.contains("the log is for trading day"), "{error}");
}

#[test]
fn an_unfinished_last_batch_is_cut_off_and_the_rest_replayed() {
    let home = Home::new();
    let exchange = home.start();
    let count = exchange.replayed;
    let asha = Client::join(exchange.orders, USERS[0], 1);
    asha.send(&enter(1, Side::Buy, 1, "AAPL", 2_000_000, DAY));
    asha.replies(1);
    drop(exchange);
    let whole = std::fs::read(home.log()).unwrap();
    std::fs::write(home.log(), &whole[..whole.len() - 1]).unwrap();

    let exchange = home.start();
    assert_eq!(exchange.replayed, count);
    let asha = Client::join(exchange.orders, USERS[0], 0);
    assert_eq!(asha.sequence, 1);
}

#[test]
fn a_log_with_batches_of_thousands_of_messages_is_replayed_whole() {
    let home = Home::new();
    let mut exchange = home.start();
    let setup = exchange.replayed;
    exchange.kill();
    let header = Header {
        trading_day: home.day.number(),
        rules_version: RULES_VERSION,
    };
    let mut log = Log::open(&home.log(), header).unwrap();
    for batch in 0..2 {
        let orders: Vec<Vec<u8>> = (1..=LARGE_BATCH)
            .map(|number| {
                let mut bytes = Vec::new();
                resting_order(batch * LARGE_BATCH + number).encode(&mut bytes);
                bytes
            })
            .collect();
        let entries: Vec<Entry<'_>> = orders
            .iter()
            .map(|bytes| Entry {
                time: home.at("120000"),
                bytes,
            })
            .collect();
        log.append(1, &entries).unwrap();
    }
    drop(log);
    let rebuilt = rebuild(&home.log(), home.day);

    let mut process = Process::new(BINARY);
    process.args(home.arguments());
    let exchange = Exchange::spawn(process).ready();

    assert_eq!(exchange.replayed, setup + u64::from(2 * LARGE_BATCH));
    assert_eq!(
        exchange.state,
        format!("{:016x}", rebuilt.engine.fingerprint())
    );
    let asha = Client::join(exchange.orders, USERS[0], 0);
    assert_eq!(asha.sequence, u64::from(2 * LARGE_BATCH));
}
