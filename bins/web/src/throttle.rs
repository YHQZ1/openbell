use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

pub const MOST_A_SECOND: usize = 10;
const WINDOW: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Throttle {
    sent: BTreeMap<u32, VecDeque<Instant>>,
}

impl Throttle {
    pub fn allow(&mut self, person: u32, now: Instant) -> bool {
        let sent = self.sent.entry(person).or_default();
        while sent
            .front()
            .is_some_and(|&then| now.saturating_duration_since(then) >= WINDOW)
        {
            sent.pop_front();
        }
        if sent.len() >= MOST_A_SECOND {
            return false;
        }
        sent.push_back(now);
        true
    }
}
