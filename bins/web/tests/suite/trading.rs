use openbell_protocol::itch::Side;
use openbell_protocol::ouch::TimeInForce;
use serde_json::{Value, json};

use crate::exchange::{MAKER, OTHER_MAKER};
use crate::harness::{Person, World, click, enter, eventually};

const GRAND: u64 = 1_000_000_000;

async fn priced(person: &Person, body: &Value) -> (u16, Value) {
    let mut answer = (0, Value::Null);
    eventually("prices have arrived", async || {
        answer = person.order(body).await;
        !matches!(
            answer.1["error"].as_str(),
            Some("prices_away" | "nobody_to_trade_with")
        )
    })
    .await;
    answer
}

#[tokio::test(flavor = "multi_thread")]
async fn buy_now_pays_the_sellers_price_and_caps_it_five_percent_above() {
    let mut world = World::start().await;
    let asha = world.person(1, "asha").await;
    let mut page = asha.listen();
    page.next().unwrap();
    world.quote("AAA", Side::Sell, 20, 2_000_200);
    world.quote("AAA", Side::Sell, 5, 2_100_200);
    world.quote("AAA", Side::Sell, 100, 2_100_300);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let body = asha.now(1, "AAA", "buy", 30);
    let (status, answer) = priced(&asha, &body).await;
    assert_eq!((status, &answer), (202, &json!({"status": "sent"})));

    let heard = page.until(|message| message["what"] == "cancelled");
    let what: Vec<&str> = heard.iter().map(|m| m["what"].as_str().unwrap()).collect();
    assert_eq!(what, ["accepted", "filled", "filled", "cancelled"]);
    assert!(heard.iter().all(|m| m["account"] == "browser"));
    assert!(heard.iter().all(|m| m["click"] == click(1)));
    assert_eq!(heard[1]["shares"], 20);
    assert_eq!(heard[1]["price"], 2_000_200);
    assert_eq!(heard[2]["price"], 2_100_200);
    assert_eq!(heard[3]["shares"], 5);
    assert_eq!(heard[3]["reason"], "nothing_left_to_trade");

    let order = json!({
        "number": 1, "symbol": "AAA", "side": "buy", "price": 2_100_200,
        "shares": 30, "open": 0, "filled": 25, "state": "done",
    });
    assert_eq!(
        asha.settled(&body).await,
        json!({"status": "accepted", "order": order})
    );
    let spent = 20 * 2_000_200 + 5 * 2_100_200;
    let browser = asha.portfolio().await["browser"].clone();
    assert_eq!(browser["cash"], GRAND - spent);
    assert_eq!(browser["cash_set_aside"], 0);
    assert_eq!(
        browser["shares"],
        json!([{"symbol": "AAA", "shares": 25, "set_aside": 0}])
    );
    assert_eq!(browser["orders"], json!([]));
    assert_eq!(browser["trades"][0]["price"], 2_100_200);
    assert_eq!(browser["trades"][1]["price"], 2_000_200);
    assert_eq!(browser["trades"][1]["shares"], 20);
    assert_eq!(world.exchange.accepted(asha.account), [click(1)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn sell_now_takes_the_buyers_price() {
    let mut world = World::start().await;
    let asha = world.person(1, "asha").await;
    world.quote("AAA", Side::Sell, 10, 1_000_000);
    let bought = asha.now(1, "AAA", "buy", 10);
    priced(&asha, &bought).await;
    asha.until_portfolio("bought", |p| p["browser"]["shares"][0]["shares"] == 10)
        .await;

    world.quote("AAA", Side::Buy, 4, 990_000);
    let sold = asha.now(2, "AAA", "sell", 10);
    assert_eq!(priced(&asha, &sold).await.0, 202);
    let order = asha.settled(&sold).await["order"].clone();
    assert_eq!(order["price"], 940_500);
    assert_eq!(order["filled"], 4);
    let browser = asha.portfolio().await["browser"].clone();
    assert_eq!(browser["cash"], GRAND - 10 * 1_000_000 + 4 * 990_000);
    assert_eq!(browser["shares"][0]["shares"], 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn trading_now_with_nobody_on_the_other_side_sends_nothing() {
    let mut world = World::start().await;
    let asha = world.person(1, "asha").await;
    world.quote("AAA", Side::Buy, 10, 990_000);
    let buy = asha.now(1, "AAA", "buy", 1);
    let (status, answer) = asha.order(&buy).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(answer["error"], "nobody_to_trade_with");
    let (status, answer) = asha.order(&asha.now(2, "BBB", "sell", 1)).await;
    assert_eq!(
        (status, &answer["error"]),
        (409, &json!("nobody_to_trade_with"))
    );
    let unknown = asha.now(3, "ZZZ", "sell", 1);
    assert_eq!(asha.order(&unknown).await.0, 404);
    assert!(
        !world
            .exchange
            .heard()
            .iter()
            .any(|h| h.starts_with("order"))
    );
    assert_eq!(world.exchange.accepted(asha.account), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limit_order_waits_sets_money_aside_and_can_be_cancelled() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let mut page = asha.listen();
    page.next().unwrap();
    let body = asha.limit(1, "AAA", "buy", 100, 1_500_000);
    assert_eq!(asha.order(&body).await.0, 202);
    let waiting = asha
        .until_portfolio("waiting", |p| {
            p["browser"]["orders"][0]["state"] == "waiting"
        })
        .await;
    assert_eq!(waiting["browser"]["cash"], GRAND);
    assert_eq!(waiting["browser"]["cash_set_aside"], 150_000_000);
    assert_eq!(waiting["browser"]["orders"][0]["open"], 100);
    let account = asha.account;
    assert_eq!(
        world.exchange.balances(account).unwrap().cash.set_aside,
        150_000_000
    );

    assert_eq!(
        asha.cancel("browser", 2).await,
        (200, json!({"status": "not_waiting"}))
    );
    assert_eq!(asha.cancel("browser", 1).await.0, 202);
    page.until(|message| message["what"] == "cancelled" && message["reason"] == "asked");
    assert_eq!(
        asha.cancel("browser", 1).await,
        (200, json!({"status": "not_waiting"}))
    );
    let after = asha.portfolio().await;
    assert_eq!(after["browser"]["cash_set_aside"], 0);
    assert_eq!(after["browser"]["orders"], json!([]));
    let order = asha.settled(&body).await["order"].clone();
    assert_eq!(order["state"], "done");
    assert_eq!(order["filled"], 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_order_is_remembered_as_rejected() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let mut page = asha.listen();
    page.next().unwrap();
    let dear = asha.limit(1, "AAA", "buy", 999_999, 1_000_000);
    assert_eq!(asha.order(&dear).await.0, 202);
    let rejected = json!({"status": "rejected", "reason": "not_enough_money_or_shares"});
    assert_eq!(asha.settled(&dear).await, rejected);
    let note = page.until(|m| m["what"] == "rejected").pop().unwrap();
    assert_eq!(note["click"], click(1));

    let odd = asha.limit(2, "AAA", "buy", 1, 1_000_001);
    assert_eq!(asha.order(&odd).await.0, 202);
    assert_eq!(asha.settled(&odd).await["reason"], "invalid_price");

    let next = asha.limit(3, "AAA", "buy", 1, 1_000_000);
    assert_eq!(asha.order(&next).await.0, 202);
    assert_eq!(asha.settled(&next).await["order"]["number"], 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_click_happens_once_even_after_either_program_restarts() {
    let mut world = World::start().await;
    let asha = world.person(1, "asha").await;
    world.quote("AAA", Side::Sell, 1_000, 1_000_000);
    let body = asha.now(1, "AAA", "buy", 30);
    let (status, _) = priced(&asha, &body).await;
    assert_eq!(status, 202);
    for _ in 0..3 {
        let (status, answer) = asha.order(&body).await;
        assert!(status == 200 || status == 202, "{answer}");
    }
    let first = asha.settled(&body).await;
    assert_eq!(first["order"]["filled"], 30);

    world.restart_service().await;
    assert_eq!(asha.settled(&body).await, first);

    world.exchange.stop();
    eventually("the exchange is missed", async || {
        asha.me().await["exchange"] == "away"
    })
    .await;
    assert_eq!(asha.settled(&body).await, first);
    world.exchange.come_back();
    eventually("the exchange is back", async || {
        asha.me().await["exchange"] == "ready"
    })
    .await;
    assert_eq!(asha.settled(&body).await, first);

    assert_eq!(world.exchange.accepted(asha.account), [click(1)]);
    assert_eq!(asha.portfolio().await["browser"]["shares"][0]["shares"], 30);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_still_on_its_way_is_not_sent_twice() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    world.exchange.hold();
    let body = asha.limit(1, "AAA", "buy", 1, 1_000_000);
    for _ in 0..5 {
        assert_eq!(asha.order(&body).await, (202, json!({"status": "sent"})));
    }
    let other = asha.limit(2, "AAA", "buy", 2, 1_000_000);
    assert_eq!(asha.order(&other).await.0, 202);
    eventually("both have arrived", async || world.exchange.held() >= 2).await;
    assert_eq!(world.exchange.held(), 2);
    world.exchange.release();
    assert_eq!(asha.settled(&body).await["order"]["number"], 1);
    assert_eq!(asha.settled(&other).await["order"]["number"], 2);
    assert_eq!(world.exchange.accepted(asha.account), [click(1), click(2)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn many_clicks_at_once_are_all_placed() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let clicks: Vec<_> = (1..=10)
        .map(|number| {
            let asha = asha.clone();
            tokio::spawn(async move {
                let body = asha.limit(number, "AAA", "buy", 1, 1_000_000);
                assert_eq!(asha.order(&body).await.0, 202);
            })
        })
        .collect();
    for one in clicks {
        one.await.unwrap();
    }
    asha.until_portfolio("all are waiting", |p| {
        p["browser"]["orders"].as_array().unwrap().len() == 10
    })
    .await;
    assert_eq!(world.exchange.accepted(asha.account).len(), 10);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_eleventh_order_in_one_second_is_refused_for_that_person_alone() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let ben = world.person(2, "ben").await;
    let started = std::time::Instant::now();
    for number in 1..=10 {
        let body = asha.limit(number, "AAA", "buy", 1, 1_000_000);
        assert_eq!(asha.order(&body).await.0, 202);
    }
    let body = asha.limit(11, "AAA", "buy", 1, 1_000_000);
    let (status, answer) = asha.order(&body).await;
    assert!(started.elapsed().as_secs() < 1);
    assert_eq!(status, 429, "{answer}");
    assert_eq!(answer["error"], "too_fast");
    assert_eq!(asha.cancel("browser", 1).await.0, 429);
    let repeat = asha.limit(1, "AAA", "buy", 1, 1_000_000);
    assert_eq!(asha.settled(&repeat).await["status"], "accepted");
    let theirs = ben.limit(1, "AAA", "buy", 1, 1_000_000);
    assert_eq!(ben.order(&theirs).await.0, 202);
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    assert_eq!(asha.order(&body).await.0, 202);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_does_not_make_sense_is_refused_before_it_is_sent() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let good = asha.limit(1, "AAA", "buy", 1, 1_000_000);
    let with = |name: &str, value: Value| {
        let mut body = good.clone();
        body[name] = value;
        body
    };
    let bad = [
        with("click", json!("short")),
        with("click", json!("has spaces here")),
        with("click", json!("fourteen chars!")),
        with("side", json!("short")),
        with("shares", json!(0)),
        with("shares", json!(1.5)),
        with("shares", json!(-1)),
        with("price", json!(100.5)),
        with("price", json!("1000000")),
        with("price", Value::Null),
        with("type", json!("now")),
        with("type", json!("market")),
        with("account", json!(1000)),
    ];
    for body in bad {
        let (status, answer) = asha.order(&body).await;
        assert_eq!(status, 400, "{body}: {answer}");
    }
    for symbol in ["aaa", "ZZZ", "TOOLONGSYM", ""] {
        let (status, answer) = asha.order(&with("symbol", json!(symbol))).await;
        assert_eq!(status, 404, "{symbol}: {answer}");
    }
    let (status, _) = asha
        .request(
            reqwest::Method::POST,
            "/api/orders",
            Some("x".repeat(5_000)),
        )
        .await;
    assert_eq!(status, 400);
    assert!(
        !world
            .exchange
            .heard()
            .iter()
            .any(|h| h.starts_with("order"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_that_does_not_read_holds_nobody_up() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let ben = world.person(2, "ben").await;
    let _asleep = asha.listen();
    let mut awake = ben.listen();
    awake.next().unwrap();
    let bot = asha.account;
    for number in 1..=3_000 {
        let order = enter(number, "AAA", Side::Buy, 1, 100, TimeInForce::Ioc);
        world.exchange.send(bot, order);
    }
    asha.until_portfolio("all are heard", |p| p["exchange"] == "ready")
        .await;
    let body = ben.limit(1, "AAA", "buy", 1, 1_000_000);
    assert_eq!(ben.order(&body).await.0, 202);
    awake.until(|message| message["what"] == "accepted");
    assert_eq!(ben.settled(&body).await["status"], "accepted");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_so_many_pages_may_listen_at_once() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let pages: Vec<_> = (0..8).map(|_| asha.listen()).collect();
    assert_eq!(asha.try_listen(&asha.origin, &asha.cookie).err(), Some(429));
    drop(pages);
    eventually("a place is free", async || {
        asha.try_listen(&asha.origin, &asha.cookie).is_ok()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_trade_with_yourself_cancels_the_older_order() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    world.exchange.send(
        MAKER,
        enter(1, "AAA", Side::Sell, 10, 1_000_000, TimeInForce::Day),
    );
    world.exchange.send(
        OTHER_MAKER,
        enter(1, "BBB", Side::Sell, 10, 1_000_000, TimeInForce::Day),
    );
    let first = asha.limit(1, "AAA", "buy", 10, 1_000_000);
    assert_eq!(asha.order(&first).await.0, 202);
    assert_eq!(asha.settled(&first).await["order"]["filled"], 10);
    let mut page = asha.listen();
    page.next().unwrap();
    let sell = asha.limit(2, "AAA", "sell", 5, 2_000_000);
    assert_eq!(asha.order(&sell).await.0, 202);
    asha.settled(&sell).await;
    let buy = asha.limit(3, "AAA", "buy", 5, 2_000_000);
    assert_eq!(asha.order(&buy).await.0, 202);
    let note = page.until(|m| m["what"] == "cancelled").pop().unwrap();
    assert_eq!(note["number"], 2);
    assert_eq!(note["reason"], "would_trade_with_yourself");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_that_falls_behind_is_told_to_read_the_portfolio_again() {
    const ORDERS: u32 = 6_000;
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let mut page = asha.listen_with_little_room().await;
    page.next().unwrap();
    for number in 1..=ORDERS {
        let order = enter(number, "AAA", Side::Buy, 1, 10_000, TimeInForce::Day);
        world.exchange.send(asha.account, order);
    }
    asha.until_portfolio("every order, with the page not reading", |p| {
        p["browser"]["orders"].as_array().unwrap().len() == ORDERS as usize
    })
    .await;
    page.until(|m| m["type"] == "refresh");
}
