use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use openbell_protocol::status::{LONGEST, Role, Status};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

const BETWEEN_QUESTIONS: Duration = Duration::from_millis(200);
const ANSWER_WITHIN: Duration = Duration::from_millis(500);

#[derive(Clone, Copy)]
struct Leader {
    machine: usize,
    term: u64,
    last_trading: Instant,
}

#[derive(Clone, Copy)]
struct Takeover {
    from: usize,
    to: usize,
    took: Duration,
    at: u64,
}

#[derive(Default)]
pub struct Watch {
    heard: [Option<Status>; 3],
    highest_term: u64,
    leader: Option<Leader>,
    takeover: Option<Takeover>,
}

impl Watch {
    pub fn hear(&mut self, machine: usize, answer: Option<Status>, now: Instant, clock_ms: u64) {
        let Some(heard) = self.heard.get_mut(machine) else {
            return;
        };
        *heard = answer.filter(|status| status.machine == machine);
        let Some(status) = *heard else {
            if self.heard.iter().all(Option::is_none) {
                self.highest_term = 0;
                self.leader = None;
            }
            return;
        };
        self.highest_term = self.highest_term.max(status.term);
        if status.role != Role::Trading || status.term < self.highest_term {
            return;
        }
        if let Some(old) = self.leader
            && old.machine != machine
            && old.term < status.term
        {
            self.takeover = Some(Takeover {
                from: old.machine,
                to: machine,
                took: now.saturating_duration_since(old.last_trading),
                at: clock_ms,
            });
        }
        self.leader = Some(Leader {
            machine,
            term: status.term,
            last_trading: now,
        });
    }

    fn leader_now(&self) -> Option<Status> {
        self.heard
            .iter()
            .flatten()
            .find(|status| status.role != Role::Following && status.term == self.highest_term)
            .copied()
    }

    #[must_use]
    pub fn view(&self) -> Value {
        let leader = self.leader_now();
        let machines: Vec<Value> = self
            .heard
            .iter()
            .enumerate()
            .map(|(machine, heard)| {
                let name = Status::name(machine);
                let Some(status) = heard else {
                    return json!({"name": name, "state": "silent"});
                };
                let leads = leader.is_some_and(|leader| leader.machine == machine);
                json!({
                    "name": name,
                    "state": if leads { "leader" } else { "follower" },
                    "term": status.term,
                    "saved": status.saved,
                    "confirmed": status.confirmed,
                    "behind": leader.map(|leader| leader.saved.saturating_sub(status.saved)),
                })
            })
            .collect();
        json!({
            "watching": true,
            "trading": leader.is_some_and(|leader| leader.role == Role::Trading),
            "machines": machines,
            "takeover": self.takeover.map(|takeover| json!({
                "from": Status::name(takeover.from),
                "to": Status::name(takeover.to),
                "took_ms": u64::try_from(takeover.took.as_millis()).unwrap_or(u64::MAX),
                "at": takeover.at,
            })),
        })
    }
}

#[derive(Clone)]
pub(crate) struct Watching(Arc<Mutex<Watch>>);

impl Watching {
    pub(crate) fn start(addresses: [SocketAddr; 3]) -> Self {
        let watching = Self(Arc::default());
        for (machine, address) in addresses.into_iter().enumerate() {
            let watch = watching.clone();
            tokio::spawn(async move {
                loop {
                    let answer = tokio::time::timeout(ANSWER_WITHIN, ask(address))
                        .await
                        .ok()
                        .flatten();
                    watch
                        .lock()
                        .hear(machine, answer, Instant::now(), milliseconds_since_1970());
                    tokio::time::sleep(BETWEEN_QUESTIONS).await;
                }
            });
        }
        watching
    }

    fn lock(&self) -> MutexGuard<'_, Watch> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn view(&self) -> Value {
        self.lock().view()
    }
}

async fn ask(address: SocketAddr) -> Option<Status> {
    let stream = TcpStream::connect(address).await.ok()?;
    let mut line = Vec::new();
    stream
        .take(LONGEST as u64)
        .read_to_end(&mut line)
        .await
        .ok()?;
    Status::read(&line)
}

fn milliseconds_since_1970() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}
