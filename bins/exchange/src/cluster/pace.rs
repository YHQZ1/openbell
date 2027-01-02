use std::collections::VecDeque;
use std::time::{Duration, Instant};

const FAR_BEHIND: usize = 16;
const NEARLY_LEVEL: usize = 3;

pub(crate) struct Pace {
    unsaved: VecDeque<(u64, Instant)>,
    slowed: bool,
    saved_at: Instant,
    saving_took: Duration,
}

impl Pace {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            unsaved: VecDeque::new(),
            slowed: false,
            saved_at: now,
            saving_took: Duration::ZERO,
        }
    }

    pub(crate) fn unsaved(&self) -> usize {
        self.unsaved.len()
    }

    pub(crate) fn asked(&mut self, ticket: u64, now: Instant) {
        self.unsaved.push_back((ticket, now));
    }

    pub(crate) fn saved(&mut self, ticket: u64, now: Instant) {
        while let Some((_, asked)) = self.unsaved.pop_front_if(|(first, _)| *first <= ticket) {
            self.saving_took = now - asked.max(self.saved_at);
            self.saved_at = now;
        }
    }

    pub(crate) fn rests(&mut self, now: Instant, behind_by: impl Fn(usize) -> bool) -> bool {
        self.slowed = behind_by(if self.slowed {
            NEARLY_LEVEL
        } else {
            FAR_BEHIND
        });
        self.slowed && (!self.unsaved.is_empty() || now - self.saved_at < self.saving_took)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    fn rests_until(pace: &mut Pace, start: Instant, millis: u64) {
        assert!(pace.rests(at(start, millis - 1), |_| true));
        assert!(!pace.rests(at(start, millis), |_| true));
    }

    #[test]
    fn it_rests_for_as_long_as_the_save_took_and_not_for_the_idle_time_before_it() {
        let start = Instant::now();
        let mut pace = Pace::new(start);
        pace.asked(1, at(start, 500));
        pace.saved(1, at(start, 560));
        rests_until(&mut pace, start, 620);
    }

    #[test]
    fn a_save_that_waited_for_another_counts_from_when_the_disk_was_free() {
        let start = Instant::now();
        let mut pace = Pace::new(start);
        pace.asked(1, at(start, 100));
        pace.asked(2, at(start, 110));
        pace.saved(1, at(start, 160));
        assert_eq!(pace.unsaved(), 1);
        pace.saved(2, at(start, 200));
        rests_until(&mut pace, start, 240);
    }

    #[test]
    fn while_a_batch_is_being_saved_it_waits_however_long_that_takes() {
        let start = Instant::now();
        let mut pace = Pace::new(start);
        pace.asked(1, start);
        assert!(pace.rests(at(start, 10_000), |_| true));
        assert!(!pace.rests(at(start, 10_000), |_| false));
    }

    #[test]
    fn it_starts_above_sixteen_batches_and_stops_at_three() {
        let start = Instant::now();
        let mut pace = Pace::new(start);
        pace.asked(1, start);
        let mut rests = |behind: usize| pace.rests(start, |allowed| behind > allowed);
        let seen: Vec<bool> = [16, 17, 16, 4, 3, 4, 16, 17].map(&mut rests).into();
        assert_eq!(seen, [false, true, true, true, false, false, false, true]);
    }
}
