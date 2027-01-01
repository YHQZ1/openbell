use std::thread;
use std::time::{Duration, Instant};

const NANOS_IN_A_SECOND: u128 = 1_000_000_000;

#[must_use]
pub fn due_after(client: u32, order: u64, clients: u32, rate: u64) -> Duration {
    let place = u128::from(order) * u128::from(clients) + u128::from(client);
    let nanos = place * NANOS_IN_A_SECOND / u128::from(rate.max(1));
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

#[derive(Clone, Copy, Debug)]
pub struct Timetable {
    pub start: Instant,
    pub client: u32,
    pub clients: u32,
    pub rate: u64,
    pub orders: u32,
}

impl Timetable {
    #[must_use]
    pub fn due(&self, request: u32) -> Instant {
        let order = u64::from(request.saturating_sub(1));
        self.start + due_after(self.client, order, self.clients, self.rate)
    }

    pub fn keep<E>(&self, mut send: impl FnMut(u32) -> Result<(), E>) -> Result<Vec<Duration>, E> {
        let mut late = Vec::new();
        for request in 1..=self.orders {
            let due = self.due(request);
            if let Some(early) = due.checked_duration_since(Instant::now()) {
                thread::sleep(early);
            }
            late.push(Instant::now().saturating_duration_since(due));
            send(request)?;
        }
        Ok(late)
    }
}

pub struct Answers {
    timetable: Timetable,
    seen: Vec<bool>,
    delays: Vec<Duration>,
    last: Option<Instant>,
}

impl Answers {
    #[must_use]
    pub fn new(timetable: Timetable) -> Self {
        Self {
            timetable,
            seen: vec![false; timetable.orders as usize],
            delays: Vec::new(),
            last: None,
        }
    }

    pub fn answered(&mut self, request: u32, at: Instant) {
        let slot = request
            .checked_sub(1)
            .and_then(|slot| self.seen.get_mut(slot as usize));
        if let Some(seen) = slot
            && !*seen
        {
            *seen = true;
            self.delays
                .push(at.saturating_duration_since(self.timetable.due(request)));
            self.last = Some(at);
        }
    }

    #[must_use]
    pub fn complete(&self) -> bool {
        self.delays.len() == self.seen.len()
    }

    #[must_use]
    pub fn last(&self) -> Option<Instant> {
        self.last
    }

    #[must_use]
    pub fn into_delays(self) -> Vec<Duration> {
        self.delays
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Percentiles {
    pub median: Duration,
    pub p99: Duration,
    pub p999: Duration,
    pub max: Duration,
}

impl Percentiles {
    #[must_use]
    pub fn of(mut times: Vec<Duration>) -> Self {
        times.sort_unstable();
        let at = |per_thousand: usize| {
            let rank = (times.len() * per_thousand).div_ceil(1000);
            times
                .get(rank.saturating_sub(1))
                .copied()
                .unwrap_or_default()
        };
        Self {
            median: at(500),
            p99: at(990),
            p999: at(999),
            max: at(1000),
        }
    }
}
