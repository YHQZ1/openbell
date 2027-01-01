use openbell_protocol::itch::Side;
use openbell_protocol::ouch::TimeInForce;
use serde_json::{Value, json};

use crate::harness::{Person, World, click, enter, eventually};

const GRAND: u64 = 1_000_000_000;

async fn status(person: &Person, wanted: &str) {
    eventually(wanted, async || person.me().await["exchange"] == wanted).await;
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
    page.until(|m| m["status"] == "ready");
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
    eventually("unpriced", async || {
        asha.order(&asha.now(3, "CCC", "buy", 1)).await.1["error"] == "prices_away"
    })
    .await;
    assert_eq!(asha.me().await["exchange"], "ready");
}
