use crate::message::{Batch, Mark};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Log {
    start: Mark,
    ends: Vec<Mark>,
}

impl Log {
    #[must_use]
    pub fn new(start: Mark) -> Self {
        Self {
            start,
            ends: Vec::new(),
        }
    }

    pub fn push(&mut self, batch: Batch) -> bool {
        let last = self.last();
        let follows = last.number.checked_add(1) == Some(batch.first);
        match batch.last() {
            Some(number) if follows && batch.term >= last.term => {
                self.ends.push(Mark {
                    term: batch.term,
                    number,
                });
                true
            }
            _ => false,
        }
    }

    #[must_use]
    pub(crate) fn start(&self) -> Mark {
        self.start
    }

    #[must_use]
    pub(crate) fn last(&self) -> Mark {
        self.ends.last().copied().unwrap_or(self.start)
    }

    #[must_use]
    pub(crate) fn term_at(&self, number: u64) -> Option<u64> {
        if number == self.start.number {
            return Some(self.start.term);
        }
        if number < self.start.number {
            return None;
        }
        let holding = self.ends.partition_point(|end| end.number < number);
        self.ends.get(holding).map(|end| end.term)
    }

    fn batches_through(&self, number: u64) -> usize {
        self.ends.partition_point(|end| end.number <= number)
    }

    pub(crate) fn boundary(&self, number: u64) -> u64 {
        self.batches_through(number)
            .checked_sub(1)
            .map_or(self.start.number, |index| self.ends[index].number)
    }

    pub(crate) fn boundary_before(&self, number: u64) -> u64 {
        self.boundary(number.saturating_sub(1))
    }

    pub(crate) fn batches_between(&self, from: u64, through: u64) -> usize {
        self.batches_through(through)
            .saturating_sub(self.batches_through(from))
    }

    #[must_use]
    pub(crate) fn batch_after(&self, number: u64) -> Option<Batch> {
        let end = self.ends.get(self.batches_through(number))?;
        let first = self.boundary(number).checked_add(1)?;
        let count = end.number.checked_sub(first)?.checked_add(1)?;
        Some(Batch {
            term: end.term,
            first,
            count: u32::try_from(count).ok()?,
        })
    }

    pub(crate) fn remove_from(&mut self, number: u64) {
        let keep = self.ends.partition_point(|end| end.number < number);
        self.ends.truncate(keep);
    }
}
