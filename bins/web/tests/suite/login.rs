use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::github::CLIENT_ID;
use crate::harness::{Person, World, set_cookie, value_of};

const GRAND: u64 = 1_000_000_000;

struct Started {
    cookie: String,
    state: String,
    github: String,
    callback: String,
}

async fn start_login(world: &World, person: &Person) -> Started {
    let start = person
        .client
        .get(format!("{}/auth/login", world.url))
        .send()
        .await
        .unwrap();
    assert_eq!(start.status(), 303);
    let cookie = value_of(&set_cookie(&start, "openbell_login").unwrap());
    let github = start.headers()["location"].to_str().unwrap().to_owned();
    let back = person.client.get(&github).send().await.unwrap();
    let callback = back.headers()["location"].to_str().unwrap().to_owned();
    let state = cookie.split_once('=').unwrap().1.to_owned();
    Started {
        cookie,
        state,
        github,
        callback,
    }
}

async fn finish(person: &Person, url: &str, cookie: &str) -> (String, Option<String>) {
    let response = person
        .client
        .get(url)
        .header("cookie", cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 303);
    let session = set_cookie(&response, "openbell_session");
    let page = response.headers()["location"].to_str().unwrap();
    let page = page.strip_prefix(&person.origin).unwrap().to_owned();
    (page, session)
}

fn not_logged_in(why: &str) -> (String, Option<String>) {
    (format!("/login-failed?why={why}"), None)
}

fn nobody_joined(world: &World) {
    assert_eq!(world.database.query("SELECT count(*) FROM people"), "0");
    assert_eq!(world.database.query("SELECT count(*) FROM logins"), "0");
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_in_with_github_opens_an_account_with_play_money() {
    let world = World::start().await;
    world.github.next_user(42, "asha");
    let mut asha = Person::new(&world.url, &world.origin());

    let start = asha
        .client
        .get(format!("{}/auth/login", world.url))
        .send()
        .await
        .unwrap();
    let login_cookie = set_cookie(&start, "openbell_login").unwrap();
    for attribute in ["HttpOnly", "SameSite=Lax", "Path=/", "Max-Age=600"] {
        assert!(login_cookie.contains(attribute), "{login_cookie}");
    }
    let github = start.headers()["location"].to_str().unwrap().to_owned();
    let back = asha.client.get(github).send().await.unwrap();
    let callback = back.headers()["location"].to_str().unwrap().to_owned();
    let response = asha
        .client
        .get(callback)
        .header("cookie", value_of(&login_cookie))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 303);
    assert_eq!(
        response.headers()["location"],
        format!("{}/", world.origin())
    );
    let session = set_cookie(&response, "openbell_session").unwrap();
    for attribute in ["HttpOnly", "SameSite=Lax", "Path=/", "Max-Age=604800"] {
        assert!(session.contains(attribute), "{session}");
    }
    assert!(!session.contains("Secure"), "{session}");
    let cleared = set_cookie(&response, "openbell_login").unwrap();
    assert!(cleared.contains("Max-Age=0"), "{cleared}");
    asha.cookie = value_of(&session);
    asha.ready().await;

    let asked = &world.github.asked()[0];
    assert_eq!(asked["client_id"], CLIENT_ID);
    assert_eq!(asked["code_challenge_method"], "S256");
    assert_eq!(
        asked["redirect_uri"],
        format!("{}/auth/callback", world.origin())
    );
    assert!(!asked.contains_key("scope"));
    assert!(!asked.contains_key("client_secret"));
    assert!(!asked.contains_key("code_verifier"));

    let me = asha.me().await;
    assert_eq!(me["username"], "asha");
    assert_eq!(me["key"], false);
    assert_eq!(me["bot_account"], Value::Null);
    assert_eq!(asha.account % 2, 0);
    assert!((1_000..=999_999).contains(&asha.account));
    let portfolio = asha.portfolio().await;
    assert_eq!(
        portfolio["browser"],
        json!({
            "account": asha.account,
            "cash": GRAND,
            "cash_set_aside": 0,
            "shares": [],
            "orders": [],
            "trades": [],
        })
    );
    assert_eq!(portfolio["bot"], Value::Null);

    let token = asha.cookie.split_once('=').unwrap().1;
    let stored = world
        .database
        .query("SELECT encode(token_hash, 'hex') FROM logins");
    let hash: String = Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(stored, hash);
    let everything = world
        .database
        .query("SELECT people::text FROM people UNION ALL SELECT logins::text FROM logins");
    for secret in world.github.secrets() {
        assert!(!everything.contains(&secret), "{everything}");
    }
    assert!(!everything.contains(token), "{everything}");
    assert!(!everything.contains("example.invalid"), "{everything}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_login_keeps_the_account_and_takes_the_new_name() {
    let world = World::start().await;
    let first = world.person(7, "old-name").await;
    let second = world.person(7, "new-name").await;
    assert_eq!(first.account, second.account);
    assert_ne!(first.cookie, second.cookie);
    assert_eq!(second.me().await["username"], "new-name");
    assert_eq!(world.database.query("SELECT count(*) FROM people"), "1");
    let joins = world
        .exchange
        .heard()
        .iter()
        .filter(|heard| heard.starts_with("join"))
        .count();
    assert_eq!(joins, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_missing_or_reused_state_logs_nobody_in() {
    let world = World::start().await;
    world.github.next_user(42, "asha");
    let asha = Person::new(&world.url, &world.origin());
    let one = start_login(&world, &asha).await;
    let two = start_login(&world, &asha).await;
    assert_ne!(one.state, two.state);

    let wrong = one.callback.replace(&one.state, &two.state);
    let missing = format!("{}/auth/callback?code=code-1", world.url);
    let made_up = format!("{}/auth/callback?code=code-1&state=made-up", world.url);
    for (url, cookie) in [
        (wrong.as_str(), one.cookie.as_str()),
        (missing.as_str(), one.cookie.as_str()),
        (one.callback.as_str(), ""),
        (one.callback.as_str(), two.cookie.as_str()),
        (made_up.as_str(), "openbell_login=made-up"),
    ] {
        let end = finish(&asha, url, cookie).await;
        assert_eq!(end, not_logged_in("login_failed"), "{url} with {cookie}");
    }
    nobody_joined(&world);

    let (page, session) = finish(&asha, &one.callback, &one.cookie).await;
    assert_eq!(page, "/");
    assert!(session.is_some());
    let back = asha.client.get(&one.github).send().await.unwrap();
    let fresh_code = back.headers()["location"].to_str().unwrap();
    assert_ne!(fresh_code, one.callback);
    let end = finish(&asha, fresh_code, &one.cookie).await;
    assert_eq!(end, not_logged_in("login_failed"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_or_a_bad_code_logs_nobody_in() {
    let world = World::start().await;
    world.github.next_user(42, "asha");
    let asha = Person::new(&world.url, &world.origin());

    world.github.refuse(true);
    let refused = start_login(&world, &asha).await;
    assert!(refused.callback.contains("error=access_denied"));
    let end = finish(&asha, &refused.callback, &refused.cookie).await;
    assert_eq!(end, not_logged_in("login_failed"));

    world.github.refuse(false);
    let started = start_login(&world, &asha).await;
    let bad = format!(
        "{}/auth/callback?code=code-99&state={}",
        world.url, started.state
    );
    let end = finish(&asha, &bad, &started.cookie).await;
    assert_eq!(end, not_logged_in("login_failed"));
    nobody_joined(&world);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_the_database_cannot_save_ends_on_a_page() {
    let world = World::start().await;
    world.github.next_user(42, "asha");
    let asha = Person::new(&world.url, &world.origin());
    let started = start_login(&world, &asha).await;
    world.database.query("ALTER TABLE logins RENAME TO moved");
    let end = finish(&asha, &started.callback, &started.cookie).await;
    assert_eq!(end, not_logged_in("broken"));
}

#[tokio::test(flavor = "multi_thread")]
async fn one_browser_cannot_use_the_code_started_by_another() {
    let world = World::start().await;
    world.github.next_user(42, "attacker");
    let attacker = Person::new(&world.url, &world.origin());
    let theirs = start_login(&world, &attacker).await;
    let victim = Person::new(&world.url, &world.origin());
    let own = start_login(&world, &victim).await;

    let code = theirs.callback.split("code=").nth(1).unwrap();
    let code = code.split('&').next().unwrap();
    let swapped = format!(
        "{}/auth/callback?code={code}&state={}",
        world.url, own.state
    );
    let end = finish(&victim, &swapped, &own.cookie).await;
    assert_eq!(end, not_logged_in("login_failed"));
    nobody_joined(&world);
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_out_ends_the_session_and_closes_its_pages() {
    let world = World::start().await;
    let first = world.person(42, "asha").await;
    let second = world.person(42, "asha").await;
    let mut closing = first.listen();
    let mut staying = second.listen();
    assert_eq!(closing.next().unwrap()["type"], "exchange");
    assert_eq!(staying.next().unwrap()["type"], "exchange");

    let response = first
        .client
        .post(format!("{}/auth/logout", world.url))
        .header("cookie", &first.cookie)
        .header("origin", &first.origin)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    let cleared = set_cookie(&response, "openbell_session").unwrap();
    assert!(cleared.contains("Max-Age=0"), "{cleared}");

    assert_eq!(first.get("/api/me").await.0, 401);
    assert_eq!(second.get("/api/me").await.0, 200);
    assert_eq!(closing.next(), None);
    world.exchange.new_day();
    staying.until(|message| message["status"] == "ready" && message["day"] != second.day);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_expires_and_its_pages_are_closed() {
    let world = World::with(|settings| settings["session_seconds"] = json!(2)).await;
    let asha = world.person(42, "asha").await;
    let mut page = asha.listen();
    page.next().unwrap();
    assert_eq!(page.next(), None);
    assert_eq!(asha.get("/api/me").await.0, 401);
    assert_eq!(asha.get("/api/portfolio").await.0, 401);

    let again = world.person(42, "asha").await;
    assert_eq!(again.get("/api/me").await.0, 200);
    assert_eq!(world.database.query("SELECT count(*) FROM logins"), "1");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_more_than_a_thousand_people_can_join() {
    let world = World::start().await;
    let early = world.person(1, "early").await;
    world.database.query(
        "INSERT INTO people (github_id, username, account) \
         SELECT n + 100, 'x', 2000 + 2 * n FROM generate_series(1, 998) AS n",
    );
    world.person(2, "thousandth").await;
    assert_eq!(world.database.query("SELECT count(*) FROM people"), "1000");

    world.github.next_user(3, "late");
    let late = Person::new(&world.url, &world.origin());
    let started = start_login(&world, &late).await;
    let end = finish(&late, &started.callback, &started.cookie).await;
    assert_eq!(end, not_logged_in("full"));
    assert_eq!(world.database.query("SELECT count(*) FROM people"), "1000");
    assert_eq!(world.person(1, "early").await.account, early.account);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_public_address_gets_secure_cookies() {
    let world = World::with(|settings| {
        settings["origin"] = json!("https://openbell.example");
    })
    .await;
    let person = Person::new(&world.url, &world.origin());
    let start = person
        .client
        .get(format!("{}/auth/login", world.url))
        .send()
        .await
        .unwrap();
    let cookie = set_cookie(&start, "openbell_login").unwrap();
    assert!(cookie.ends_with("; Secure"), "{cookie}");
    let (status, _) = person.request(Method::GET, "/api/me", None).await;
    assert_eq!(status, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_person_finishing_many_logins_at_once_gets_one_account() {
    let world = World::start().await;
    world.github.next_user(7, "asha");
    let mut logins = Vec::new();
    for _ in 0..8 {
        let person = Person::new(&world.url, &world.origin());
        let started = start_login(&world, &person).await;
        logins.push((person, started));
    }
    let finishing: Vec<_> = logins
        .into_iter()
        .map(|(person, started)| {
            tokio::spawn(async move { finish(&person, &started.callback, &started.cookie).await })
        })
        .collect();
    for login in finishing {
        let (page, session) = login.await.unwrap();
        assert_eq!(page, "/");
        assert!(session.is_some());
    }
    assert_eq!(world.database.query("SELECT count(*) FROM people"), "1");
    assert_eq!(world.database.query("SELECT count(*) FROM logins"), "8");
}
