use openbell_protocol::itch::Side;
use openbell_protocol::ouch::TimeInForce;
use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::harness::{Person, World, enter, eventually};

async fn make(person: &Person) -> String {
    let (status, made) = person.post("/api/key", &json!({})).await;
    assert_eq!(status, 201, "{made}");
    assert_eq!(made["username"], (person.account + 1).to_string());
    made["key"].as_str().unwrap().to_owned()
}

async fn ready(person: &Person) {
    eventually("the exchange is ready", async || {
        person.me().await["exchange"] == "ready"
    })
    .await;
}

async fn away(person: &Person) {
    eventually("the exchange is missed", async || {
        person.me().await["exchange"] == "away"
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_is_shown_once_stored_as_a_hash_and_can_be_replaced_or_switched_off() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let bot = asha.account + 1;
    let first = make(&asha).await;
    assert_eq!(first.len(), 10);
    assert!(
        first
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()),
        "{first}"
    );
    let portfolio = asha
        .until_portfolio("the bot account", |p| !p["bot"].is_null())
        .await;
    assert_eq!(portfolio["bot"]["cash"], 1_000_000_000);
    assert_eq!(portfolio["bot"]["account"], bot);
    eventually("the bot can log in", async || {
        world.exchange.lets_in(bot, &first)
    })
    .await;
    let hash: String = Sha256::digest(first.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let stored = world.database.query("SELECT people::text FROM people");
    assert!(stored.contains(&hash), "{stored}");
    assert!(!stored.contains(&first), "{stored}");
    let me = asha.me().await;
    assert_eq!(me["key"], true);
    assert_eq!(me["bot_account"], bot);
    assert!(!me.to_string().contains(&first));

    let second = make(&asha).await;
    assert_ne!(first, second);
    eventually("the new key works", async || {
        world.exchange.lets_in(bot, &second)
    })
    .await;
    assert!(!world.exchange.lets_in(bot, &first));

    world.exchange.send(
        bot,
        enter(1, "AAA", Side::Buy, 9, 1_000_000, TimeInForce::Day),
    );
    assert_eq!(asha.request(Method::DELETE, "/api/key", None).await.0, 204);
    eventually("the key is off", async || {
        !world.exchange.lets_in(bot, &second)
    })
    .await;
    assert_eq!(
        world.exchange.heard().last().unwrap(),
        &format!("key off {bot}")
    );
    let after = asha.portfolio().await;
    assert_eq!(after["bot"]["orders"][0]["open"], 9);
    assert_eq!(asha.me().await["key"], false);
    assert_eq!(asha.me().await["bot_account"], bot);

    assert_eq!(asha.cancel("bot", 1).await.0, 202);
    asha.until_portfolio("cancelled", |p| p["bot"]["orders"] == json!([]))
        .await;
    assert_eq!(world.exchange.balances(bot).unwrap().cash.set_aside, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_connection_gets_the_missing_accounts_then_all_keys_then_keys_ready() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let ben = world.person(2, "ben").await;
    let cleo = world.person(3, "cleo").await;
    let asha_key = make(&asha).await;
    let ben_key = make(&ben).await;
    let cleo_key = make(&cleo).await;
    eventually("all are there", async || {
        world.exchange.lets_in(cleo.account + 1, &cleo_key)
    })
    .await;
    assert_eq!(cleo.request(Method::DELETE, "/api/key", None).await.0, 204);
    eventually("the key is off", async || {
        !world.exchange.lets_in(cleo.account + 1, &cleo_key)
    })
    .await;

    world.exchange.forget_heard();
    world.exchange.stop();
    away(&asha).await;
    world.exchange.come_back();
    eventually("ready again", async || world.exchange.keys_ready()).await;
    ready(&asha).await;
    let heard = world.exchange.heard();
    let mut bots = [asha.account + 1, ben.account + 1];
    bots.sort_unstable();
    let expected = bots.map(|bot| format!("key {bot}"));
    assert_eq!(heard[..2], expected, "{heard:?}");
    assert_eq!(heard[2], "keys ready");
    assert_eq!(heard.len(), 3, "{heard:?}");
    assert!(world.exchange.lets_in(asha.account + 1, &asha_key));
    assert!(world.exchange.lets_in(ben.account + 1, &ben_key));
}

#[tokio::test(flavor = "multi_thread")]
async fn accounts_made_while_the_exchange_is_away_are_opened_when_it_returns() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    world.exchange.stop();
    away(&asha).await;

    let key = make(&asha).await;
    world.github.next_user(2, "ben");
    let mut ben = Person::new(&world.url, &world.origin());
    ben.log_in().await;
    let portfolio = ben.portfolio().await;
    assert_eq!(portfolio["exchange"], "away");
    assert_eq!(portfolio["browser"], Value::Null);
    let ben_account = u32::try_from(ben.me().await["browser_account"].as_u64().unwrap()).unwrap();
    assert!(world.exchange.balances(ben_account).is_none());
    assert!(world.exchange.balances(asha.account + 1).is_none());
    world.exchange.forget_heard();

    world.exchange.come_back();
    ben.ready().await;
    eventually("the key arrives", async || {
        world.exchange.lets_in(asha.account + 1, &key)
    })
    .await;
    assert_eq!(
        world.exchange.balances(ben_account).unwrap().cash.total,
        1_000_000_000
    );
    let heard = world.exchange.heard();
    let position = |wanted: String| heard.iter().position(|h| *h == wanted).unwrap();
    assert!(position(format!("join {}", asha.account + 1)) < position("keys ready".to_owned()));
    assert!(position(format!("join {ben_account}")) < position("keys ready".to_owned()));
    assert_eq!(heard.iter().filter(|h| h.starts_with("join")).count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_saved_just_before_a_crash_is_opened_on_the_next_connection() {
    let mut world = World::start().await;
    let asha = world.person(1, "asha").await;
    world.stop_service();
    world.database.query(&format!(
        "UPDATE people SET has_bot = true WHERE account = {}",
        asha.account
    ));
    assert!(world.exchange.balances(asha.account + 1).is_none());
    world.start_service().await;
    asha.until_portfolio("the bot account", |p| !p["bot"].is_null())
        .await;
    assert_eq!(
        world
            .exchange
            .balances(asha.account + 1)
            .unwrap()
            .cash
            .total,
        1_000_000_000
    );
}
