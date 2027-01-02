use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use openbell_raft as raft;
use openbell_sequencer::{Ballot, Disk, Loaded, Log, Machine, Mark, needs_upgrade_on};

use crate::clock::Day;
use crate::entry;
use crate::logs;
use crate::market::header;
use crate::peer::Entry;
use crate::server::Error;

const BALLOT: &str = "ballot";
const BEFORE_ANY_DAY: &str = "19700101";
const LOADED_AT_ONCE: usize = 4 * 1024 * 1024;

#[derive(Debug)]
pub(crate) struct Batch {
    pub(crate) day: u32,
    pub(crate) term: u64,
    pub(crate) first: u64,
    pub(crate) entries: Vec<Entry>,
}

impl Batch {
    pub(crate) fn last(&self) -> u64 {
        self.first + (self.entries.len() as u64).saturating_sub(1)
    }

    pub(crate) fn size(&self) -> usize {
        self.entries
            .iter()
            .map(|entry| entry.bytes.len() + 16)
            .sum()
    }

    fn for_the_log(&self) -> Vec<openbell_sequencer::Entry<'_>> {
        for_the_log(&self.entries)
    }
}

fn for_the_log(entries: &[Entry]) -> Vec<openbell_sequencer::Entry<'_>> {
    entries
        .iter()
        .map(|entry| openbell_sequencer::Entry {
            time: entry.time,
            bytes: &entry.bytes,
        })
        .collect()
}

pub(crate) enum Job {
    Ballot {
        ballot: raft::Ballot,
        ticket: u64,
    },
    Remove {
        from: u64,
        ticket: u64,
    },
    Save {
        batch: Arc<Batch>,
        ticket: u64,
    },
    FirstDay(Day),
    NextDay {
        day: Day,
        after: u64,
        opening: Vec<Entry>,
    },
    Load {
        from: u64,
        generation: u64,
    },
}

pub(crate) enum Done {
    Saved(u64),
    Loaded {
        from: u64,
        generation: u64,
        batches: Vec<Arc<Batch>>,
    },
    Failed(Error),
}

pub(crate) struct Start {
    pub(crate) ballot: raft::Ballot,
    pub(crate) log: raft::Log,
    pub(crate) oldest: u64,
    pub(crate) day: Day,
    pub(crate) opening: Vec<Entry>,
    pub(crate) opening_through: u64,
    pub(crate) end: u64,
    pub(crate) last_time: u64,
    pub(crate) discarded_bytes: u64,
}

pub(crate) struct Files<D: Disk> {
    disk: D,
    folder: PathBuf,
    days: Vec<(Day, Log<D::File>)>,
}

impl<D: Disk> Files<D> {
    pub(crate) fn open(disk: D, folder: PathBuf) -> Result<(Self, Start), Error> {
        let ballot_path = folder.join(BALLOT);
        let loaded = Ballot::load_on(&disk, &ballot_path)?;
        let mut ballot = match loaded {
            Loaded::Good(ballot) => ballot,
            Loaded::Missing | Loaded::Damaged => Ballot {
                term: 0,
                vote: None,
                unsure: true,
            },
        };
        let doubted = Ballot {
            unsure: true,
            ..ballot
        };
        let mut days = logs::days(&folder).map_err(Error::Folder)?;
        let newest = match days.pop() {
            Some(day) => {
                let mut cut = false;
                let log = Log::open_on(&disk, &logs::path(&folder, day), header(day), |_| {
                    cut = true;
                    doubted
                        .save_on(&disk, &ballot_path)
                        .map_err(std::io::Error::other)
                })?;
                if cut {
                    ballot = doubted;
                }
                (day, log)
            }
            None => {
                if matches!(loaded, Loaded::Good(_)) {
                    doubted.save_on(&disk, &ballot_path)?;
                    ballot = doubted;
                }
                let day = Day::parse(BEFORE_ANY_DAY).expect("a real day");
                let log = Log::create_on(&disk, &logs::path(&folder, day), header(day))?;
                (day, log)
            }
        };
        let discarded_bytes = newest.1.discarded_bytes();
        let mut files = Self {
            disk,
            folder,
            days: vec![newest],
        };
        files.open_older(days)?;
        let start = files.start(ballot, discarded_bytes)?;
        Ok((files, start))
    }

    fn open_older(&mut self, mut older: Vec<Day>) -> Result<(), Error> {
        while let Some(day) = older.pop() {
            let after = self.days[0].1.previous();
            let path = logs::path(&self.folder, day);
            if after.number == 0 {
                break;
            }
            let opened = needs_upgrade_on(&self.disk, &path).and_then(|version_one| {
                (!version_one)
                    .then(|| Log::open_on(&self.disk, &path, header(day), |_| Ok(())))
                    .transpose()
            });
            let log = match opened {
                Ok(Some(log)) => log,
                Ok(None)
                | Err(
                    openbell_sequencer::Error::Damaged { .. }
                    | openbell_sequencer::Error::WrongHeader { .. }
                    | openbell_sequencer::Error::NotALog,
                ) => break,
                Err(error) => return Err(error.into()),
            };
            if !leads_up_to(&log, after)? {
                break;
            }
            self.days.insert(0, (day, log));
        }
        Ok(())
    }

    fn start(&self, ballot: Ballot, discarded_bytes: u64) -> Result<Start, Error> {
        let oldest = self.days[0].1.previous();
        let mut marks = raft::Log::new(raft::Mark {
            term: oldest.term,
            number: oldest.number,
        });
        for (index, (_, log)) in self.days.iter().enumerate() {
            let through = self.through(index);
            let Some(mut batches) = log.batches_from(log.previous().number + 1) else {
                continue;
            };
            while let Some(batch) = batches.next_batch()? {
                if batch.number > through {
                    break;
                }
                let fits = u32::try_from(batch.entries().count()).is_ok_and(|count| {
                    marks.push(raft::Batch {
                        term: batch.term,
                        first: batch.number,
                        count,
                    })
                });
                if !fits {
                    return Err(Error::Cluster(format!(
                        "the day files do not follow on at message {}",
                        batch.number
                    )));
                }
            }
        }
        let (day, newest) = self.days.last().expect("there is always a newest file");
        let mut opening = Vec::new();
        let mut last_time = 0;
        let mut stored = newest.opening();
        while let Some(entry) = stored.next_entry()? {
            last_time = entry.time;
            opening.push(Entry {
                time: entry.time,
                bytes: entry.bytes.to_vec(),
            });
        }
        let mut entries = newest.entries();
        while let Some(entry) = entries.next_entry()? {
            last_time = entry.time;
        }
        Ok(Start {
            ballot: from_disk(ballot),
            log: marks,
            oldest: oldest.number,
            day: *day,
            opening,
            opening_through: newest.previous().number,
            end: newest.end().number,
            last_time,
            discarded_bytes,
        })
    }

    fn through(&self, index: usize) -> u64 {
        self.days.get(index + 1).map_or_else(
            || self.days[index].1.end().number,
            |(_, next)| next.previous().number,
        )
    }

    pub(crate) fn work(mut self, jobs: &Receiver<Job>, done: impl Fn(Done) -> bool) {
        for job in jobs {
            let result = match self.carry_out(job) {
                Ok(Some(result)) => result,
                Ok(None) => continue,
                Err(error) => Done::Failed(error),
            };
            let failed = matches!(result, Done::Failed(_));
            if !done(result) || failed {
                return;
            }
        }
    }

    fn carry_out(&mut self, job: Job) -> Result<Option<Done>, Error> {
        let newest = self.days.len() - 1;
        Ok(match job {
            Job::Ballot { ballot, ticket } => {
                to_disk(ballot).save_on(&self.disk, &self.folder.join(BALLOT))?;
                Some(Done::Saved(ticket))
            }
            Job::Remove { from, ticket } => {
                self.days[newest].1.remove_from(from)?;
                Some(Done::Saved(ticket))
            }
            Job::Save { batch, ticket } => {
                self.days[newest]
                    .1
                    .save(batch.first, batch.term, &batch.for_the_log())?;
                Some(Done::Saved(ticket))
            }
            Job::FirstDay(day) => {
                let path = logs::path(&self.folder, day);
                let log = Log::create_on(&self.disk, &path, header(day))?;
                self.days = vec![(day, log)];
                None
            }
            Job::NextDay {
                day,
                after,
                opening,
            } => {
                let path = logs::path(&self.folder, day);
                let log = self.days[newest].1.next_file_on(
                    &self.disk,
                    &path,
                    header(day),
                    after,
                    &for_the_log(&opening),
                )?;
                self.days.push((day, log));
                None
            }
            Job::Load { from, generation } => Some(Done::Loaded {
                from,
                generation,
                batches: self.load(from)?,
            }),
        })
    }

    pub(crate) fn load(&self, from: u64) -> Result<Vec<Arc<Batch>>, Error> {
        let mut loaded = Vec::new();
        let holding = self
            .days
            .iter()
            .rposition(|(_, log)| log.previous().number < from);
        let Some(index) = holding else {
            return Ok(loaded);
        };
        let through = self.through(index);
        let (day, log) = &self.days[index];
        let Some(mut batches) = log.batches_from(from) else {
            return Ok(loaded);
        };
        let mut size = 0;
        while size < LOADED_AT_ONCE
            && let Some(stored) = batches.next_batch()?
            && stored.number <= through
        {
            let batch = Batch {
                day: day.number(),
                term: stored.term,
                first: stored.number,
                entries: stored
                    .entries()
                    .map(|entry| Entry {
                        time: entry.time,
                        bytes: entry.bytes.to_vec(),
                    })
                    .collect(),
            };
            size += batch.size();
            loaded.push(Arc::new(batch));
        }
        Ok(loaded)
    }
}

fn leads_up_to<F: openbell_sequencer::DiskFile>(log: &Log<F>, mark: Mark) -> Result<bool, Error> {
    if log.previous().number >= mark.number || log.term_at(mark.number) != Some(mark.term) {
        return Ok(false);
    }
    let Some(mut batches) = log.batches_from(mark.number) else {
        return Ok(false);
    };
    let Some(batch) = batches.next_batch()? else {
        return Ok(false);
    };
    let last = batch
        .entries()
        .zip(batch.number..)
        .find(|&(_, number)| number == mark.number);
    Ok(last.is_some_and(|(entry, _)| {
        matches!(
            entry::Entry::decode(entry.bytes),
            Ok(entry::Entry::NewDay(_))
        )
    }))
}

fn from_disk(ballot: Ballot) -> raft::Ballot {
    raft::Ballot {
        term: ballot.term,
        vote: ballot.vote.map(|machine| match machine {
            Machine::A => raft::Id::A,
            Machine::B => raft::Id::B,
            Machine::C => raft::Id::C,
        }),
        unsure: ballot.unsure,
    }
}

fn to_disk(ballot: raft::Ballot) -> Ballot {
    Ballot {
        term: ballot.term,
        vote: ballot.vote.map(|machine| match machine {
            raft::Id::A => Machine::A,
            raft::Id::B => Machine::B,
            raft::Id::C => Machine::C,
        }),
        unsure: ballot.unsure,
    }
}
