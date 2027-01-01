use openbell_protocol::itch::Side;
use openbell_protocol::ouch::TimeInForce;
use reqwest::Method;
use serde_json::{Value, json};

use crate::harness::{Person, World, click, enter, eventually, read};

#[tokio::test(flavor = "multi_thread")]
async fn one_person_cannot_read_or_touch_anothers_account() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let mallory = world.person(2, "mallory").await;
    let (_, key) = asha.post("/api/key", &json!({})).await;
    asha.until_portfolio("the bot account", |p| !p["bot"].is_null())
        .await;
    let bot = asha.account + 1;
    let waiting = asha.limit(1, "AAA", "buy", 7, 1_000_000);
    assert_eq!(asha.order(&waiting).await.0, 202);
    asha.settled(&waiting).await;
    world.exchange.send(
        bot,
        enter(1, "AAA", Side::Buy, 9, 1_000_000, TimeInForce::Day),
    );
    let before = asha
        .until_portfolio("both wait", |p| {
            p["browser"]["orders"][0]["open"] == 7 && p["bot"]["orders"][0]["open"] == 9
        })
        .await;

    let mut page = mallory.listen();
    page.next().unwrap();
    for whose in ["browser", "bot"] {
        let (status, answer) = mallory.cancel(whose, 1).await;
        assert_eq!((status, &answer["status"]), (200, &json!("not_waiting")));
    }
    for account in [
        json!(asha.account),
        json!(bot),
        json!(asha.account.to_string()),
    ] {
        let body = json!({"day": mallory.day, "account": account, "order": 1});
        assert_eq!(mallory.post("/api/cancel", &body).await.0, 400);
    }
    for extra in ["account", "browser_account", "github_id", "username"] {
        let mut cancel = json!({"day": mallory.day, "account": "browser", "order": 1});
        cancel[extra] = json!(asha.account);
        assert_eq!(mallory.post("/api/cancel", &cancel).await.0, 400);
        let mut order = mallory.limit(9, "AAA", "buy", 1, 1_000_000);
        order[extra] = json!(asha.account);
        assert_eq!(mallory.order(&order).await.0, 400);
    }
    let paths = [
        format!("/api/portfolio?account={}", asha.account),
        format!("/api/me?account={}", asha.account),
    ];
    for path in paths {
        let (status, answer) = mallory.get(&path).await;
        assert_eq!(status, 200);
        assert!(!answer.to_string().contains(&asha.account.to_string()));
        assert!(!answer.to_string().contains("asha"));
    }
    let mine = mallory.limit(1, "AAA", "buy", 2, 1_000_000);
    assert_eq!(mallory.order(&mine).await.0, 202);
    assert_eq!(mallory.settled(&mine).await["order"]["shares"], 2);
    let (status, made) = mallory.post("/api/key", &json!({})).await;
    assert_eq!(status, 201);
    assert_eq!(made["username"], (mallory.account + 1).to_string());
    assert_eq!(
        mallory.request(Method::DELETE, "/api/key", None).await.0,
        204
    );

    assert_eq!(asha.portfolio().await, before);
    assert_eq!(asha.me().await["key"], true);
    eventually("the exchange heard it all", async || {
        world.exchange.keys_ready()
    })
    .await;
    assert!(world.exchange.lets_in(bot, key["key"].as_str().unwrap()));

    let accepted = page.until(|m| m["what"] == "accepted");
    assert_eq!(accepted.len(), 1, "{accepted:?}");
    assert_eq!(accepted[0]["click"], click(1));
    assert_eq!(accepted[0]["order"]["shares"], 2);
}

async fn every_change(person: &Person) -> Vec<(Method, &'static str, Option<String>)> {
    let cancel = json!({"day": person.day, "account": "browser", "order": 1});
    let order = person.limit(50, "AAA", "buy", 1, 1_000_000);
    vec![
        (Method::POST, "/api/orders", Some(order.to_string())),
        (Method::POST, "/api/cancel", Some(cancel.to_string())),
        (Method::POST, "/api/key", None),
        (Method::DELETE, "/api/key", None),
        (Method::POST, "/auth/logout", None),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_are_accepted_only_from_our_own_origin() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let port = world.url.rsplit(':').next().unwrap();
    let others = [
        None,
        Some("null".to_owned()),
        Some("http://evil.example".to_owned()),
        Some(format!("http://localhost:{port}")),
        Some(format!("https://127.0.0.1:{port}")),
        Some(format!("{}.evil.example", world.origin())),
        Some(format!("{}/", world.origin())),
    ];
    for origin in others {
        for (method, path, body) in every_change(&asha).await {
            let mut request = asha
                .client
                .request(method.clone(), format!("{}{path}", world.url))
                .header("cookie", &asha.cookie);
            if let Some(origin) = &origin {
                request = request.header("origin", origin);
            }
            if let Some(body) = body {
                request = request
                    .header("content-type", "application/json")
                    .body(body);
            }
            let (status, answer) = read(request.send().await.unwrap()).await;
            assert_eq!(status, 403, "{method} {path} from {origin:?}: {answer}");
        }
        let given = origin.as_deref().unwrap_or("");
        assert_eq!(asha.try_listen(given, &asha.cookie).err(), Some(403));
    }
    assert_eq!(asha.me().await["key"], false);
    assert!(
        !world
            .exchange
            .heard()
            .iter()
            .any(|h| h.starts_with("order"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_works_without_a_session() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    for cookie in [
        "",
        "openbell_session=",
        "openbell_session=guess",
        &format!("{}x", asha.cookie),
        &asha.cookie.replace("openbell_session", "openbell_login"),
    ] {
        let mut stranger = asha.clone();
        cookie.clone_into(&mut stranger.cookie);
        for (method, path, body) in every_change(&stranger).await {
            let (status, answer) = stranger.request(method.clone(), path, body).await;
            assert_eq!(status, 401, "{method} {path} with {cookie}: {answer}");
        }
        for path in ["/api/me", "/api/portfolio"] {
            let (status, answer) = stranger.get(path).await;
            assert_eq!(status, 401, "{path} with {cookie}: {answer}");
            assert_eq!(answer["error"], "not_logged_in");
        }
        assert_eq!(
            stranger.try_listen(&asha.origin, cookie).err(),
            Some(401),
            "{cookie}"
        );
    }
    assert_eq!(asha.me().await["username"], "asha");
}

#[tokio::test(flavor = "multi_thread")]
async fn keys_cannot_be_made_faster_than_orders() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let started = std::time::Instant::now();
    for _ in 0..5 {
        assert_eq!(asha.post("/api/key", &json!({})).await.0, 201);
        assert_eq!(asha.request(Method::DELETE, "/api/key", None).await.0, 204);
    }
    let made = asha.post("/api/key", &json!({})).await.0;
    let dropped = asha.request(Method::DELETE, "/api/key", None).await.0;
    assert!(started.elapsed().as_secs() < 1);
    assert_eq!((made, dropped), (429, 429));
    assert_eq!(asha.me().await["key"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_are_not_to_be_kept_by_the_browser() {
    let world = World::start().await;
    let asha = world.person(1, "asha").await;
    let response = asha
        .client
        .post(format!("{}/api/key", world.url))
        .header("cookie", &asha.cookie)
        .header("origin", &asha.origin)
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(
        asha.get("/api/nothing").await,
        (404, Value::String(String::new()))
    );
}
