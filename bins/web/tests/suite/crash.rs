use std::collections::BTreeMap;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openbell_protocol::itch::Side;
use reqwest::Method;
use serde_json::Value;

use crate::exchange::Exchange;
use crate::github::GitHub;
use crate::harness::{PATIENCE, Person, click, config, enter, eventually, free_port};
use crate::postgres::Database;

const ROUNDS: u32 = 8;

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }
}

struct Program {
    file: tempfile::NamedTempFile,
    child: Option<Child>,
    said: Arc<Mutex<String>>,
}

impl Program {
    fn new(settings: &Value) -> Self {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), settings.to_string()).unwrap();
        Self {
            file,
            child: None,
            said: Arc::default(),
        }
    }

    fn start(&mut self) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_openbell-web"))
            .arg("--config")
            .arg(self.file.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let pipes: [Box<dyn Read + Send>; 2] = [
            Box::new(child.stdout.take().unwrap()),
            Box::new(child.stderr.take().unwrap()),
        ];
        for mut pipe in pipes {
            let said = Arc::clone(&self.said);
            std::thread::spawn(move || {
                let mut chunk = [0; 1024];
                while let Ok(read @ 1..) = pipe.read(&mut chunk) {
                    said.lock()
                        .unwrap()
                        .push_str(&String::from_utf8_lossy(&chunk[..read]));
                }
            });
        }
        self.child = Some(child);
    }

    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }

    fn said(&self) -> String {
        self.said.lock().unwrap().clone()
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        self.kill();
    }
}

async fn answers(url: &str) {
    let client = reqwest::Client::new();
    let url = format!("{url}/api/me");
    eventually("the program answers", async || {
        client.get(&url).send().await.is_ok()
    })
    .await;
}

async fn send(person: &Person, body: &Value) -> Option<(u16, Value)> {
    let response = person
        .client
        .request(Method::POST, format!("{}/api/orders", person.url))
        .header("cookie", &person.cookie)
        .header("origin", &person.origin)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .ok()?;
    let status = response.status().as_u16();
    let text = response.text().await.ok()?;
    Some((status, serde_json::from_str(&text).ok()?))
}

#[tokio::test(flavor = "multi_thread")]
async fn killing_the_service_loses_no_confirmed_click_and_repeats_none() {
    let database = Database::new();
    let github = GitHub::start().await;
    let exchange = Exchange::start();
    let port = free_port();
    let settings = config(port, &database, &github, &exchange);
    let mut program = Program::new(&settings);
    program.start();
    let url = format!("http://127.0.0.1:{port}");
    answers(&url).await;
    let mut people = Vec::new();
    for (id, name) in [(1, "asha"), (2, "ben"), (3, "cleo")] {
        github.next_user(id, name);
        let mut person = Person::new(&url, &url);
        person.log_in().await;
        person.ready().await;
        people.push(person);
    }
    exchange.send(
        crate::exchange::MAKER,
        enter(
            1,
            "AAA",
            Side::Sell,
            500_000,
            1_000_000,
            openbell_protocol::ouch::TimeInForce::Day,
        ),
    );

    let seed = std::env::var("OPENBELL_CRASH_SEED")
        .ok()
        .and_then(|seed| seed.parse().ok())
        .unwrap_or_else(|| u64::from(std::process::id()).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let rounds = std::env::var("OPENBELL_CRASH_ROUNDS")
        .ok()
        .and_then(|rounds| rounds.parse().ok())
        .unwrap_or(ROUNDS);
    println!("seed {seed}, {rounds} kills");
    let mut random = Random(seed);
    let mut number = 0;
    let mut confirmed: BTreeMap<(usize, u64), Value> = BTreeMap::new();
    let mut unconfirmed: Vec<(usize, Value, u64)> = Vec::new();

    for round in 0..rounds {
        let kill_after = Duration::from_millis(random.below(250));
        let started = Instant::now();
        let mut sent = 0;
        while started.elapsed() < kill_after && sent < 8 {
            let who = usize::try_from(random.below(3)).unwrap();
            number += 1;
            sent += 1;
            let body = if random.below(2) == 0 {
                people[who].now(number, "AAA", "buy", 1)
            } else {
                people[who].limit(number, "AAA", "buy", 1, 500_000)
            };
            unconfirmed.push((who, body, number));
            let at = usize::try_from(random.below(unconfirmed.len() as u64)).unwrap();
            let (who, body, id) = unconfirmed[at].clone();
            let delay = Duration::from_micros(random.below(20_000));
            let person = people[who].clone();
            let sending = tokio::spawn(async move {
                let first = send(&person, &body).await;
                tokio::time::sleep(delay).await;
                send(&person, &body).await.or(first)
            });
            if random.below(3) == 0 {
                tokio::time::sleep(Duration::from_micros(random.below(8_000))).await;
                program.kill();
            }
            if let Ok(Some((200, answer))) = sending.await {
                confirmed.insert((who, id), answer);
                unconfirmed.retain(|one| one.2 != id);
            }
            if program.child.is_none() {
                break;
            }
        }
        program.kill();
        if round % 3 == 2 {
            exchange.stop();
            exchange.come_back();
        }
        program.start();
        answers(&url).await;
        for person in &mut people {
            person.ready().await;
        }
    }

    for (who, body, id) in unconfirmed {
        let started = Instant::now();
        let answer = loop {
            match send(&people[who], &body).await {
                Some((200, answer)) => break answer,
                other => assert!(started.elapsed() < PATIENCE, "{body}: {other:?}"),
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        };
        confirmed.insert((who, id), answer);
    }

    assert_eq!(confirmed.len() as u64, number);
    for (&(who, id), answer) in &confirmed {
        assert_eq!(answer["status"], "accepted", "{id}: {answer}");
        let body = people[who].limit(id, "AAA", "buy", 1, 500_000);
        let (status, again) = send(&people[who], &body).await.unwrap();
        assert_eq!(status, 200, "{again}");
        assert_eq!(&again["order"]["number"], &answer["order"]["number"]);
    }
    for (who, person) in people.iter().enumerate() {
        let mut expected: Vec<String> = confirmed
            .keys()
            .filter(|key| key.0 == who)
            .map(|key| click(key.1))
            .collect();
        let mut carried_out = exchange.accepted(person.account);
        expected.sort();
        carried_out.sort();
        assert_eq!(carried_out, expected, "seed {seed}");
    }
    assert_eq!(exchange.violations(), Vec::<String>::new());

    let said = program.said();
    assert!(said.contains("listening on http://127.0.0.1:"), "{said}");
    let mut secrets = github.secrets();
    secrets.extend(people.iter().map(|person| person.cookie.clone()));
    secrets.extend(
        people
            .iter()
            .map(|person| person.cookie.split_once('=').unwrap().1.to_owned()),
    );
    secrets.extend(["doorsecret", "feedsecret"].map(str::to_owned));
    for secret in secrets {
        assert!(!said.contains(&secret), "{said}");
    }
}

#[test]
fn a_missing_or_broken_config_stops_the_program_without_showing_it() {
    let run = |arguments: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_openbell-web"))
            .args(arguments)
            .output()
            .unwrap();
        assert!(!output.status.success());
        String::from_utf8(output.stderr).unwrap()
    };
    assert!(run(&[]).starts_with("usage:"));
    assert!(run(&["--config", "a", "b"]).starts_with("usage:"));
    assert!(run(&["--config", "/no/such/file"]).contains("cannot read"));
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), r#"{"port": "hidden-value"}"#).unwrap();
    let said = run(&["--config", file.path().to_str().unwrap()]);
    assert!(said.contains("line 1"), "{said}");
    assert!(!said.contains("hidden-value"), "{said}");
}
