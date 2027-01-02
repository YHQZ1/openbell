use std::io::Write;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use openbell_protocol::status::{Role, Status};
use openbell_web::machines::Watch;
use reqwest::Client;
use serde_json::{Value, json};

use crate::harness::{World, eventually};

const A: usize = 0;
const B: usize = 1;
const C: usize = 2;

fn says(machine: usize, role: Role, term: u64, saved: u64) -> Status {
    Status {
        machine,
        role,
        term,
        saved,
        confirmed: saved,
    }
}

struct Timeline {
    watch: Watch,
    began: Instant,
}

impl Timeline {
    fn new() -> Self {
        Self {
            watch: Watch::default(),
            began: Instant::now(),
        }
    }

    fn at(&mut self, millis: u64, status: Status) {
        self.answer(millis, status.machine, Some(status));
    }

    fn silent(&mut self, millis: u64, machine: usize) {
        self.answer(millis, machine, None);
    }

    fn answer(&mut self, millis: u64, machine: usize, status: Option<Status>) {
        let now = self.began + Duration::from_millis(millis);
        self.watch.hear(machine, status, now, 1_000_000 + millis);
    }

    fn states(&self) -> Vec<String> {
        self.watch.view()["machines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|machine| machine["state"].as_str().unwrap().to_owned())
            .collect()
    }

    fn takeover(&self) -> Value {
        self.watch.view()["takeover"].clone()
    }

    fn trading(&self) -> bool {
        self.watch.view()["trading"].as_bool().unwrap()
    }

    fn led_by_a(term: u64) -> Self {
        let mut timeline = Self::new();
        timeline.at(0, says(A, Role::Trading, term, 100));
        timeline.at(0, says(B, Role::Following, term, 100));
        timeline.at(0, says(C, Role::Following, term, 90));
        timeline
    }
}

#[test]
fn each_machine_is_shown_with_what_it_said_and_how_far_behind_the_leader_it_is() {
    let timeline = Timeline::led_by_a(3);

    assert_eq!(
        timeline.watch.view(),
        json!({
            "watching": true,
            "trading": true,
            "machines": [
                {"name": "A", "state": "leader", "term": 3, "saved": 100, "confirmed": 100, "behind": 0},
                {"name": "B", "state": "follower", "term": 3, "saved": 100, "confirmed": 100, "behind": 0},
                {"name": "C", "state": "follower", "term": 3, "saved": 90, "confirmed": 90, "behind": 10},
            ],
            "takeover": null,
        })
    );
}

#[test]
fn a_follower_asked_a_moment_later_than_its_leader_is_not_behind_by_less_than_nothing() {
    let mut timeline = Timeline::led_by_a(3);

    timeline.at(100, says(B, Role::Following, 3, 140));

    assert_eq!(timeline.watch.view()["machines"][1]["behind"], 0);
}

#[test]
fn before_anyone_answers_every_machine_is_silent_and_nothing_trades() {
    let timeline = Timeline::new();

    assert_eq!(
        timeline.watch.view(),
        json!({
            "watching": true,
            "trading": false,
            "machines": [
                {"name": "A", "state": "silent"},
                {"name": "B", "state": "silent"},
                {"name": "C", "state": "silent"},
            ],
            "takeover": null,
        })
    );
}

#[test]
fn a_takeover_says_from_whom_to_whom_how_long_and_when() {
    let mut timeline = Timeline::led_by_a(3);

    timeline.at(200, says(A, Role::Trading, 3, 100));
    timeline.silent(400, A);
    assert_eq!(timeline.states(), ["silent", "follower", "follower"]);
    assert!(!timeline.trading());
    timeline.at(900, says(B, Role::Trading, 4, 101));

    assert_eq!(timeline.states(), ["silent", "leader", "follower"]);
    assert!(timeline.trading());
    assert_eq!(
        timeline.takeover(),
        json!({"from": "A", "to": "B", "took_ms": 700, "at": 1_000_900})
    );
    timeline.at(1_100, says(B, Role::Trading, 4, 120));
    assert_eq!(timeline.takeover()["took_ms"], 700);
}

#[test]
fn a_new_leader_counts_once_it_takes_orders() {
    let mut timeline = Timeline::led_by_a(3);
    timeline.silent(100, A);

    timeline.at(500, says(C, Role::Leading, 4, 101));
    assert_eq!(timeline.states(), ["silent", "follower", "leader"]);
    assert!(!timeline.trading());
    assert_eq!(timeline.takeover(), Value::Null);

    timeline.at(800, says(C, Role::Trading, 4, 101));
    assert!(timeline.trading());
    assert_eq!(timeline.takeover()["to"], "C");
    assert_eq!(timeline.takeover()["took_ms"], 800);
}

#[test]
fn the_latest_of_two_takeovers_is_shown() {
    let mut timeline = Timeline::led_by_a(3);
    timeline.silent(100, A);
    timeline.at(600, says(B, Role::Trading, 4, 101));
    timeline.at(1_000, says(A, Role::Following, 4, 101));
    timeline.silent(1_100, B);

    timeline.at(1_800, says(C, Role::Trading, 5, 102));

    assert_eq!(
        timeline.takeover(),
        json!({"from": "B", "to": "C", "took_ms": 1_200, "at": 1_001_800})
    );
}

#[test]
fn a_machine_that_comes_back_follows_and_changes_no_takeover() {
    let mut timeline = Timeline::led_by_a(3);
    timeline.silent(100, A);
    timeline.at(600, says(B, Role::Trading, 4, 150));

    timeline.at(900, says(A, Role::Following, 4, 120));

    assert_eq!(timeline.states(), ["follower", "leader", "follower"]);
    assert_eq!(timeline.watch.view()["machines"][0]["behind"], 30);
    assert_eq!(timeline.takeover()["from"], "A");
}

#[test]
fn a_thawed_old_leader_that_still_says_it_leads_is_not_shown_leading() {
    let mut timeline = Timeline::led_by_a(3);
    timeline.silent(100, A);
    timeline.at(600, says(B, Role::Trading, 4, 101));

    timeline.at(3_000, says(A, Role::Trading, 3, 100));

    assert_eq!(timeline.states(), ["follower", "leader", "follower"]);
    assert_eq!(timeline.takeover()["to"], "B");
    timeline.silent(3_100, B);
    timeline.at(3_800, says(C, Role::Trading, 5, 102));
    assert_eq!(timeline.takeover()["from"], "B");
}

#[test]
fn an_old_leader_alone_in_still_saying_it_leads_does_not_make_the_exchange_trade() {
    let mut timeline = Timeline::led_by_a(3);
    timeline.silent(100, A);
    timeline.at(200, says(B, Role::Following, 4, 100));

    timeline.at(300, says(A, Role::Trading, 3, 100));

    assert_eq!(timeline.states(), ["follower", "follower", "follower"]);
    assert!(!timeline.trading());
    assert_eq!(timeline.watch.view()["machines"][1]["behind"], Value::Null);
}

#[test]
fn with_no_leader_nothing_trades_and_nothing_is_behind() {
    let mut timeline = Timeline::led_by_a(3);

    timeline.silent(100, A);
    timeline.silent(100, B);

    assert_eq!(timeline.states(), ["silent", "silent", "follower"]);
    assert!(!timeline.trading());
    assert_eq!(timeline.watch.view()["machines"][2]["behind"], Value::Null);
}

#[test]
fn the_same_machine_elected_again_is_not_a_takeover() {
    let mut timeline = Timeline::led_by_a(3);
    timeline.silent(100, A);

    timeline.at(700, says(A, Role::Trading, 4, 101));

    assert_eq!(timeline.states(), ["leader", "follower", "follower"]);
    assert_eq!(timeline.takeover(), Value::Null);
}

#[test]
fn an_exchange_started_afresh_begins_its_terms_again() {
    let mut timeline = Timeline::led_by_a(7);
    for machine in [A, B, C] {
        timeline.silent(100, machine);
    }

    timeline.at(5_000, says(B, Role::Trading, 1, 5));

    assert_eq!(timeline.states(), ["silent", "leader", "silent"]);
    assert_eq!(timeline.takeover(), Value::Null);
}

#[test]
fn the_first_leader_of_an_exchange_started_afresh_took_over_from_nobody() {
    let mut timeline = Timeline::led_by_a(1);
    for machine in [A, B, C] {
        timeline.silent(100, machine);
    }

    timeline.at(5_000, says(B, Role::Trading, 2, 5));

    assert_eq!(timeline.takeover(), Value::Null);
}

#[test]
fn an_answer_from_the_wrong_machine_is_no_answer() {
    let mut timeline = Timeline::led_by_a(3);

    timeline.answer(100, B, Some(says(C, Role::Following, 3, 100)));

    assert_eq!(timeline.states(), ["leader", "silent", "follower"]);
}

struct Pretend {
    address: SocketAddr,
    line: Arc<Mutex<Option<String>>>,
    asked: Arc<AtomicUsize>,
}

impl Pretend {
    fn start(status: Option<Status>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let line = Arc::new(Mutex::new(status.map(|status| status.line())));
        let asked = Arc::new(AtomicUsize::new(0));
        let (said, count) = (Arc::clone(&line), Arc::clone(&asked));
        thread::spawn(move || {
            let mut kept_waiting: Vec<TcpStream> = Vec::new();
            for mut connection in listener.incoming().map_while(Result::ok) {
                count.fetch_add(1, Ordering::SeqCst);
                match said.lock().unwrap().as_ref() {
                    Some(line) => {
                        let _gone = connection.write_all(line.as_bytes());
                    }
                    None => kept_waiting.push(connection),
                }
            }
        });
        Self {
            address,
            line,
            asked,
        }
    }

    fn says(&self, status: Status) {
        *self.line.lock().unwrap() = Some(status.line());
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

async fn machines(world: &World) -> Value {
    let response = Client::new()
        .get(format!("{}/api/machines", world.url))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    serde_json::from_str(&response.text().await.unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn without_status_addresses_nothing_is_watched() {
    let world = World::start().await;

    assert_eq!(machines(&world).await, json!({"watching": false}));
}

#[tokio::test(flavor = "multi_thread")]
async fn anyone_may_see_the_machines_and_a_silent_one_holds_up_nothing() {
    let pretend = [
        Pretend::start(Some(says(A, Role::Trading, 2, 10))),
        Pretend::start(Some(says(B, Role::Following, 2, 10))),
        Pretend::start(None),
    ];
    let world = World::with(|settings| {
        let addresses = pretend.each_ref().map(|one| one.address.to_string());
        settings["status"] = json!(addresses.join(","));
    })
    .await;

    eventually("two machines answer", async || {
        let seen = machines(&world).await;
        seen["trading"] == true
            && seen["machines"][1]["state"] == "follower"
            && seen["machines"][2]["state"] == "silent"
    })
    .await;

    pretend[0].says(says(A, Role::Trading, 2, 500));
    eventually("newer numbers arrive", async || {
        machines(&world).await["machines"][0]["saved"] == 500
    })
    .await;
    pretend[2].says(says(C, Role::Following, 2, 500));
    eventually("the silent one answers", async || {
        machines(&world).await["machines"][2]["state"] == "follower"
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hundred_viewers_do_not_make_more_questions() {
    let pretend =
        [A, B, C].map(|machine| Pretend::start(Some(says(machine, Role::Following, 2, 10))));
    let world = World::with(|settings| {
        let addresses = pretend.each_ref().map(|one| one.address.to_string());
        settings["status"] = json!(addresses.join(","));
    })
    .await;
    eventually("all are asked", async || {
        pretend.iter().all(|one| one.asked() > 0)
    })
    .await;
    let before = pretend[0].asked();
    let started = Instant::now();

    for _ in 0..100 {
        machines(&world).await;
    }

    let most = started.elapsed().as_millis() / 200 + 2;
    let asked = pretend[0].asked() - before;
    assert!((asked as u128) <= most, "{asked} questions, at most {most}");
}
