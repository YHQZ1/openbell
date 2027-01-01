use std::collections::BTreeMap;
use std::io::Write;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use openbell_engine::{Account, Command, Engine, Event};
use openbell_sequencer::{DiskFile, Entry, Log};

use crate::server::{Clock, Error};
use crate::stream::Stream;
use crate::translate::outbound;

const MOST_IN_A_BATCH: usize = 1_000;

pub(crate) struct Streams {
    pub(crate) replies: BTreeMap<Account, Stream>,
    pub(crate) feed: Stream,
}

impl Streams {
    fn all(&self) -> impl Iterator<Item = &Stream> {
        self.replies.values().chain([&self.feed])
    }
}

pub(crate) struct Market<F: DiskFile> {
    log: Log<F>,
    engine: Engine,
    streams: Arc<Streams>,
    events: Vec<Event>,
    clock: Clock,
    trace: Option<Box<dyn Write + Send>>,
    messages: u64,
}

impl<F: DiskFile> Market<F> {
    pub(crate) fn recover(
        log: Log<F>,
        setup: &[Command],
        streams: Arc<Streams>,
        clock: Clock,
        trace: Option<Box<dyn Write + Send>>,
    ) -> Result<Self, Error> {
        let mut market = Self {
            log,
            engine: Engine::default(),
            streams,
            events: Vec::new(),
            clock,
            trace,
            messages: 0,
        };
        market.replay(setup)?;
        if market.messages == 0 {
            market.commit(setup)?;
        }
        Ok(market)
    }

    pub(crate) fn messages(&self) -> u64 {
        self.messages
    }

    pub(crate) fn fingerprint(&self) -> u64 {
        self.engine.fingerprint()
    }

    pub(crate) fn run(mut self, commands: &Receiver<Command>) -> Error {
        let mut batch = Vec::new();
        while let Ok(first) = commands.recv() {
            batch.clear();
            batch.push(first);
            batch.extend(commands.try_iter().take(MOST_IN_A_BATCH - 1));
            if let Err(error) = self.commit(&batch) {
                self.streams.all().for_each(Stream::close);
                return error;
            }
        }
        Error::Stopped
    }

    fn replay(&mut self, setup: &[Command]) -> Result<(), Error> {
        let mut entries = self.log.entries();
        let mut expected = setup.iter();
        while let Some(stored) = entries.next_entry()? {
            let command = Command::decode(stored.bytes).map_err(Error::Command)?;
            if expected.next().is_some_and(|expected| *expected != command) {
                return Err(Error::SetupChanged);
            }
            self.engine.apply(stored.time, &command, &mut self.events);
            self.messages = stored.number;
            trace(&mut self.trace, stored.number, &self.engine)?;
            publish(&self.streams, &mut self.events);
        }
        flush(&mut self.trace)
    }

    fn commit(&mut self, commands: &[Command]) -> Result<(), Error> {
        let mut bytes = Vec::new();
        let mut ends = Vec::with_capacity(commands.len());
        let mut times = Vec::with_capacity(commands.len());
        for command in commands {
            command.encode(&mut bytes);
            ends.push(bytes.len());
            times.push((self.clock)());
        }
        let mut start = 0;
        let entries: Vec<Entry<'_>> = ends
            .iter()
            .zip(times)
            .map(|(&end, time)| {
                let entry = Entry {
                    time,
                    bytes: &bytes[start..end],
                };
                start = end;
                entry
            })
            .collect();
        let stamps = self.log.append(&entries)?;
        for (command, stamp) in commands.iter().zip(stamps) {
            self.engine.apply(stamp.time, command, &mut self.events);
            self.messages = stamp.number;
            trace(&mut self.trace, stamp.number, &self.engine)?;
        }
        flush(&mut self.trace)?;
        publish(&self.streams, &mut self.events);
        self.streams.all().for_each(Stream::announce);
        Ok(())
    }
}

fn trace(
    to: &mut Option<Box<dyn Write + Send>>,
    number: u64,
    engine: &Engine,
) -> Result<(), Error> {
    if let Some(to) = to {
        writeln!(to, "message {number} state {:016x}", engine.fingerprint())
            .map_err(Error::Trace)?;
    }
    Ok(())
}

fn flush(to: &mut Option<Box<dyn Write + Send>>) -> Result<(), Error> {
    to.as_mut()
        .map_or(Ok(()), |to| to.flush())
        .map_err(Error::Trace)
}

fn publish(streams: &Streams, events: &mut Vec<Event>) {
    let mut bytes = Vec::new();
    for event in events.drain(..) {
        bytes.clear();
        match event {
            Event::Reply(reply) => {
                outbound(&reply).encode(&mut bytes);
                if let Some(stream) = streams.replies.get(&reply.account) {
                    stream.push(&bytes);
                }
            }
            Event::Feed(message) => {
                message
                    .encode(&mut bytes)
                    .expect("the engine publishes only what ITCH can carry");
                streams.feed.push(&bytes);
            }
            Event::Refused { .. } => {}
        }
    }
}
