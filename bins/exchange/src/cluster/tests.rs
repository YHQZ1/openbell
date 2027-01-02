use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;

use openbell_engine::{ClientOrderId, TimeInForce};
use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::status::{Role, Status};
use openbell_raft::{Append, Appended, Ballot, Batch as Numbers, Log, Mark};

use openbell_sequencer::OsDisk;

use super::*;
use crate::clock::parse_time;
use crate::market::header;

const NOON: &str = "20270104T120000";
const AT_MOST: Duration = Duration::from_secs(5);

fn config() -> Config {
    Config::parse(
        r#"{"stocks":["AAPL"],"accounts":[{"id":1,"username":"asha","password":"fake",
        "dollars":1000000,"shares":{"AAPL":1000}}],
        "feed":{"username":"feed","password":"fake"}}"#,
    )
    .unwrap()
}

fn at(time: &str) -> u64 {
    parse_time(time).unwrap()
}

fn day(text: &str) -> Day {
    Day::parse(text).unwrap()
}

fn order(request: u32) -> Command {
    Command::Enter {
        account: Account(1),
        request,
        side: Side::Buy,
        shares: 1,
        symbol: Symbol(*b"AAPL    "),
        price: 1_000_000,
        time_in_force: TimeInForce::Day,
        client_order_id: ClientOrderId([b' '; 14]),
    }
}

fn opening(time: u64) -> Vec<peer::Entry> {
    config()
        .setup
        .into_iter()
        .map(|command| peer::Entry {
            time,
            bytes: Entry::Command(command).encode(),
        })
        .collect()
}

fn fresh_start() -> Start {
    Start {
        ballot: Ballot {
            term: 0,
            vote: None,
            unsure: false,
        },
        log: Log::new(Mark::default()),
        oldest: 0,
        day: day("20270104"),
        opening: opening(0),
        opening_through: 0,
        end: 0,
        last_time: 0,
        discarded_bytes: 0,
    }
}

struct Rig {
    driver: Driver,
    gateway: Gateway,
    peers: Peers,
    jobs: Receiver<Job>,
    to_b: Receiver<Vec<u8>>,
    to_c: Receiver<Vec<u8>>,
    inbox: SyncSender<Event>,
    events: Receiver<Event>,
    orders: SyncSender<(Day, Command)>,
    commands: Receiver<(Day, Command)>,
    clock: Arc<AtomicU64>,
    notices: Arc<Mutex<Vec<String>>>,
    batches_are_saved: bool,
    follower_answers: bool,
    asked: Vec<Job>,
    asked_c: u64,
    saves_told: usize,
    sent: Vec<Frame>,
}

impl Rig {
    fn new() -> Self {
        Self::with(fresh_start())
    }

    fn with(start: Start) -> Self {
        let clock = Arc::new(AtomicU64::new(at(NOON)));
        let read = Arc::clone(&clock);
        let notices = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&notices);
        let (jobs, asked) = channel();
        let config = config();
        let driver = Driver::new(
            Id::A,
            start,
            &config,
            Box::new(move || read.load(Ordering::SeqCst)),
            None,
            Arc::new(move |notice: &str| heard.lock().unwrap().push(notice.to_owned())),
            jobs,
        )
        .unwrap();
        let gateway = Gateway::new(config, Arc::clone(&driver.current), Box::new(|_, _| true));
        let (b, to_b) = sync_channel(1_024);
        let (c, to_c) = sync_channel(1_024);
        let (inbox, events) = sync_channel(1_024);
        let (orders, commands) = sync_channel(2 * MOST_IN_A_BATCH);
        Self {
            driver,
            gateway,
            peers: Peers::to([None, Some(b), Some(c)]),
            jobs: asked,
            to_b,
            to_c,
            inbox,
            events,
            orders,
            commands,
            clock,
            notices,
            batches_are_saved: true,
            follower_answers: true,
            asked: Vec::new(),
            asked_c: 0,
            saves_told: 0,
            sent: Vec::new(),
        }
    }

    fn turn(&mut self) -> Result<(), Error> {
        self.driver
            .turn(&self.gateway, &self.peers, &self.events, &self.commands)?;
        while let Ok(job) = self.jobs.try_recv() {
            match job {
                Job::Ballot { ticket, .. } | Job::Remove { ticket, .. } => {
                    self.deliver(Event::Disk(Done::Saved(ticket)));
                }
                Job::Save { ticket, .. } if self.batches_are_saved => {
                    self.deliver(Event::Disk(Done::Saved(ticket)));
                }
                _ => {}
            }
            self.asked.push(job);
        }
        while let Ok(frame) = self.to_b.try_recv() {
            let frame = Frame::decode(&frame[4..]).unwrap();
            if self.follower_answers {
                self.answer(&frame);
            }
            self.sent.push(frame);
        }
        while let Ok(frame) = self.to_c.try_recv() {
            if let Frame::Raft {
                message: Message::Append(append),
                ..
            } = Frame::decode(&frame[4..]).unwrap()
            {
                self.asked_c = append.round;
            }
        }
        Ok(())
    }

    fn deliver(&self, event: Event) {
        assert!(self.inbox.send(event).is_ok(), "room in the inbox");
    }

    fn b_says(&self, message: Message, entries: Vec<peer::Entry>) {
        let day = self.driver.book.today.day.number();
        self.deliver(Event::Peer(
            Id::B,
            Frame::Raft {
                message,
                day,
                entries,
            },
        ));
    }

    fn answer(&self, frame: &Frame) {
        let Frame::Raft { message, .. } = frame else {
            return;
        };
        let reply = match *message {
            Message::AskVote {
                term,
                trial,
                candidacy,
                ..
            } => Message::Vote {
                term: if trial { term - 1 } else { term },
                trial,
                granted: true,
                sure: true,
                candidacy,
            },
            Message::Append(append) => Message::Appended(Appended {
                term: append.term,
                round: append.round,
                accepted: true,
                through: append
                    .batch
                    .and_then(Numbers::last)
                    .unwrap_or(append.previous.number),
                sure: true,
                nonce: 1,
            }),
            _ => return,
        };
        self.b_says(reply, Vec::new());
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let started = Instant::now();
        while !done(self) {
            assert!(started.elapsed() < AT_MOST, "never: {what}");
            self.turn().unwrap();
        }
    }

    fn c_is_heard(&self, through: u64) {
        let frame = Frame::Raft {
            message: Message::Appended(Appended {
                term: self.driver.raft.term(),
                round: self.asked_c,
                accepted: true,
                through,
                sure: true,
                nonce: 1,
            }),
            day: self.driver.book.today.day.number(),
            entries: Vec::new(),
        };
        self.deliver(Event::Peer(Id::C, frame));
    }

    fn save_after(&mut self, time: Duration) {
        self.until("a batch is waiting to be saved", |rig| {
            rig.saved_batches().len() > rig.saves_told
        });
        self.for_a_while(time);
        let next = self
            .asked
            .iter()
            .filter_map(|job| match job {
                Job::Save { ticket, .. } => Some(*ticket),
                _ => None,
            })
            .nth(self.saves_told)
            .unwrap();
        self.saves_told += 1;
        self.deliver(Event::Disk(Done::Saved(next)));
        self.turn().unwrap();
    }

    fn busy_disk_while_c_holds_nothing(batches: u32, each: Duration) -> (Self, u32) {
        let mut rig = Self::leader();
        let held_by_c = rig.driver.last;
        rig.saves_told = rig.saved_batches().len();
        rig.batches_are_saved = false;
        for request in 1..=batches {
            rig.c_is_heard(held_by_c);
            rig.order(request);
            let before = rig.saves_told + usize::from(request > 1);
            rig.until("the order is proposed", |rig| {
                rig.saved_batches().len() > before
            });
            if request > 1 {
                rig.save_after(each);
            }
        }
        rig.c_is_heard(held_by_c);
        rig.save_after(each);
        (rig, batches + 1)
    }

    fn wait_for_the_next_batch(&mut self, request: u32) -> Duration {
        let proposed = self.saved_batches().len();
        let started = Instant::now();
        self.order(request);
        self.until("one more batch", |rig| rig.saved_batches().len() > proposed);
        started.elapsed()
    }

    fn for_a_while(&mut self, time: Duration) {
        let started = Instant::now();
        while started.elapsed() < time {
            self.turn().unwrap();
        }
    }

    fn leader() -> Self {
        let mut rig = Self::new();
        rig.until("it opens its doors", |rig| rig.gateway.is_open());
        rig
    }

    fn order(&self, request: u32) {
        let day = self.driver.book.today.day;
        self.orders.send((day, order(request))).unwrap();
    }

    fn replies(&self) -> u64 {
        let stream = self
            .driver
            .book
            .today
            .stream(crate::today::To::Account(Account(1)));
        stream.next_number() - 1
    }

    fn saved_batches(&self) -> Vec<Arc<Batch>> {
        self.asked
            .iter()
            .filter_map(|job| match job {
                Job::Save { batch, .. } => Some(Arc::clone(batch)),
                _ => None,
            })
            .collect()
    }

    fn notices(&self) -> Vec<String> {
        self.notices.lock().unwrap().clone()
    }
}

#[test]
fn doors_open_only_when_its_own_first_message_is_on_two_disks_and_applied() {
    let mut rig = Rig::new();
    rig.batches_are_saved = false;
    rig.until("it saves its first message", |rig| {
        !rig.saved_batches().is_empty()
    });
    rig.for_a_while(Duration::from_millis(50));
    assert!(!rig.gateway.is_open());
    assert_eq!(rig.driver.applied, 0);
}

#[test]
fn a_batch_is_sent_while_it_is_still_being_saved() {
    let mut rig = Rig::leader();
    rig.batches_are_saved = false;
    rig.sent.clear();

    rig.order(1);

    rig.until("the order is sent", |rig| {
        rig.sent
            .iter()
            .any(|frame| matches!(frame, Frame::Raft { entries, .. } if !entries.is_empty()))
    });
}

#[test]
fn an_order_is_answered_only_once_two_machines_have_saved_it() {
    let mut rig = Rig::leader();
    rig.follower_answers = false;

    rig.order(1);
    rig.for_a_while(Duration::from_millis(100));
    assert_eq!(rig.replies(), 0);

    rig.follower_answers = true;
    rig.until("the reply", |rig| rig.replies() == 1);
}

#[test]
fn a_follower_far_behind_makes_the_leader_rest_for_as_long_as_one_save_took() {
    let each = Duration::from_millis(60);
    let (mut rig, request) = Rig::busy_disk_while_c_holds_nothing(17, each);

    let waited = rig.wait_for_the_next_batch(request);

    assert!(waited >= each / 2, "{waited:?}");
    assert!(waited < each * 5, "{waited:?}");
}

#[test]
fn a_follower_a_few_batches_behind_does_not_slow_the_leader() {
    let each = Duration::from_millis(60);
    let (mut rig, request) = Rig::busy_disk_while_c_holds_nothing(8, each);

    let waited = rig.wait_for_the_next_batch(request);

    assert!(waited < each / 2, "{waited:?}");
}

#[test]
fn the_leader_keeps_resting_until_the_follower_is_nearly_level() {
    let each = Duration::from_millis(60);
    for (short_by, rests) in [(8, true), (0, false)] {
        let (mut rig, request) = Rig::busy_disk_while_c_holds_nothing(17, each);
        rig.for_a_while(Duration::from_millis(5));
        let batches = rig.saved_batches();
        rig.c_is_heard(batches[batches.len() - 1 - short_by].last());

        let waited = rig.wait_for_the_next_batch(request);

        assert_eq!(waited >= each / 2, rests, "{short_by} short: {waited:?}");
    }
}

#[test]
fn a_follower_that_has_gone_silent_does_not_slow_the_leader() {
    let each = Duration::from_millis(60);
    let (mut rig, request) = Rig::busy_disk_while_c_holds_nothing(17, each);
    rig.for_a_while(Duration::from_millis(700));
    rig.order(request);
    rig.save_after(each);

    let waited = rig.wait_for_the_next_batch(request + 1);

    assert!(waited < each / 2, "{waited:?}");
}

#[test]
fn losing_the_lead_closes_the_doors_and_drops_the_orders_waiting() {
    let mut rig = Rig::leader();
    let newer = rig.driver.raft.term() + 1;

    rig.b_says(
        Message::Vote {
            term: newer,
            trial: false,
            granted: false,
            sure: true,
            candidacy: 0,
        },
        Vec::new(),
    );
    rig.order(1);
    rig.turn().unwrap();
    rig.turn().unwrap();

    assert!(!rig.gateway.is_open());
    assert!(rig.commands.try_recv().is_err());
    assert!(
        rig.notices()
            .iter()
            .any(|notice| notice.contains("not leading"))
    );
    assert_eq!(says(&rig).role, Role::Following);
    assert_eq!(says(&rig).term, newer);
}

#[test]
fn at_midnight_the_new_day_is_the_last_message_of_its_batch_and_orders_wait_for_it() {
    let mut rig = Rig::leader();
    rig.follower_answers = false;
    rig.asked.clear();
    rig.clock.store(at("20270105T000001"), Ordering::SeqCst);

    rig.until("the new day is proposed", |rig| {
        !rig.saved_batches().is_empty()
    });
    rig.order(1);
    rig.for_a_while(Duration::from_millis(100));

    let batches = rig.saved_batches();
    assert_eq!(batches.len(), 1, "nothing more until it is committed");
    let entries: Vec<Entry> = batches[0]
        .entries
        .iter()
        .map(|entry| Entry::decode(&entry.bytes).unwrap())
        .collect();
    assert_eq!(
        entries,
        [
            Entry::Command(Command::CloseMarket),
            Entry::NewDay(day("20270105"))
        ]
    );
    let ending = rig.driver.current.get();
    assert_eq!(ending.session, "OB20270104");
    let feed = ending.stream(crate::today::To::Feed);
    let before_the_close = feed.next_number();
    assert!(!feed.is_ended());

    rig.follower_answers = true;
    rig.until("the day changes", |rig| {
        rig.driver.current.get().session == "OB20270105"
    });
    assert!(feed.next_number() > before_the_close, "the close was told");
    assert!(feed.is_ended());
    let stamped = batches[0].entries[1].time;
    let next = rig
        .asked
        .iter()
        .find_map(|job| match job {
            Job::NextDay {
                day,
                after,
                opening,
            } => Some((*day, *after, opening.clone())),
            _ => None,
        })
        .expect("a file for the new day");
    assert_eq!(next.0, day("20270105"));
    assert_eq!(next.1, batches[0].last());
    assert!(next.2.iter().all(|entry| entry.time == stamped));
}

#[test]
fn a_clock_that_goes_back_does_not_take_the_time_of_a_message_back() {
    let mut rig = Rig::leader();
    rig.order(1);
    rig.until("the first reply", |rig| rig.replies() == 1);
    rig.clock.store(at("20270104T110000"), Ordering::SeqCst);

    rig.order(2);
    rig.until("the second reply", |rig| rig.replies() == 2);

    let times: Vec<u64> = rig
        .saved_batches()
        .iter()
        .flat_map(|batch| batch.entries.iter().map(|entry| entry.time))
        .collect();
    assert!(times.is_sorted(), "{times:?}");
    assert_eq!(times.last(), Some(&at(NOON)));
}

#[test]
fn a_write_that_fails_stops_the_machine() {
    let mut rig = Rig::new();

    rig.deliver(Event::Disk(Done::Failed(Error::Stopped)));

    assert!(matches!(rig.turn(), Err(Error::Stopped)));
}

fn append(term: u64, previous: u64, count: u32, committed: u64) -> Message {
    Message::Append(Append {
        term,
        round: 1,
        previous: Mark {
            term: u64::from(previous > 0),
            number: previous,
        },
        batch: (count > 0).then_some(Numbers {
            term,
            first: previous + 1,
            count,
        }),
        committed,
        proof: None,
    })
}

fn orders(time: u64, requests: &[u32]) -> Vec<peer::Entry> {
    requests
        .iter()
        .map(|&request| peer::Entry {
            time,
            bytes: Entry::Command(order(request)).encode(),
        })
        .collect()
}

#[test]
fn a_follower_applies_only_what_the_leader_says_is_committed() {
    let mut rig = Rig::new();

    rig.b_says(append(1, 0, 2, 0), orders(at(NOON), &[1, 2]));
    rig.for_a_while(Duration::from_millis(50));
    assert_eq!(rig.replies(), 0);

    rig.b_says(append(1, 2, 0, 2), Vec::new());
    rig.until("the replies", |rig| rig.replies() == 2);
    assert!(!rig.gateway.is_open());
}

#[test]
fn a_follower_whose_state_differs_from_the_leaders_stops() {
    let mut rig = Rig::new();
    rig.b_says(
        append(1, 0, 1, 1),
        vec![peer::Entry {
            time: at(NOON),
            bytes: Vec::new(),
        }],
    );
    rig.until("the first point", |rig| !rig.driver.points.is_empty());
    let ours = rig.driver.points[0];
    let say = |rig: &Rig, fingerprint| {
        rig.deliver(Event::Peer(
            Id::B,
            Frame::Check {
                term: 1,
                clock: at(NOON),
                state: Some(State {
                    number: ours.number,
                    fingerprint,
                }),
            },
        ));
    };

    say(&rig, ours.fingerprint);
    rig.turn().unwrap();
    say(&rig, ours.fingerprint ^ 1);

    assert!(matches!(rig.turn(), Err(Error::Diverged { number: 1, .. })));
}

#[test]
fn a_state_for_a_message_not_yet_applied_is_compared_when_it_is() {
    let mut rig = Rig::new();
    rig.deliver(Event::Peer(
        Id::B,
        Frame::Check {
            term: 1,
            clock: at(NOON),
            state: Some(State {
                number: 1,
                fingerprint: 0,
            }),
        },
    ));
    rig.turn().unwrap();
    rig.b_says(
        append(1, 0, 1, 1),
        vec![peer::Entry {
            time: at(NOON),
            bytes: Vec::new(),
        }],
    );

    let ended = std::iter::repeat_with(|| rig.turn())
        .take(100)
        .find_map(Result::err);

    assert!(matches!(ended, Some(Error::Diverged { .. })));
}

#[test]
fn a_follower_warns_of_a_clock_more_than_a_second_from_the_leaders() {
    let mut rig = Rig::new();
    let warned = |rig: &Rig| {
        rig.notices()
            .iter()
            .filter(|notice| notice.contains("milliseconds apart"))
            .count()
    };
    rig.b_says(append(1, 0, 0, 0), Vec::new());
    let say = |rig: &Rig, term, clock| {
        rig.deliver(Event::Peer(
            Id::B,
            Frame::Check {
                term,
                clock,
                state: None,
            },
        ));
    };

    say(&rig, 1, at("20270104T120001"));
    say(&rig, 7, at("20270104T130000"));
    rig.turn().unwrap();
    assert_eq!(warned(&rig), 0);

    say(&rig, 1, at("20270104T115958.500"));
    say(&rig, 1, at("20270104T115958.500"));
    rig.turn().unwrap();
    assert_eq!(warned(&rig), 1);
}

#[test]
fn a_follower_with_an_empty_log_takes_the_day_of_the_first_batch() {
    let mut start = fresh_start();
    start.day = day("19700101");
    start.opening = Vec::new();
    let mut rig = Rig::with(start);

    rig.deliver(Event::Peer(
        Id::B,
        Frame::Raft {
            message: append(1, 0, 1, 0),
            day: 20_270_103,
            entries: opening(at(NOON))[..1].to_vec(),
        },
    ));
    rig.turn().unwrap();

    assert_eq!(rig.driver.current.get().session, "OB20270103");
    let first_day = rig
        .asked
        .iter()
        .position(|job| matches!(job, Job::FirstDay(_)));
    let save = rig
        .asked
        .iter()
        .position(|job| matches!(job, Job::Save { .. }));
    assert!(first_day.unwrap() < save.unwrap(), "the file first");
}

fn far_ahead() -> Start {
    let mut start = fresh_start();
    start.log = Log::new(Mark {
        term: 1,
        number: 100,
    });
    start.ballot.term = 1;
    start.oldest = 100;
    start.opening_through = 100;
    start.end = 100;
    start
}

#[test]
fn a_leader_that_cannot_send_what_a_follower_needs_says_so_and_sends_no_batch() {
    let mut rig = Rig::with(far_ahead());
    rig.follower_answers = false;
    rig.until("it asks for votes", |rig| !rig.sent.is_empty());
    rig.follower_answers = true;
    let asked = rig.sent.clone();
    asked.iter().for_each(|frame| rig.answer(frame));
    rig.until("it leads", |rig| rig.driver.leading);
    rig.follower_answers = false;
    rig.for_a_while(Duration::from_millis(20));
    let round = rig.sent.iter().rev().find_map(|frame| match frame {
        Frame::Raft {
            message: Message::Append(append),
            ..
        } => Some(append.round),
        _ => None,
    });
    rig.sent.clear();

    rig.b_says(
        Message::Appended(Appended {
            term: rig.driver.raft.term(),
            round: round.unwrap(),
            accepted: false,
            through: 3,
            sure: true,
            nonce: 1,
        }),
        Vec::new(),
    );
    rig.for_a_while(Duration::from_millis(120));

    let said: Vec<String> = rig.notices();
    assert_eq!(
        said.iter()
            .filter(|notice| notice.contains("the oldest this machine can send follows 100"))
            .count(),
        1,
        "{said:?}"
    );
    assert!(rig.sent.iter().all(|frame| !matches!(
        frame,
        Frame::Raft { entries, .. } if !entries.is_empty()
    )));
}

#[test]
fn a_batch_no_longer_in_memory_is_asked_of_the_disk_and_nothing_overtakes_it() {
    let mut rig = Rig::leader();
    rig.sent.clear();
    let stored = Arc::new(Batch {
        day: 20_270_104,
        term: 1,
        first: 1,
        entries: vec![peer::Entry {
            time: at(NOON),
            bytes: Vec::new(),
        }],
    });
    rig.driver.forget_from(1);
    rig.driver.last = 1;
    let batch = append(1, 0, 1, 1);
    let heartbeat = append(1, 1, 0, 1);

    rig.driver.send(Id::B, batch, &rig.peers);
    rig.driver.send(Id::B, heartbeat, &rig.peers);
    rig.follower_answers = false;
    assert!(rig.to_b.try_recv().is_err(), "nothing before the batch");
    let asked = std::iter::from_fn(|| rig.jobs.try_recv().ok())
        .filter(|job| matches!(job, Job::Load { from: 1, .. }))
        .count();
    assert_eq!(asked, 1);

    let generation = rig.driver.generation;
    rig.deliver(Event::Disk(Done::Loaded {
        from: 1,
        generation: generation - 1,
        batches: vec![Arc::clone(&stored)],
    }));
    rig.turn().unwrap();
    assert!(rig.driver.recent.is_empty(), "read before a removal");

    rig.deliver(Event::Disk(Done::Loaded {
        from: 1,
        generation,
        batches: vec![stored],
    }));
    rig.turn().unwrap();
    let sent: Vec<usize> = rig
        .sent
        .iter()
        .filter_map(|frame| match frame {
            Frame::Raft {
                message: Message::Append(append),
                entries,
                ..
            } if append.round == 1 => Some(entries.len()),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [1, 0]);
}

const FIRST: &str = "20270104";
const SECOND: &str = "20270105";

fn write(log: &mut openbell_sequencer::Log, entries: &[Entry]) {
    let bytes: Vec<Vec<u8>> = entries.iter().map(|entry| entry.encode()).collect();
    let entries: Vec<openbell_sequencer::Entry<'_>> = bytes
        .iter()
        .map(|bytes| openbell_sequencer::Entry {
            time: at(NOON),
            bytes,
        })
        .collect();
    log.append(1, &entries).unwrap();
}

fn first_day(folder: &std::path::Path, last_of_the_day: Entry) -> openbell_sequencer::Log {
    let path = folder.join(format!("{FIRST}.log"));
    let mut log = openbell_sequencer::Log::create(&path, header(day(FIRST))).unwrap();
    write(&mut log, &[Entry::Empty]);
    write(
        &mut log,
        &[Entry::Command(Command::CloseMarket), last_of_the_day],
    );
    log
}

fn save_ballot(folder: &std::path::Path, unsure: bool) {
    openbell_sequencer::Ballot {
        term: 1,
        vote: None,
        unsure,
    }
    .save_on(&OsDisk, &folder.join("ballot"))
    .unwrap();
}

fn unsure_on_disk(folder: &std::path::Path) -> bool {
    match openbell_sequencer::Ballot::load_on(&OsDisk, &folder.join("ballot")).unwrap() {
        openbell_sequencer::Loaded::Good(ballot) => ballot.unsure,
        other => panic!("{other:?}"),
    }
}

fn opened(folder: &std::path::Path) -> (Files<OsDisk>, Start) {
    Files::open(OsDisk, folder.to_owned()).unwrap()
}

#[test]
fn an_empty_folder_gets_a_file_before_any_day_and_is_unsure() {
    let folder = tempfile::tempdir().unwrap();

    let (_files, start) = opened(folder.path());

    assert!(start.ballot.unsure);
    assert_eq!(start.day, day("19700101"));
    assert_eq!((start.end, start.oldest), (0, 0));
    assert!(folder.path().join("19700101.log").exists());
}

#[test]
fn a_good_ballot_with_no_log_is_saved_as_unsure_first() {
    let folder = tempfile::tempdir().unwrap();
    save_ballot(folder.path(), false);

    let (_files, start) = opened(folder.path());

    assert!(start.ballot.unsure);
    assert_eq!(start.ballot.term, 1);
    assert!(unsure_on_disk(folder.path()));
}

#[test]
fn a_log_that_had_to_be_cut_makes_the_machine_unsure_on_disk() {
    let folder = tempfile::tempdir().unwrap();
    save_ballot(folder.path(), false);
    drop(first_day(folder.path(), Entry::Empty));
    assert!(!opened(folder.path()).1.ballot.unsure);
    let path = folder.path().join(format!("{FIRST}.log"));
    let length = std::fs::metadata(&path).unwrap().len();
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len(length - 1).unwrap();

    let (_files, start) = opened(folder.path());

    assert!(start.ballot.unsure);
    assert!(unsure_on_disk(folder.path()));
    assert_eq!(start.end, 1);
}

#[test]
fn a_missing_or_damaged_ballot_means_unsure() {
    let folder = tempfile::tempdir().unwrap();
    drop(first_day(folder.path(), Entry::Empty));

    assert!(opened(folder.path()).1.ballot.unsure);
    std::fs::write(folder.path().join("ballot"), b"nonsense").unwrap();
    assert!(opened(folder.path()).1.ballot.unsure);
}

fn two_days(folder: &std::path::Path, last_of_the_first: Entry) {
    let first = first_day(folder, last_of_the_first);
    let path = folder.join(format!("{SECOND}.log"));
    let header = header(day(SECOND));
    let opening = [openbell_sequencer::Entry {
        time: at(NOON),
        bytes: &Entry::Command(Command::OpenMarket).encode(),
    }];
    let mut second = first
        .next_file_on(&OsDisk, &path, header, 3, &opening)
        .unwrap();
    write(&mut second, &[Entry::Empty]);
}

fn numbers(files: &Files<OsDisk>, from: u64) -> Vec<u64> {
    files
        .load(from)
        .unwrap()
        .iter()
        .flat_map(|batch| batch.first..=batch.last())
        .collect()
}

#[test]
fn a_file_behind_a_new_day_can_still_be_sent() {
    let folder = tempfile::tempdir().unwrap();
    two_days(folder.path(), Entry::NewDay(day(SECOND)));

    let (files, start) = opened(folder.path());

    assert_eq!((start.oldest, start.opening_through, start.end), (0, 3, 4));
    assert_eq!(numbers(&files, 1), [1, 2, 3]);
    assert_eq!(numbers(&files, 3), [2, 3]);
    assert_eq!(numbers(&files, 4), [4]);
}

#[test]
fn a_file_of_a_day_that_one_machine_ended_by_itself_is_not_sent() {
    let folder = tempfile::tempdir().unwrap();
    two_days(folder.path(), Entry::Command(Command::CloseMarket));

    let (files, start) = opened(folder.path());

    assert_eq!(start.oldest, 3);
    assert!(numbers(&files, 1).is_empty());
    assert_eq!(numbers(&files, 4), [4]);
}

#[test]
fn a_version_one_file_of_an_earlier_day_is_left_exactly_as_it_was() {
    let folder = tempfile::tempdir().unwrap();
    two_days(folder.path(), Entry::NewDay(day(SECOND)));
    let path = folder.path().join(format!("{FIRST}.log"));
    let mut old = [
        &b"OBELLLOG\0\x01"[..],
        &header(day(FIRST)).trading_day.to_be_bytes(),
        &header(day(FIRST)).rules_version.to_be_bytes(),
    ]
    .concat();
    old.extend_from_slice(&crc32fast::hash(&old).to_be_bytes());

    for contents in [old, b"not a log at all".to_vec()] {
        std::fs::write(&path, &contents).unwrap();

        let (_files, start) = opened(folder.path());

        assert_eq!(start.oldest, 3);
        assert_eq!(std::fs::read(&path).unwrap(), contents);
    }
}

#[test]
fn what_was_saved_beyond_a_day_is_not_sent_from_its_file() {
    let folder = tempfile::tempdir().unwrap();
    let mut first = first_day(folder.path(), Entry::NewDay(day(SECOND)));
    write(&mut first, &[Entry::Empty]);
    let path = folder.path().join(format!("{SECOND}.log"));
    drop(
        first
            .next_file_on(&OsDisk, &path, header(day(SECOND)), 3, &[])
            .unwrap(),
    );
    drop(first);

    let (files, start) = opened(folder.path());

    assert_eq!((start.opening_through, start.end), (3, 4));
    assert_eq!(start.last_time, at(NOON));
    assert_eq!(numbers(&files, 2), [2, 3]);
    assert_eq!(numbers(&files, 4), [4]);
}

#[test]
fn another_deposit_gives_another_setup_to_compare() {
    let ours = config().setup;
    let mut theirs = ours.clone();
    let deposit = theirs
        .iter_mut()
        .find_map(|command| match command {
            Command::DepositCash { amount, .. } => Some(amount),
            _ => None,
        })
        .unwrap();
    *deposit += 1;

    assert_ne!(fingerprint_of(&ours), fingerprint_of(&theirs));
    assert_eq!(fingerprint_of(&ours), fingerprint_of(&config().setup));
}

#[test]
fn a_new_leader_with_much_to_apply_lets_nobody_in_until_it_has() {
    let mut rig = Rig::new();
    let requests: Vec<u32> = (1..=2_500).collect();
    rig.b_says(append(1, 0, 2_500, 0), orders(at(NOON), &requests));

    rig.until("it leads", |rig| says(rig).role != Role::Following);
    assert_eq!(says(&rig).role, Role::Leading);
    rig.until("the orders are confirmed", |rig| {
        says(rig).confirmed >= 2_500
    });
    assert!(!rig.gateway.is_open());
    rig.until("it opens its doors", |rig| rig.gateway.is_open());

    assert_eq!(rig.replies(), 2_500);
}

#[test]
fn a_follower_stops_applying_where_the_committed_number_is() {
    let mut rig = Rig::new();

    rig.b_says(append(1, 0, 3, 1), orders(at(NOON), &[1, 2, 3]));
    rig.for_a_while(Duration::from_millis(50));

    assert_eq!(rig.replies(), 1);
}

#[test]
fn a_person_who_joined_keeps_their_account_past_midnight() {
    let person = Account(openbell_protocol::door::FIRST_ACCOUNT);
    let mut rig = Rig::leader();
    let join = Command::Join {
        account: person,
        amount: 50_000,
    };
    rig.orders.send((day(FIRST), join)).unwrap();
    rig.until("they join", |rig| rig.driver.book.engine.joined(person));

    rig.clock.store(at("20270105T000001"), Ordering::SeqCst);
    rig.until("the day changes", |rig| {
        rig.driver.current.get().session == "OB20270105"
    });

    assert!(rig.driver.book.engine.joined(person));
}

#[test]
fn an_order_sent_on_another_day_is_not_taken() {
    let mut rig = Rig::leader();

    rig.orders.send((day("20270103"), order(1))).unwrap();
    rig.order(2);
    rig.until("a reply", |rig| rig.replies() > 0);
    rig.for_a_while(Duration::from_millis(20));

    assert_eq!(rig.replies(), 1);
}

#[test]
fn a_new_day_that_has_already_begun_changes_nothing() {
    let mut rig = Rig::new();
    let again = peer::Entry {
        time: at(NOON),
        bytes: Entry::NewDay(day(FIRST)).encode(),
    };
    let today = rig.driver.current.get();

    rig.b_says(append(1, 0, 1, 1), vec![again]);
    rig.until("it is applied", |rig| rig.driver.applied == 1);

    assert!(Arc::ptr_eq(&today, &rig.driver.current.get()));
    assert!(
        !rig.asked
            .iter()
            .any(|job| matches!(job, Job::NextDay { .. }))
    );
}

#[test]
fn a_third_batch_waits_until_one_of_two_is_saved() {
    let mut rig = Rig::leader();
    rig.batches_are_saved = false;
    rig.asked.clear();

    for request in 1..=3 {
        rig.order(request);
        rig.until("the order is taken or must wait", |rig| {
            rig.saved_batches().len() == request.min(2) as usize
        });
    }
    rig.for_a_while(Duration::from_millis(20));

    assert_eq!(rig.saved_batches().len(), 2);
}

#[test]
fn no_more_orders_are_taken_while_too_many_are_uncommitted() {
    let mut rig = Rig::leader();
    rig.asked.clear();
    let last = rig.driver.last;
    rig.driver.last = rig.driver.applied + MOST_UNCOMMITTED;

    rig.order(1);
    rig.turn().unwrap();
    assert!(rig.saved_batches().is_empty());

    rig.driver.last = last;
    rig.until("the reply", |rig| rig.replies() == 1);
}

#[test]
fn a_lone_order_is_saved_on_the_turn_it_arrives() {
    let mut rig = Rig::leader();
    rig.asked.clear();

    rig.order(1);
    rig.turn().unwrap();

    assert_eq!(rig.saved_batches().len(), 1);
    assert_eq!(rig.saved_batches()[0].entries.len(), 1);
}

#[test]
fn what_is_waiting_goes_into_one_batch_up_to_the_most_it_holds() {
    let mut rig = Rig::leader();
    rig.asked.clear();

    for request in 1..=MOST_IN_A_BATCH as u32 + 5 {
        rig.order(request);
    }
    rig.until("both are proposed", |rig| rig.saved_batches().len() == 2);

    let sizes: Vec<usize> = rig
        .saved_batches()
        .iter()
        .map(|batch| batch.entries.len())
        .collect();
    assert_eq!(sizes, [MOST_IN_A_BATCH, 5]);
    rig.until("all are answered", |rig| {
        rig.replies() == MOST_IN_A_BATCH as u64 + 5
    });
}

fn longest_message() -> Vec<u8> {
    let account = Account(u32::MAX);
    let symbol = Symbol(*b"AAPL    ");
    let client_order_id = ClientOrderId([b'x'; 14]);
    let time_in_force = TimeInForce::Day;
    let (request, shares, price, amount) = (u32::MAX, u32::MAX, u64::MAX, u64::MAX);
    [
        Command::AddStock { symbol },
        Command::OpenAccount { account },
        Command::Join { account, amount },
        Command::DepositCash { account, amount },
        Command::DepositShares {
            account,
            symbol,
            shares: amount,
        },
        Command::OpenMarket,
        Command::CloseMarket,
        Command::Enter {
            account,
            request,
            side: Side::Buy,
            shares,
            symbol,
            price,
            time_in_force,
            client_order_id,
        },
        Command::Replace {
            account,
            original: request,
            request,
            shares,
            price,
            time_in_force,
            client_order_id,
        },
        Command::Cancel {
            account,
            request,
            shares,
        },
        Command::Refuse {
            account,
            request,
            reason: u16::MAX,
            client_order_id,
        },
    ]
    .into_iter()
    .map(|command| Entry::Command(command).encode())
    .max_by_key(Vec::len)
    .unwrap()
}

#[test]
fn a_full_batch_of_the_longest_message_fits_in_the_log_and_in_one_frame() {
    let longest = longest_message();
    let folder = tempfile::tempdir().unwrap();
    let mut log = first_day(folder.path(), Entry::Empty);
    let entries = vec![
        openbell_sequencer::Entry {
            time: at(NOON),
            bytes: &longest,
        };
        MOST_IN_A_BATCH
    ];
    log.append(1, &entries).unwrap();

    let frame = Frame::Raft {
        message: Message::Append(Append {
            term: 1,
            round: 1,
            previous: Mark::default(),
            batch: Some(Numbers {
                term: 1,
                first: 1,
                count: MOST_IN_A_BATCH as u32,
            }),
            committed: 0,
            proof: Some(openbell_raft::Proof {
                nonce: 1,
                end: 1,
                third_is_sure: true,
            }),
        }),
        day: 20_270_104,
        entries: vec![
            peer::Entry {
                time: at(NOON),
                bytes: longest.clone(),
            };
            MOST_IN_A_BATCH
        ],
    };
    let mut bytes = Vec::new();
    frame.encode(&mut bytes);
    let read = peer::read_frame(&mut bytes.as_slice(), &mut Vec::new()).unwrap();

    assert_eq!(read, frame);
}

#[test]
fn a_full_batch_in_the_log_is_read_back_whole_to_be_sent() {
    let folder = tempfile::tempdir().unwrap();
    let mut log = first_day(folder.path(), Entry::Empty);
    let before = log.end().number;
    let requests: Vec<u32> = (1..=MOST_IN_A_BATCH as u32).collect();
    let full: Vec<Entry> = requests
        .iter()
        .map(|&request| Entry::Command(order(request)))
        .collect();
    write(&mut log, &full);
    drop(log);

    let (files, start) = opened(folder.path());

    assert_eq!(start.end, before + MOST_IN_A_BATCH as u64);
    let loaded = files.load(before + 1).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].entries, orders(at(NOON), &requests));
}

fn sent_to_b(rig: &Rig) -> usize {
    rig.to_b.try_iter().count()
}

#[test]
fn only_a_batch_of_the_right_term_is_sent_and_removing_it_frees_what_was_held() {
    let mut rig = Rig::leader();
    let older = append(1, 0, 1, 0);
    let other_term = append(rig.driver.raft.term() + 1, 0, 1, 0);
    let heartbeat = append(1, 1, 0, 1);

    rig.driver.send(Id::B, older, &rig.peers);
    assert_eq!(sent_to_b(&rig), 1);
    rig.driver.send(Id::B, other_term, &rig.peers);
    rig.driver.send(Id::B, heartbeat, &rig.peers);
    assert_eq!(sent_to_b(&rig), 0);

    rig.driver.forget_from(1);
    rig.driver.send(Id::B, heartbeat, &rig.peers);
    assert_eq!(sent_to_b(&rig), 1);
    rig.driver.load(1);
    let loads = rig
        .jobs
        .try_iter()
        .filter(|job| matches!(job, Job::Load { .. }))
        .count();
    assert_eq!(
        loads, 2,
        "a load of what was removed must not block the next"
    );
}

#[test]
fn a_change_of_leader_forgets_what_was_held_and_who_was_too_far_behind() {
    let mut rig = Rig::leader();
    let batch = append(1, 0, 1, 0);
    let missing = append(rig.driver.raft.term() + 1, 0, 1, 0);
    rig.driver.send(Id::B, missing, &rig.peers);

    rig.driver.set_leading(false, &rig.gateway);
    rig.driver.send(Id::B, append(1, 1, 0, 1), &rig.peers);
    assert_eq!(sent_to_b(&rig), 1);

    rig.driver.too_far_behind = [true; 3];
    rig.driver.set_leading(true, &rig.gateway);
    rig.driver.send(Id::B, batch, &rig.peers);
    assert_eq!(sent_to_b(&rig), 1);
}

#[test]
fn a_batch_stays_in_memory_until_it_is_applied() {
    let mut rig = Rig::new();
    rig.b_says(append(1, 0, 1, 0), orders(at(NOON), &[1]));
    rig.until("it is kept", |rig| !rig.driver.recent.is_empty());

    rig.driver.recent_bytes += MOST_RECENT_BYTES;
    rig.driver.forget_old_batches();
    assert_eq!(rig.driver.recent.len(), 1);

    rig.driver.applied = 1;
    rig.driver.forget_old_batches();
    assert!(rig.driver.recent.is_empty());
}

#[test]
fn a_second_state_is_awaited_once_the_first_was_compared() {
    let empty = || {
        vec![peer::Entry {
            time: at(NOON),
            bytes: Vec::new(),
        }]
    };
    let say = |rig: &Rig, number, fingerprint| {
        rig.deliver(Event::Peer(
            Id::B,
            Frame::Check {
                term: 1,
                clock: at(NOON),
                state: Some(State {
                    number,
                    fingerprint,
                }),
            },
        ));
    };
    let mut rig = Rig::new();
    let ours = rig.driver.book.engine.fingerprint();
    say(&rig, 1, ours);
    rig.turn().unwrap();
    rig.b_says(append(1, 0, 1, 1), empty());
    rig.until("the first is applied", |rig| rig.driver.applied == 1);

    say(&rig, 2, ours ^ 1);
    rig.turn().unwrap();
    rig.b_says(append(1, 1, 1, 2), empty());
    let ended = std::iter::repeat_with(|| rig.turn())
        .take(100)
        .find_map(Result::err);

    assert!(matches!(ended, Some(Error::Diverged { number: 2, .. })));
}

#[test]
fn the_disk_does_nothing_more_after_a_write_fails() {
    let folder = tempfile::tempdir().unwrap();
    let (files, _) = opened(folder.path());
    let (jobs, work) = channel();
    let batch = Arc::new(Batch {
        day: 19_700_101,
        term: 1,
        first: 99,
        entries: orders(at(NOON), &[1]),
    });
    jobs.send(Job::Save { batch, ticket: 1 }).unwrap();
    let ballot = fresh_start().ballot;
    jobs.send(Job::Ballot { ballot, ticket: 2 }).unwrap();
    drop(jobs);
    let (told, done) = channel();

    files.work(&work, |result| told.send(result).is_ok());

    let done: Vec<Done> = done.try_iter().collect();
    assert!(matches!(done[..], [Done::Failed(_)]));
}

#[test]
fn a_file_whose_last_message_has_another_term_is_not_sent() {
    let folder = tempfile::tempdir().unwrap();
    drop(first_day(folder.path(), Entry::NewDay(day(SECOND))));
    let path = folder.path().join(format!("{SECOND}.log"));
    let previous = openbell_sequencer::Mark { term: 2, number: 3 };
    drop(
        openbell_sequencer::Log::create_with_on(&OsDisk, &path, header(day(SECOND)), previous, &[])
            .unwrap(),
    );

    let (files, start) = opened(folder.path());

    assert_eq!(start.oldest, 3);
    assert!(numbers(&files, 1).is_empty());
}

fn says(rig: &Rig) -> Status {
    *rig.driver.status.lock().unwrap()
}

#[test]
fn it_publishes_its_name_role_term_and_how_far_it_has_got() {
    let mut rig = Rig::new();
    assert_eq!(
        says(&rig),
        Status {
            machine: 0,
            role: Role::Following,
            term: 0,
            saved: 0,
            confirmed: 0,
        }
    );

    rig.until("trading", |rig| says(rig).role == Role::Trading);
    let before = says(&rig);
    assert_eq!(before.term, rig.driver.raft.term());
    rig.order(1);
    rig.until("the reply", |rig| rig.replies() == 1);

    assert_eq!(says(&rig).saved, before.saved + 1);
    assert_eq!(says(&rig).confirmed, before.confirmed + 1);
}

#[test]
fn a_message_counts_as_saved_only_once_the_disk_says_so() {
    let mut rig = Rig::leader();
    let before = says(&rig);
    rig.saves_told = rig.saved_batches().len();
    rig.batches_are_saved = false;

    rig.order(1);
    rig.until("the order is proposed", |rig| {
        rig.saved_batches().len() > rig.saves_told
    });
    rig.for_a_while(Duration::from_millis(30));
    assert_eq!(says(&rig).saved, before.saved);
    assert_eq!(says(&rig).confirmed, before.confirmed);

    rig.save_after(Duration::ZERO);
    assert_eq!(says(&rig).saved, before.saved + 1);
}

#[test]
fn what_is_removed_from_the_log_no_longer_counts_as_saved() {
    let mut rig = Rig::new();
    rig.batches_are_saved = false;
    rig.b_says(append(1, 0, 2, 0), orders(at(NOON), &[1, 2]));
    rig.turn().unwrap();
    assert_eq!(says(&rig).saved, 0);

    rig.b_says(append(2, 0, 1, 0), orders(at(NOON), &[3]));
    rig.for_a_while(Duration::from_millis(30));

    assert!(
        rig.asked
            .iter()
            .any(|job| matches!(job, Job::Remove { from: 1, .. }))
    );
    assert_eq!(says(&rig).saved, 0);
}

#[test]
fn what_was_saved_and_is_then_removed_no_longer_counts_either() {
    let mut rig = Rig::new();
    rig.b_says(append(1, 0, 2, 0), orders(at(NOON), &[1, 2]));
    rig.until("both are saved", |rig| says(rig).saved == 2);
    rig.batches_are_saved = false;

    rig.b_says(append(2, 0, 1, 0), orders(at(NOON), &[3]));
    rig.turn().unwrap();

    assert_eq!(says(&rig).saved, 0);
}

#[test]
fn someone_reading_the_status_slowly_does_not_hold_the_machine_up() {
    let mut rig = Rig::leader();
    let status = Arc::clone(&rig.driver.status);
    let (let_go, waiting) = channel::<()>();
    let (holding, held) = channel();
    let reader = std::thread::spawn(move || {
        let _slow = status.lock().unwrap();
        holding.send(()).unwrap();
        let _or_give_up = waiting.recv_timeout(AT_MOST * 2);
    });
    held.recv().unwrap();

    let started = Instant::now();
    rig.order(1);
    rig.until("the reply", |rig| rig.replies() == 1);

    assert!(started.elapsed() < AT_MOST);
    let_go.send(()).unwrap();
    reader.join().unwrap();
}
