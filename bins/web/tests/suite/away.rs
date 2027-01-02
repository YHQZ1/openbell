use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use openbell_protocol::itch::Side;
use openbell_protocol::ouch::TimeInForce;
use serde_json::{Value, json};

use crate::exchange::Exchange;
use crate::harness::{Page, Person, World, click, enter, eventually};
use crate::relay::{Relay, Way};

const GRAND: u64 = 1_000_000_000;

async fn status(person: &Person, wanted: &str) {
    eventually(wanted, async || person.me().await["exchange"] == wanted).await;
}

async fn never_called_unconfirmed(asha: &Person, page: &mut Page) {
    let body = asha.limit(99, "AAA", "buy", 1, 1_000_000);
    assert_eq!(asha.order(&body).await.0, 202);
    let heard = page.until(|m| m["click"] == click(99));
    assert!(
        heard.iter().all(|m| m["type"] != "not_confirmed"),
        "{heard:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn while_the_exchange_is_away_nothing_is_said_to_be_sent() {
    let mut world = World::start().await;
    let asha = world.person(1, "asha").await;
    world.quote("AAA", Side::Sell, 100, 1_000_000);
    let resting = asha.limit(1, "BBB", "buy", 1, 1_000_000);
    assert_eq!(asha.order(&resting).await.0, 202);
    asha.settled(&resting).await;
    let mut page = asha.listen();
    page.next().unwrap();

    world.exchange.stop();
    page.until(|m| m["type"] == "exchange" && m["status"] == "away");
    let body = asha.now(2, "AAA", "buy", 1);
    let (code, answer) = asha.order(&body).await;
    assert_eq!(code, 503, "{answer}");
    let limit = asha.limit(3, "AAA", "buy", 1, 1_000_000);
    let (code, answer) = asha.order(&limit).await;
    assert_eq!((code, &answer["error"]), (503, &json!("exchange_away")));
    let (code, answer) = asha.cancel("browser", 1).await;
    assert_eq!((code, &answer["error"]), (503, &json!("exchange_away")));
    let stale = asha.portfolio().await;
    assert_eq!(stale["exchange"], "away");
    assert_eq!(stale["browser"]["orders"][0]["open"], 1);

    world.exchange.come_back();
    page.until(|m| m["type"] == "exchange" && m["status"] == "ready");
    assert_eq!(world.exchange.accepted(asha.account), [click(1)]);
    assert_eq!(asha.order(&limit).await.0, 202);
    asha.settled(&limit).await;
    assert_eq!(world.exchange.accepted(asha.account), [click(1), click(3)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_lost_with_the_exchange_is_reported_and_can_be_sent_again() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let mut page = asha.listen();
    page.next().unwrap();
    world.exchange.hold();
    let body = asha.limit(1, "AAA", "buy", 1, 1_000_000);
    assert_eq!(asha.order(&body).await.0, 202);
    eventually("it arrived", async || world.exchange.held() == 1).await;

    world.exchange.stop();
    status(&asha, "away").await;
    assert_eq!(asha.order(&body).await, (202, json!({"status": "sent"})));
    world.exchange.lose_held();
    world.exchange.come_back();
    let note = page.until(|m| m["type"] == "not_confirmed").pop().unwrap();
    assert_eq!(note["click"], click(1));
    status(&asha, "ready").await;
    assert_eq!(world.exchange.accepted(asha.account), Vec::<String>::new());

    assert_eq!(asha.order(&body).await.0, 202);
    assert_eq!(asha.settled(&body).await["order"]["number"], 1);
    assert_eq!(world.exchange.accepted(asha.account), [click(1)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_carried_out_while_the_connection_was_down_is_found() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let mut page = asha.listen();
    page.next().unwrap();
    world.exchange.hold();
    let body = asha.limit(1, "AAA", "buy", 1, 1_000_000);
    assert_eq!(asha.order(&body).await.0, 202);
    eventually("it arrived", async || world.exchange.held() == 1).await;
    world.exchange.stop();
    status(&asha, "away").await;
    world.exchange.release();
    world.exchange.come_back();
    status(&asha, "ready").await;
    assert_eq!(asha.settled(&body).await["status"], "accepted");
    assert_eq!(world.exchange.accepted(asha.account), [click(1)]);
    never_called_unconfirmed(&asha, &mut page).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_still_queued_after_a_reconnect_is_carried_out_once() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    world.exchange.hold();
    let body = asha.limit(1, "AAA", "buy", 1, 1_000_000);
    assert_eq!(asha.order(&body).await.0, 202);
    eventually("it arrived", async || world.exchange.held() == 1).await;
    world.exchange.stop();
    status(&asha, "away").await;
    world.exchange.come_back();
    status(&asha, "ready").await;

    assert_eq!(asha.order(&body).await.0, 202);
    eventually("it arrived again", async || world.exchange.held() == 2).await;
    world.exchange.release();
    assert_eq!(asha.settled(&body).await["status"], "accepted");
    assert_eq!(world.exchange.accepted(asha.account), [click(1)]);
    assert_eq!(
        asha.portfolio().await["browser"]["cash_set_aside"],
        1_000_000
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_whose_number_went_to_an_older_one_is_reported() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    world.exchange.hold();
    let first = asha.limit(1, "AAA", "buy", 1, 1_000_000);
    assert_eq!(asha.order(&first).await.0, 202);
    eventually("it arrived", async || world.exchange.held() == 1).await;
    world.exchange.stop();
    status(&asha, "away").await;
    world.exchange.come_back();
    status(&asha, "ready").await;
    let mut page = asha.listen();
    page.next().unwrap();

    let second = asha.limit(2, "AAA", "buy", 2, 1_000_000);
    assert_eq!(asha.order(&second).await.0, 202);
    eventually("both are queued", async || world.exchange.held() == 2).await;
    world.exchange.release();
    let note = page.until(|m| m["type"] == "not_confirmed").pop().unwrap();
    assert_eq!(note["click"], click(2));
    assert_eq!(asha.order(&second).await.0, 202);
    assert_eq!(asha.settled(&second).await["order"]["number"], 2);
    assert_eq!(world.exchange.accepted(asha.account), [click(1), click(2)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_trading_day_carries_money_and_shares_and_starts_numbering_again() {
    let mut world = World::start().await;
    let mut asha = world.person(1, "asha").await;
    world.quote("BBB", Side::Sell, 10, 1_000_000);
    let bought = asha.limit(1, "BBB", "buy", 10, 1_000_000);
    assert_eq!(asha.order(&bought).await.0, 202);
    asha.settled(&bought).await;
    let resting = asha.limit(2, "AAA", "buy", 5, 1_000_000);
    assert_eq!(asha.order(&resting).await.0, 202);
    asha.settled(&resting).await;
    let mut page = asha.listen();
    page.next().unwrap();
    let old_day = asha.day.clone();

    world.exchange.new_day();
    page.until(|m| m["status"] == "ready" && m["day"] != old_day.as_str());

    let portfolio = asha.portfolio().await;
    assert_eq!(portfolio["browser"]["cash"], GRAND - 10_000_000);
    assert_eq!(portfolio["browser"]["cash_set_aside"], 0);
    assert_eq!(
        portfolio["browser"]["shares"],
        json!([{"symbol": "BBB", "shares": 10, "set_aside": 0}])
    );
    assert_eq!(portfolio["browser"]["orders"], json!([]));
    assert_eq!(portfolio["browser"]["trades"], json!([]));

    for body in [
        &bought,
        &resting,
        &asha.limit(3, "AAA", "buy", 1, 1_000_000),
    ] {
        let (code, answer) = asha.order(body).await;
        assert_eq!(
            (code, &answer["error"]),
            (409, &json!("old_day")),
            "{answer}"
        );
    }
    let (code, answer) = asha.cancel("browser", 1).await;
    assert_eq!((code, &answer["error"]), (409, &json!("old_day")));

    asha.ready().await;
    assert_ne!(asha.day, old_day);
    let today = asha.limit(1, "BBB", "sell", 3, 2_000_000);
    assert_eq!(asha.order(&today).await.0, 202);
    assert_eq!(asha.settled(&today).await["order"]["number"], 1);
    assert_eq!(
        asha.portfolio().await["browser"]["shares"][0]["set_aside"],
        3
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quiet_connection_is_kept_and_a_silent_exchange_is_given_up() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let logins = world.exchange.door_logins();
    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
    assert_eq!(asha.me().await["exchange"], "ready");
    assert_eq!(world.exchange.door_logins(), logins);

    world.exchange.mute(true);
    status(&asha, "away").await;
    world.exchange.mute(false);
    status(&asha, "ready").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_door_password_leaves_the_exchange_away() {
    let world = World::with(|settings| settings["door"]["password"] = json!("wrong")).await;
    world.github.next_user(1, "asha");
    let mut asha = Person::new(&world.url, &world.origin());
    asha.log_in().await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(asha.me().await["exchange"], "away");
    assert_eq!(world.exchange.door_logins(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_feed_away_nothing_is_priced() {
    let mut world = World::start().await;
    let asha = world.person(1, "asha").await;
    world.quote("AAA", Side::Sell, 10, 1_000_000);
    world.exchange.stop();
    status(&asha, "away").await;
    let (code, answer) = asha.order(&asha.now(1, "AAA", "buy", 1)).await;
    assert_eq!(code, 503, "{answer}");
    assert_eq!(answer["error"], Value::from("exchange_away"));
    world.exchange.come_back();
    status(&asha, "ready").await;
    world.exchange.send(
        crate::exchange::MAKER,
        enter(2, "CCC", Side::Sell, 1, 1_000_000, TimeInForce::Day),
    );
    let body = asha.now(2, "CCC", "buy", 1);
    eventually("priced again", async || asha.order(&body).await.0 != 409).await;
    assert_eq!(asha.settled(&body).await["order"]["filled"], 1);

    world.exchange.stop_feed(true);
    let mut number = 2;
    eventually("unpriced", async || {
        number += 1;
        let body = asha.now(number, "CCC", "buy", 1);
        asha.order(&body).await.1["error"] == "prices_away"
    })
    .await;
    assert_eq!(asha.me().await["exchange"], "ready");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_cut_off_by_midnight_is_not_called_unconfirmed() {
    let world = World::start().await;
    let mut asha = world.person(1, "asha").await;
    let mut page = asha.listen();
    page.next().unwrap();
    world.exchange.hold();
    let body = asha.limit(1, "AAA", "buy", 1, 1_000_000);
    assert_eq!(asha.order(&body).await.0, 202);
    eventually("it arrived", async || world.exchange.held() == 1).await;
    let old_day = asha.day.clone();
    world.exchange.new_day();
    world.exchange.lose_held();
    eventually("the new day", async || {
        let me = asha.me().await;
        me["exchange"] == "ready" && me["day"] != old_day.as_str()
    })
    .await;
    asha.ready().await;
    never_called_unconfirmed(&asha, &mut page).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_day_that_ends_between_the_two_logins_starts_the_reading_again() {
    let world = World::start().await;
    let mut asha = world.person(1, "asha").await;
    for number in 1..=5 {
        let body = asha.limit(number, "AAA", "buy", 1, 1_000_000);
        assert_eq!(asha.order(&body).await.0, 202);
        asha.settled(&body).await;
    }
    let old_day = asha.day.clone();
    world.exchange.stop();
    status(&asha, "away").await;
    world.exchange.end_the_day_at_the_next_login();
    world.exchange.come_back();
    asha.ready().await;
    assert_ne!(asha.day, old_day);
    let portfolio = asha.portfolio().await;
    assert_eq!(portfolio["browser"]["cash"], GRAND);
    assert_eq!(portfolio["browser"]["orders"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn while_it_is_reading_the_day_again_it_says_so_and_sends_nothing() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let mut world = world;
    world.exchange.mute(true);
    world.restart_service().await;
    status(&asha, "catching_up").await;
    let body = asha.limit(1, "AAA", "buy", 1, 1_000_000);
    let (code, answer) = asha.order(&body).await;
    assert_eq!((code, &answer["error"]), (503, &json!("exchange_away")));

    world.exchange.stop();
    world.exchange.mute(false);
    world.exchange.come_back();
    status(&asha, "ready").await;
    assert_eq!(world.exchange.accepted(asha.account), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_is_asked_for_once_however_often_the_page_looks() {
    let world = World::start().await;
    world.exchange.mute(true);
    world.github.next_user(1, "asha");
    let mut asha = Person::new(&world.url, &world.origin());
    asha.log_in().await;
    let account = asha.me().await["browser_account"].as_u64().unwrap();
    for _ in 0..3 {
        asha.me().await;
    }
    assert_eq!(asha.post("/api/key", &json!({})).await.0, 201);
    let key = format!("key {}", account + 1);
    eventually("the key arrived", async || {
        world.exchange.heard().contains(&key)
    })
    .await;
    let join = format!("join {account}");
    let heard = world.exchange.heard();
    assert_eq!(heard.iter().filter(|&line| *line == join).count(), 1);
}

async fn bought(asha: &Person, number: u64) {
    let body = asha.limit(number, "AAA", "buy", 1, 1_000_000);
    assert_eq!(asha.order(&body).await.0, 202);
    asha.settled(&body).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_lost_connection_it_asks_for_the_message_after_its_last_one() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    bought(&asha, 1).await;
    let before = asha.portfolio().await;
    let read = world.exchange.door_messages();

    world.exchange.stop();
    status(&asha, "away").await;
    world.exchange.come_back();
    status(&asha, "ready").await;

    assert_eq!(world.exchange.door_asked().last(), Some(&read));
    assert_eq!(asha.portfolio().await, before);
    bought(&asha, 2).await;
    assert_eq!(
        asha.portfolio().await["browser"]["cash_set_aside"],
        2_000_000
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_lost_while_catching_up_goes_on_from_where_it_got_to() {
    let mut world = World::start().await;
    let asha = world.person(1, "asha").await;
    bought(&asha, 1).await;
    bought(&asha, 2).await;
    let before = asha.portfolio().await;
    let read = world.exchange.door_messages();

    let asked = world.exchange.door_asked();
    let before_the_restart = asked.iter().filter(|&&from| from == 1).count();
    world.exchange.cut_the_door_after(Some(read - 1));
    world.restart_service().await;
    eventually("it was cut twice", async || {
        world
            .exchange
            .door_asked()
            .iter()
            .filter(|&&from| from == read - 1)
            .count()
            >= 2
    })
    .await;
    world.exchange.cut_the_door_after(None);
    status(&asha, "ready").await;

    assert_eq!(asha.portfolio().await, before);
    let asked = world.exchange.door_asked();
    let reads_of_the_whole = asked.iter().filter(|&&from| from == 1).count();
    assert_eq!(reads_of_the_whole, before_the_restart + 1, "{asked:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_log_of_the_same_day_is_read_from_the_start() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    bought(&asha, 1).await;
    let read = world.exchange.door_messages();

    world.exchange.replace_the_log();

    eventually("it read the new log from the start", async || {
        world.exchange.door_asked().ends_with(&[read, 1])
            || world.exchange.door_asked().ends_with(&[1])
    })
    .await;
    status(&asha, "ready").await;
    eventually("the new account", async || {
        asha.portfolio().await["browser"]["orders"] == json!([])
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_longer_log_with_another_history_is_read_from_the_start() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    bought(&asha, 1).await;

    world
        .exchange
        .replace_the_log_with_a_longer_one(asha.account, 5 * GRAND);

    asha.until_portfolio("the money in the new log", |portfolio| {
        portfolio["browser"]["cash"] == 5 * GRAND
    })
    .await;
    assert_eq!(asha.portfolio().await["browser"]["orders"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_that_cannot_be_read_is_never_skipped() {
    let world = World::start().await;
    world.person(1, "asha").await;
    let reads = || {
        let asked = world.exchange.door_asked();
        asked.iter().filter(|&&from| from == 1).count()
    };
    let before = reads();

    world.exchange.say_nonsense();

    eventually("it reads from the start again and again", async || {
        reads() >= before + 3
    })
    .await;
}

async fn through_two(first: Way, second: Way) -> (World, Relay, Relay) {
    let mut relays = None;
    let world = World::with(|settings| {
        let exchange = settings["door"]["address"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let relay = |way| match way {
            Way::To(_) => Relay::start(Way::To(exchange)),
            other => Relay::start(other),
        };
        let (a, b) = (relay(first), relay(second));
        settings["door"]["address"] = json!(format!("{},{}", a.address, b.address));
        relays = Some((a, b));
    })
    .await;
    let (a, b) = relays.unwrap();
    (world, a, b)
}

const THE_EXCHANGE: Way = Way::To(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0));

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_that_goes_silent_is_left_for_another_after_three_seconds() {
    let (world, a, b) = through_two(THE_EXCHANGE, Way::Closed).await;
    let asha = world.person(1, "asha").await;
    let exchange = a.upstream();

    let logins = world.exchange.door_logins();
    let silent_from = Instant::now();
    a.turn(Way::Silent);
    b.turn(Way::To(exchange));
    eventually("it joined through the other", async || {
        world.exchange.door_logins() > logins
    })
    .await;

    let took = silent_from.elapsed();
    assert!(took < Duration::from_millis(3_700), "{took:?}");
    status(&asha, "ready").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_that_is_behind_for_a_moment_is_not_read_from() {
    let (world, a, b) = through_two(THE_EXCHANGE, Way::Closed).await;
    let asha = world.person(1, "asha").await;
    bought(&asha, 1).await;
    let exchange = a.upstream();
    let behind = Exchange::start();

    a.turn(Way::Closed);
    b.turn(Way::To(behind.door));
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(behind.door_logins() > 0);
    a.turn(Way::To(exchange));
    b.turn(Way::Closed);
    status(&asha, "ready").await;

    assert!(
        !behind.door_asked().contains(&1),
        "{:?}",
        behind.door_asked()
    );
    assert_eq!(
        asha.portfolio().await["browser"]["cash_set_aside"],
        1_000_000
    );
}
