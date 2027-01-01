use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;

use openbell_engine::{ClientOrderId, TimeInForce};
use openbell_protocol::itch::{Side, Symbol};
use openbell_raft::{Append, Appended, Ballot, Batch as Numbers, Log, Mark};

use super::*;
use crate::clock::parse_time;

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
        let (orders, commands) = sync_channel(1_024);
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
        while self.to_c.try_recv().is_ok() {}
        Ok(())
    }

    fn deliver(&self, event: Event) {
        assert!(self.inbox.send(event).is_ok(), "room in the inbox");
    }

    fn from_b(&self, message: Message, entries: Vec<peer::Entry>) {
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
        self.from_b(reply, Vec::new());
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let started = Instant::now();
        while !done(self) {
            assert!(started.elapsed() < AT_MOST, "never: {what}");
            self.turn().unwrap();
        }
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
fn losing_the_lead_closes_the_doors_and_drops_the_orders_waiting() {
    let mut rig = Rig::leader();
    let newer = rig.driver.raft.term() + 1;

    rig.from_b(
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
    assert_eq!(rig.driver.current.get().session, "OB20270104");

    rig.follower_answers = true;
    rig.until("the day changes", |rig| {
        rig.driver.current.get().session == "OB20270105"
    });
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

    rig.from_b(append(1, 0, 2, 0), orders(at(NOON), &[1, 2]));
    rig.for_a_while(Duration::from_millis(50));
    assert_eq!(rig.replies(), 0);

    rig.from_b(append(1, 2, 0, 2), Vec::new());
    rig.until("the replies", |rig| rig.replies() == 2);
    assert!(!rig.gateway.is_open());
}

#[test]
fn a_follower_whose_state_differs_from_the_leaders_stops() {
    let mut rig = Rig::new();
    rig.from_b(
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
    rig.from_b(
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
    rig.from_b(append(1, 0, 0, 0), Vec::new());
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
            entries: orders(at(NOON), &[1]),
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

    rig.from_b(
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
