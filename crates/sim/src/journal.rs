use openbell_engine::Command;
use openbell_raft::{Batch, Log, Mark};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) term: u64,
    pub(crate) time: u64,
    pub(crate) command: Option<Command>,
}

#[derive(Clone, Default)]
pub(crate) struct Journal {
    entries: Vec<Entry>,
    batches: Vec<Batch>,
}

impl Journal {
    pub(crate) fn push(&mut self, batch: Batch, entries: &[Entry]) {
        assert_eq!(
            batch.first,
            self.last() + 1,
            "a batch is saved where the log ends"
        );
        assert_eq!(
            entries.len(),
            batch.count as usize,
            "a batch is saved whole"
        );
        self.entries.extend_from_slice(entries);
        self.batches.push(batch);
    }

    pub(crate) fn remove_from(&mut self, number: u64) {
        let keep = self
            .batches
            .partition_point(|batch| batch.last().is_some_and(|last| last < number));
        self.batches.truncate(keep);
        let length = self
            .batches
            .last()
            .and_then(|batch| batch.last())
            .unwrap_or(0);
        self.entries.truncate(length as usize);
    }

    pub(crate) fn last(&self) -> u64 {
        self.entries.len() as u64
    }

    pub(crate) fn get(&self, number: u64) -> Option<&Entry> {
        self.entries.get((number as usize).checked_sub(1)?)
    }

    pub(crate) fn read(&self, batch: Batch) -> Vec<Entry> {
        let first = batch.first as usize - 1;
        self.entries[first..first + batch.count as usize].to_vec()
    }

    pub(crate) fn batches(&self) -> &[Batch] {
        &self.batches
    }

    pub(crate) fn log(&self) -> Log {
        let mut log = Log::new(Mark::default());
        for &batch in &self.batches {
            assert!(log.push(batch), "the batches on disk follow each other");
        }
        log
    }
}
