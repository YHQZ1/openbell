use std::fs::File;
use std::io::{self, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::process::{Command as Process, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use openbell_exchange::{Clock, Config, Error, Options, Server};
use openbell_protocol::door::Request;
use openbell_protocol::itch::Side;
use openbell_protocol::ouch::{Outbound, TimeInForce};
use openbell_protocol::soup::ClientPacket;
use openbell_sequencer::{Disk, DiskFile, OsDisk};

use crate::common::{
    BINARY, Client, DOOR, Exchange, FEED, Home, PATIENCE, Told, USERS, WEB, decode_replies, encode,
    enter, is_closed, rebuild,
};

#[derive(Clone, Copy, Default, PartialEq)]
enum Syncs {
    #[default]
    Work,
    Wait,
    Fail,
}

#[derive(Clone, Default)]
pub(crate) struct Switch(Arc<(Mutex<Syncs>, Condvar)>, Arc<Mutex<Option<u64>>>);

impl Switch {
    pub(crate) fn break_after(&self, operations: Option<u64>) {
        *self.1.lock().unwrap() = operations;
    }

    fn operation(&self) -> io::Result<()> {
        let mut left = self.1.lock().unwrap();
        match left.as_mut() {
            Some(0) => Err(io::Error::other("the disk is broken")),
            Some(left) => {
                *left -= 1;
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn set(&self, syncs: Syncs) {
        *self.0.0.lock().unwrap() = syncs;
        self.0.1.notify_all();
    }
}

pub(crate) struct SwitchedFile {
    file: File,
    switch: Switch,
}

impl Disk for Switch {
    type File = SwitchedFile;

    fn open(&self, path: &Path) -> io::Result<SwitchedFile> {
        Ok(SwitchedFile {
            file: OsDisk.open(path)?,
            switch: self.clone(),
        })
    }

    fn open_or_create(&self, path: &Path) -> io::Result<SwitchedFile> {
        self.operation()?;
        Ok(SwitchedFile {
            file: OsDisk.open_or_create(path)?,
            switch: self.clone(),
        })
    }

    fn exists(&self, path: &Path) -> io::Result<bool> {
        OsDisk.exists(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.operation()?;
        OsDisk.rename(from, to)
    }

    fn sync_directory(&self, path: &Path) -> io::Result<()> {
        self.operation()?;
        OsDisk.sync_directory(path)
    }
}

impl DiskFile for SwitchedFile {
    fn try_lock(&self) -> io::Result<bool> {
        DiskFile::try_lock(&self.file)
    }

    fn length(&self) -> io::Result<u64> {
        DiskFile::length(&self.file)
    }

    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        DiskFile::read_at(&self.file, buffer, offset)
    }

    fn write_at(&mut self, bytes: &[u8], offset: u64) -> io::Result<()> {
        self.switch.operation()?;
        DiskFile::write_at(&mut self.file, bytes, offset)
    }

    fn truncate(&mut self, length: u64) -> io::Result<()> {
        DiskFile::truncate(&mut self.file, length)
    }

    fn sync(&mut self) -> io::Result<()> {
        let (syncs, changed) = &*self.switch.0;
        let syncs = changed
            .wait_while(syncs.lock().unwrap(), |syncs| *syncs == Syncs::Wait)
            .unwrap();
        if *syncs == Syncs::Fail {
            return Err(io::Error::other("the disk is broken"));
        }
        self.switch.operation()?;
        DiskFile::sync(&mut self.file)
    }
}

pub(crate) fn serve(home: &Home, logs: &Path, switch: &Switch, clock: Clock) -> Server {
    let clock = Arc::new(Mutex::new(clock));
    let started = Instant::now();
    loop {
        let shared = Arc::clone(&clock);
        let clock = Box::new(move || shared.lock().unwrap()());
        match try_serve(home, logs, switch, clock) {
            Ok(server) => return server,
            Err(Error::Log(openbell_sequencer::Error::Locked)) if started.elapsed() < PATIENCE => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("{error}"),
        }
    }
}

pub(crate) fn try_serve(
    home: &Home,
    logs: &Path,
    switch: &Switch,
    clock: Clock,
) -> Result<Server, Error> {
    let options = Options {
        logs: logs.to_owned(),
        orders: TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
        feed: TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
        door: Some(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap()),
        clock,
        trace: None,
        cluster: None,
    };
    Server::start(
        switch.clone(),
        Config::load(&home.config()).unwrap(),
        options,
    )
}

fn stopped_at(time: u64) -> Clock {
    Box::new(move || time)
}

fn buy(user_ref: u32) -> openbell_protocol::ouch::Inbound {
    enter(user_ref, Side::Buy, 1, "AAPL", 2_000_000, TimeInForce::Day)
}

#[test]
fn nothing_is_sent_until_the_input_is_saved() {
    let home = Home::new();
    let switch = Switch::default();
    let server = serve(
        &home,
        &home.logs(),
        &switch,
        stopped_at(home.at("000000") + 7),
    );
    let asha = Client::join(server.orders, USERS[0], 1);
    let feed = Client::join(server.feed, FEED, 1);
    feed.messages(3);

    switch.set(Syncs::Wait);
    asha.send(&buy(1));
    asha.hears_nothing_for(Duration::from_millis(1_500));
    feed.hears_nothing_for(Duration::from_millis(100));
    let late = Client::join(server.orders, USERS[0], 1);
    late.hears_nothing_for(Duration::from_millis(100));

    switch.set(Syncs::Work);
    assert_eq!(asha.messages(1), late.messages(1));
    assert_eq!(feed.messages(1).len(), 1);
}

#[test]
fn after_a_failed_sync_nothing_more_is_confirmed() {
    let home = Home::new();
    let switch = Switch::default();
    let server = serve(
        &home,
        &home.logs(),
        &switch,
        stopped_at(home.at("000000") + 7),
    );
    let asha = Client::join(server.orders, USERS[0], 1);
    let feed = Client::join(server.feed, FEED, 1);
    feed.messages(3);
    asha.send(&buy(1));
    asha.replies(1);
    feed.messages(1);

    switch.set(Syncs::Fail);
    let failed = Instant::now();
    asha.send(&buy(2));
    for client in [&asha, &feed] {
        let next = client.next_message();
        assert!(next.is_err(), "{next:?}");
        assert!(is_closed(&client.socket));
    }
    assert!(
        failed.elapsed() < Duration::from_secs(5),
        "closed at once, not for being idle"
    );
    let (ended, error) = channel();
    thread::spawn(move || ended.send(server.wait()));
    let error = error.recv_timeout(PATIENCE).expect("the exchange stops");
    assert!(
        matches!(error, Error::Log(openbell_sequencer::Error::Io(_))),
        "{error}"
    );
    assert!(error.to_string().contains("the disk is broken"), "{error}");
}

#[test]
fn a_burst_larger_than_the_queue_loses_nothing() {
    const ORDERS: u32 = 10_000;
    let home = Home::new();
    let switch = Switch::default();
    let server = serve(
        &home,
        &home.logs(),
        &switch,
        stopped_at(home.at("000000") + 7),
    );
    let asha = Client::join(server.orders, USERS[0], 1);

    switch.set(Syncs::Wait);
    let sending = asha.socket.try_clone().unwrap();
    let sender = thread::spawn(move || {
        for user_ref in 1..=ORDERS {
            let mut message = Vec::new();
            enter(user_ref, Side::Buy, 1, "AAPL", 10_000, TimeInForce::Day).encode(&mut message);
            let packet = encode(&ClientPacket::UnsequencedData(&message));
            (&sending).write_all(&packet).unwrap();
        }
    });
    thread::sleep(Duration::from_millis(500));
    switch.set(Syncs::Work);
    sender.join().unwrap();

    let heard = asha.messages(ORDERS as usize);
    for (reply, expected) in decode_replies(&heard).iter().zip(1..) {
        assert!(
            matches!(reply, Outbound::Accepted { order, .. } if order.user_ref == expected),
            "{expected}: {reply:?}"
        );
    }
    let again = Client::join(server.orders, USERS[0], 1);
    assert_eq!(again.messages(ORDERS as usize), heard);
}

#[test]
fn replay_uses_the_time_in_the_log_even_if_the_clock_went_back() {
    let home = Home::new();
    let midnight = home.at("000000");
    let mut time = midnight + 1_000_000;
    let backwards = Box::new(move || {
        time -= 1_000;
        time
    });
    let switch = Switch::default();
    let server = serve(&home, &home.logs(), &switch, backwards);
    let asha = Client::join(server.orders, USERS[0], 1);
    let feed = Client::join(server.feed, FEED, 1);
    asha.send(&buy(1));
    let first = asha.messages(1);
    asha.send(&buy(2));
    let second = asha.messages(1);
    let published = feed.messages(5);

    let times: Vec<u64> = decode_replies(&[first.clone(), second.clone()].concat())
        .iter()
        .map(|reply| match reply {
            Outbound::Accepted { timestamp, .. } => *timestamp,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(times, [999_000, 999_000]);

    let copy = home.folder.path().join("copy");
    std::fs::create_dir(&copy).unwrap();
    std::fs::copy(home.log(), copy.join(home.log().file_name().unwrap())).unwrap();
    let again = serve(&home, &copy, &Switch::default(), stopped_at(midnight));
    let asha = Client::join(again.orders, USERS[0], 1);
    assert_eq!(asha.messages(2), [first, second].concat());
    let feed = Client::join(again.feed, FEED, 1);
    assert_eq!(feed.messages(5), published);
    let closed = home.folder.path().join("closed.log");
    std::fs::copy(home.log(), &closed).unwrap();
    let times = rebuild(&closed, home.day).times;
    assert!(times.iter().all(|&time| time == 999_000), "{times:?}");
}

#[test]
fn a_write_the_disk_refuses_stops_the_program() {
    let home = Home::new();
    let mut limited = Process::new("sh");
    limited
        .args(["-c", r#"trap "" XFSZ; ulimit -f 4; exec "$0" "$@""#, BINARY])
        .args(home.arguments())
        .env("LLVM_PROFILE_FILE", "/dev/null")
        .stderr(Stdio::piped());
    let mut exchange = Exchange::spawn(limited).ready();
    let asha = Client::join(exchange.orders, USERS[0], 1);
    let mut heard = Vec::new();
    for user_ref in 1..1_000 {
        asha.send(&buy(user_ref));
        match asha.next_message() {
            Ok(reply) => heard.push(reply),
            Err(_) => break,
        }
    }
    assert!((1..999).contains(&heard.len()), "{}", heard.len());

    let status = exchange.exit_status();
    assert_eq!(status.code(), Some(1));
    let mut error = String::new();
    io::Read::read_to_string(&mut exchange.process.stderr.take().unwrap(), &mut error).unwrap();
    assert!(
        error.contains("nothing more will be confirmed") && error.contains("disk error"),
        "{error}"
    );

    let exchange = home.start();
    let asha = Client::join(exchange.orders, USERS[0], 1);
    assert_eq!(asha.messages(heard.len()), heard);
    asha.hears_nothing_for(Duration::from_millis(200));
}

#[test]
fn an_order_still_waiting_at_midnight_is_dropped_and_the_day_goes_on() {
    let home = Home::new();
    let switch = Switch::default();
    let now = Arc::new(AtomicU64::new(home.at("235959")));
    let reading = Arc::clone(&now);
    let clock = Box::new(move || reading.load(Ordering::SeqCst));
    let server = serve(&home, &home.logs(), &switch, clock);
    let asha = Client::join(server.orders, USERS[0], 1);

    switch.set(Syncs::Wait);
    asha.send(&buy(1));
    thread::sleep(Duration::from_millis(300));
    asha.send(&buy(2));
    thread::sleep(Duration::from_millis(300));
    now.fetch_add(2_000_000_000, Ordering::SeqCst);
    switch.set(Syncs::Work);

    assert_eq!(asha.replies(1).len(), 1);
    let closed = asha.replies(1);
    assert!(
        matches!(closed[..], [Outbound::Canceled { user_ref: 1, .. }]),
        "{closed:?}"
    );
    thread::sleep(Duration::from_millis(500));
    let asha = Client::join(server.orders, USERS[0], 1);
    assert_eq!(asha.session, b"OB20270105");
    asha.send(&buy(1));
    let accepted = asha.replies(1);
    assert!(
        matches!(accepted[..], [Outbound::Accepted { order, .. }] if order.user_ref == 1),
        "{accepted:?}"
    );
}

#[test]
fn nothing_is_said_of_a_new_account_until_it_is_saved() {
    let home = Home::with_config(DOOR);
    let switch = Switch::default();
    let server = serve(&home, &home.logs(), &switch, stopped_at(home.at("120000")));
    let door = Client::join(server.door.unwrap(), WEB, 1);
    switch.set(Syncs::Wait);
    door.join_person(1_000, 5);
    door.hears_nothing_for(Duration::from_millis(1_500));
    switch.set(Syncs::Work);
    assert_eq!(door.told(), Told::Joined(1_000, 5));
}

#[test]
fn orders_already_received_from_a_bot_are_dropped_when_its_key_is_switched_off() {
    const ALICE: u32 = 1_000;
    const WAITING: u32 = 4_000;
    const MARKER: Told = Told::Joined(5_000, 1);
    let home = Home::with_config(DOOR);
    let switch = Switch::default();
    let clock = stopped_at(home.at("000000") + 7);
    let server = serve(&home, &home.logs(), &switch, clock);
    let door = Client::join(server.door.unwrap(), WEB, 1);
    door.join_person(ALICE, 10_000_000_000);
    door.told();
    door.give_key(ALICE, "alicekey");
    door.ask(&Request::KeysReady);
    door.join_person(5_001, 1);
    door.told();
    let alice = Client::join(server.orders, ("1000", "alicekey"), 1);

    switch.set(Syncs::Wait);
    alice.send(&buy(1));
    alice.hears_nothing_for(Duration::from_millis(200));
    let mut flood = Vec::new();
    for user_ref in 2..=WAITING + 200 {
        let mut message = Vec::new();
        buy(user_ref).encode(&mut message);
        flood.extend(encode(&ClientPacket::UnsequencedData(&message)));
    }
    (&alice.socket).write_all(&flood).unwrap();
    thread::sleep(Duration::from_millis(300));
    door.ask(&Request::KeyOff { account: ALICE });
    assert!(is_closed(&alice.socket));
    switch.set(Syncs::Work);

    let in_the_engine_waiting_and_being_sent = 1 + WAITING + 1;
    for _ in 0..in_the_engine_waiting_and_being_sent {
        assert!(matches!(door.told(), Told::Order(ALICE, _)));
    }
    thread::sleep(Duration::from_millis(200));
    door.join_person(5_000, 1);
    assert_eq!(door.told(), MARKER);
}
