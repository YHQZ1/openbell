use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use openbell_client::{Login, Machines, News, follow};
use openbell_protocol::soup::{ClientPacket, RejectCode, ServerPacket};

#[derive(Clone)]
struct Log {
    messages: Vec<&'static str>,
    hangs_up: bool,
    session: &'static str,
}

fn say(socket: &mut TcpStream, packet: &ServerPacket<'_>) {
    let mut bytes = Vec::new();
    packet.encode(&mut bytes).unwrap();
    socket.write_all(&bytes).unwrap();
}

fn asked_for(socket: &mut TcpStream) -> u64 {
    let mut length = [0; 2];
    socket.read_exact(&mut length).unwrap();
    let mut packet = vec![0; usize::from(u16::from_be_bytes(length))];
    socket.read_exact(&mut packet).unwrap();
    match ClientPacket::decode(&packet).unwrap() {
        ClientPacket::LoginRequest { sequence, .. } => sequence,
        other => panic!("{other:?}"),
    }
}

fn exchange(logs: Vec<Log>) -> (SocketAddr, Receiver<u64>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let (asked, logins) = channel();
    thread::spawn(move || {
        let mut open = Vec::new();
        for log in logs {
            for attach in [true, false] {
                let (mut socket, _) = listener.accept().unwrap();
                let wanted = asked_for(&mut socket);
                let _noted = asked.send(wanted);
                let next = log.messages.len() as u64 + 1;
                let from = wanted.min(next);
                let accepted = ServerPacket::LoginAccepted {
                    session: log.session.as_bytes(),
                    sequence: from,
                };
                say(&mut socket, &accepted);
                if attach {
                    continue;
                }
                for message in &log.messages[usize::try_from(from - 1).unwrap()..] {
                    say(&mut socket, &ServerPacket::Heartbeat);
                    say(
                        &mut socket,
                        &ServerPacket::SequencedData(message.as_bytes()),
                    );
                }
                if !log.hangs_up {
                    open.push(socket);
                }
            }
        }
        thread::sleep(Duration::from_secs(60));
    });
    (address, logins)
}

fn login() -> Login {
    Login {
        username: "feed".into(),
        password: "any".into(),
    }
}

fn heard_from(address: SocketAddr) -> Receiver<String> {
    let (send, heard) = channel();
    follow(address, login(), move |news| {
        let line = match news {
            News::Joined {
                session, behind, ..
            } => format!("joined {} {behind}", String::from_utf8(session).unwrap()),
            News::Message(bytes) => String::from_utf8(bytes).unwrap(),
            News::NewDay => "new day".into(),
            News::Lost => "lost".into(),
            News::Failed(why) => why,
        };
        send.send(line).is_ok()
    });
    heard
}

fn next(heard: &Receiver<String>) -> String {
    heard.recv_timeout(Duration::from_secs(10)).unwrap()
}

fn take<const N: usize>(heard: &Receiver<String>) -> [String; N] {
    std::array::from_fn(|_| next(heard))
}

fn first() -> Log {
    Log {
        messages: vec!["one", "two"],
        hangs_up: true,
        session: "OB20270104",
    }
}

#[test]
fn it_resumes_after_the_last_message_and_repeats_none() {
    let longer = Log {
        messages: vec!["one", "two", "three"],
        hangs_up: false,
        session: "OB20270104",
    };
    let (address, logins) = exchange(vec![first(), longer]);
    let heard = heard_from(address);
    assert_eq!(
        take(&heard),
        [
            "joined OB20270104 2",
            "one",
            "two",
            "lost",
            "joined OB20270104 1",
            "three"
        ]
    );
    let asked: Vec<u64> = logins.try_iter().collect();
    assert_eq!(asked, [u64::MAX, 1, u64::MAX, 2]);
}

#[test]
fn a_log_that_ends_too_early_or_holds_something_else_is_given_up_on() {
    for messages in [
        vec!["one"],
        vec!["one", "2"],
        vec!["one", "other", "three", "four"],
    ] {
        let other = Log {
            messages: messages.clone(),
            hangs_up: false,
            session: "OB20270104",
        };
        let (address, _logins) = exchange(vec![first(), other]);
        let heard = heard_from(address);
        let before: [String; 4] = take(&heard);
        assert_eq!(before[3], "lost");
        let why = next(&heard);
        assert!(why.contains("lost messages"), "{messages:?}: {why}");
        assert!(why.starts_with("feed: "), "{why}");
        assert!(heard.recv_timeout(Duration::from_secs(1)).is_err());
    }
}

#[test]
fn it_keeps_trying_until_there_is_an_exchange() {
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = free.local_addr().unwrap();
    drop(free);
    let heard = heard_from(address);
    assert!(heard.recv_timeout(Duration::from_millis(600)).is_err());
    let listener = TcpListener::bind(address).unwrap();
    thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        asked_for(&mut socket);
        say(
            &mut socket,
            &ServerPacket::LoginRejected(RejectCode::NotAuthorized),
        );
        thread::sleep(Duration::from_secs(60));
    });
    assert_eq!(next(&heard), "feed: wrong username or password");
}

fn on(session: &'static str, messages: &[&'static str], hangs_up: bool) -> Log {
    Log {
        messages: messages.to_vec(),
        hangs_up,
        session,
    }
}

#[test]
fn a_later_day_is_followed_from_its_first_message() {
    for again in [&["three"][..], &["one", "two", "three", "four"][..]] {
        let (address, logins) = exchange(vec![first(), on("OB20270110", again, false)]);
        let heard = heard_from(address);
        let [_, _, _, lost, new_day, joined] = take(&heard);
        assert_eq!(
            [lost, new_day, joined],
            [
                "lost".to_owned(),
                "new day".to_owned(),
                format!("joined OB20270110 {}", again.len())
            ]
        );
        for message in again {
            assert_eq!(&next(&heard), message);
        }
        let asked: Vec<u64> = logins.try_iter().collect();
        assert_eq!(asked, [u64::MAX, 1, u64::MAX, 1]);
    }
}

#[test]
fn an_earlier_day_is_given_up_on() {
    for earlier in ["OB20270103", "OB20261231", "ELSE"] {
        let (address, _logins) =
            exchange(vec![first(), on(earlier, &["one", "two", "three"], false)]);
        let heard = heard_from(address);
        let before: [String; 4] = take(&heard);
        assert_eq!(before[3], "lost");
        let why = next(&heard);
        assert!(why.contains("earlier trading day"), "{earlier}: {why}");
        assert!(why.starts_with("feed: "), "{why}");
        assert!(heard.recv_timeout(Duration::from_secs(1)).is_err());
    }
}

#[test]
fn a_day_that_ends_between_two_logins_is_tried_again() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        let accept = |session: Option<&[u8]>| {
            let (mut socket, _) = listener.accept().unwrap();
            asked_for(&mut socket);
            let answer = match session {
                Some(session) => ServerPacket::LoginAccepted {
                    session,
                    sequence: 1,
                },
                None => ServerPacket::LoginRejected(RejectCode::SessionNotAvailable),
            };
            say(&mut socket, &answer);
            socket
        };
        accept(Some(b"OB20270104"));
        accept(None);
        accept(Some(b"OB20270105"));
        let _open = accept(Some(b"OB20270105"));
        thread::sleep(Duration::from_secs(60));
    });
    let heard = heard_from(address);
    assert_eq!(take(&heard), ["new day", "joined OB20270105 0"]);
}

#[derive(Clone, Copy)]
enum Machine {
    NotLeading,
    Silent,
    Leads { messages: u64, day: &'static str },
    Refuses,
    QuietForAWhile,
}

struct Fake {
    address: SocketAddr,
    asked: Receiver<u64>,
    now: Arc<Mutex<Machine>>,
}

fn machine(first: Machine) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let now = Arc::new(Mutex::new(first));
    let (asked, logins) = channel();
    let state = Arc::clone(&now);
    thread::spawn(move || {
        for socket in listener.incoming() {
            let mut socket = socket.unwrap();
            let state = Arc::clone(&state);
            let asked = asked.clone();
            thread::spawn(move || {
                let machine = *state.lock().unwrap();
                if let Machine::NotLeading = machine {
                    let _noted = asked.send(0);
                    return;
                }
                let wanted = asked_for(&mut socket);
                let _noted = asked.send(wanted);
                match machine {
                    Machine::Refuses => say(
                        &mut socket,
                        &ServerPacket::LoginRejected(RejectCode::NotAuthorized),
                    ),
                    Machine::Leads { messages, day } => {
                        let from = wanted.min(messages + 1);
                        let accepted = ServerPacket::LoginAccepted {
                            session: day.as_bytes(),
                            sequence: from,
                        };
                        say(&mut socket, &accepted);
                        for number in from..=messages {
                            let message = number.to_string();
                            say(
                                &mut socket,
                                &ServerPacket::SequencedData(message.as_bytes()),
                            );
                        }
                        while matches!(
                            *state.lock().unwrap(),
                            Machine::Leads { messages: still, day: same }
                                if still == messages && same == day
                        ) {
                            thread::sleep(Duration::from_millis(10));
                            let mut bytes = Vec::new();
                            ServerPacket::Heartbeat.encode(&mut bytes).unwrap();
                            if socket.write_all(&bytes).is_err() {
                                return;
                            }
                        }
                        if let Machine::Silent = *state.lock().unwrap() {
                            thread::sleep(Duration::from_secs(30));
                        }
                    }
                    Machine::QuietForAWhile => {
                        let accepted = ServerPacket::LoginAccepted {
                            session: DAY.as_bytes(),
                            sequence: 1,
                        };
                        say(&mut socket, &accepted);
                        thread::sleep(Duration::from_millis(1_500));
                        say(&mut socket, &ServerPacket::SequencedData(b"1"));
                        thread::sleep(Duration::from_secs(30));
                    }
                    Machine::NotLeading | Machine::Silent => {
                        thread::sleep(Duration::from_secs(30));
                    }
                }
            });
        }
    });
    Fake {
        address,
        asked: logins,
        now,
    }
}

impl Fake {
    fn becomes(&self, machine: Machine) {
        *self.now.lock().unwrap() = machine;
    }
}

fn following(fakes: &[&Fake]) -> Receiver<String> {
    let list: Vec<String> = fakes.iter().map(|fake| fake.address.to_string()).collect();
    let machines: Machines = list.join(",").parse().unwrap();
    let (tell, news) = channel();
    let login = Login {
        username: "asha".into(),
        password: "fake".into(),
    };
    follow(machines, login, move |news| {
        let line = match news {
            News::NewDay => "new day".to_owned(),
            News::Joined { behind, .. } => format!("joined {behind} behind"),
            News::Message(bytes) => String::from_utf8(bytes).unwrap(),
            News::Lost => "lost".to_owned(),
            News::Failed(why) => format!("failed {why}"),
        };
        tell.send(line).is_ok()
    });
    news
}

fn lines(news: &Receiver<String>, count: usize) -> Vec<String> {
    (0..count)
        .map(|_| news.recv_timeout(Duration::from_secs(10)).expect("news"))
        .collect()
}

const DAY: &str = "OB20270104";

fn leads(messages: u64) -> Machine {
    Machine::Leads { messages, day: DAY }
}

#[test]
fn it_goes_on_to_the_machine_that_leads_and_carries_on_from_the_next_message() {
    let [a, b, c] = [
        machine(Machine::NotLeading),
        machine(leads(2)),
        machine(Machine::NotLeading),
    ];
    let news = following(&[&a, &b, &c]);
    assert_eq!(lines(&news, 3), ["joined 2 behind", "1", "2"]);

    c.becomes(leads(4));
    b.becomes(Machine::NotLeading);

    assert_eq!(lines(&news, 4), ["lost", "joined 2 behind", "3", "4"]);
    let asked: Vec<u64> = c.asked.try_iter().filter(|&from| from > 0).collect();
    assert_eq!(asked, [u64::MAX, 2]);
}

#[test]
fn a_takeover_is_followed_in_well_under_a_second() {
    let [a, b, c] = [
        machine(leads(1)),
        machine(Machine::NotLeading),
        machine(Machine::NotLeading),
    ];
    let news = following(&[&a, &b, &c]);
    lines(&news, 2);
    thread::sleep(Duration::from_millis(500));

    let moved = Instant::now();
    c.becomes(leads(2));
    a.becomes(Machine::NotLeading);

    assert_eq!(lines(&news, 3), ["lost", "joined 1 behind", "2"]);
    assert!(
        moved.elapsed() < Duration::from_millis(600),
        "{:?}",
        moved.elapsed()
    );
}

#[test]
fn with_nobody_leading_it_goes_round_without_spinning() {
    let all = [
        machine(Machine::NotLeading),
        machine(Machine::NotLeading),
        machine(Machine::NotLeading),
    ];
    let _news = following(&[&all[0], &all[1], &all[2]]);

    thread::sleep(Duration::from_secs(1));

    let tries: usize = all.iter().map(|fake| fake.asked.try_iter().count()).sum();
    assert!((12..=70).contains(&tries), "{tries}");
}

#[test]
fn a_machine_that_never_answers_costs_a_second_not_the_full_wait() {
    let [frozen, leader] = [machine(Machine::Silent), machine(leads(1))];
    let started = Instant::now();

    let news = following(&[&frozen, &leader]);

    assert_eq!(lines(&news, 2), ["joined 1 behind", "1"]);
    let took = started.elapsed();
    assert!(took >= Duration::from_millis(900), "{took:?}");
    assert!(took < Duration::from_secs(3), "{took:?}");
}

#[test]
fn a_connection_that_goes_silent_is_given_up_after_three_seconds_for_another_machine() {
    let [a, b] = [machine(leads(1)), machine(Machine::NotLeading)];
    let news = following(&[&a, &b]);
    lines(&news, 2);
    a.asked.try_iter().count();
    let (listener, silent_from) = (b, Instant::now());
    a.becomes(Machine::Silent);
    listener.becomes(leads(2));

    assert_eq!(lines(&news, 3), ["lost", "joined 1 behind", "2"]);
    let took = silent_from.elapsed();
    assert!(took < Duration::from_millis(3_700), "{took:?}");
}

#[test]
fn a_machine_that_is_behind_for_a_moment_is_passed_over() {
    let [a, b] = [machine(leads(3)), machine(Machine::NotLeading)];
    let news = following(&[&a, &b]);
    lines(&news, 4);

    a.becomes(leads(1));
    thread::sleep(Duration::from_millis(500));
    b.becomes(leads(4));

    assert_eq!(lines(&news, 3), ["lost", "joined 1 behind", "4"]);
}

#[test]
fn a_machine_may_be_behind_again_long_after_the_first_time() {
    let [a, b] = [machine(leads(3)), machine(Machine::NotLeading)];
    let news = following(&[&a, &b]);
    lines(&news, 4);
    a.becomes(leads(1));
    thread::sleep(Duration::from_millis(300));
    a.becomes(leads(4));
    assert_eq!(lines(&news, 3), ["lost", "joined 1 behind", "4"]);
    thread::sleep(Duration::from_secs(5));

    a.becomes(leads(1));
    thread::sleep(Duration::from_millis(300));
    a.becomes(leads(5));

    assert_eq!(lines(&news, 3), ["lost", "joined 1 behind", "5"]);
}

#[test]
fn a_second_of_quiet_after_the_login_is_not_silence() {
    let [a, b] = [
        machine(Machine::QuietForAWhile),
        machine(Machine::NotLeading),
    ];

    let news = following(&[&a, &b]);

    assert_eq!(lines(&news, 2), ["joined 0 behind", "1"]);
}

#[test]
fn a_full_round_is_counted_from_the_machine_last_found() {
    let alone = Duration::from_secs(9);
    let mut machines: Machines = "127.0.0.1:1,127.0.0.1:2,127.0.0.1:3".parse().unwrap();
    assert!(machines.try_next(alone).is_zero());
    assert!(machines.try_next(alone).is_zero());

    machines.found();

    assert!(machines.try_next(alone).is_zero());
    assert!(machines.try_next(alone).is_zero());
    assert!(!machines.try_next(alone).is_zero());
}

#[test]
fn a_log_that_stays_shorter_on_every_machine_is_still_an_error() {
    let [a, b] = [machine(leads(3)), machine(Machine::NotLeading)];
    let news = following(&[&a, &b]);
    lines(&news, 4);
    let from = Instant::now();

    a.becomes(leads(1));

    assert_eq!(lines(&news, 1), ["lost"]);
    let failed = lines(&news, 1).remove(0);
    assert!(failed.contains("lost messages"), "{failed}");
    assert!(from.elapsed() >= Duration::from_secs(5));
}

#[test]
fn a_refused_login_is_an_error_even_among_several() {
    let [a, b] = [machine(Machine::NotLeading), machine(Machine::Refuses)];

    let news = following(&[&a, &b]);

    let failed = lines(&news, 1).remove(0);
    assert!(failed.contains("wrong username or password"), "{failed}");
}

#[test]
fn a_list_of_addresses_is_read_and_anything_else_is_refused() {
    let one: Machines = "127.0.0.1:7900".parse().unwrap();
    assert!(!one.several());
    assert_eq!(
        one.silent_after(Duration::from_secs(10)),
        Duration::from_secs(10)
    );
    assert_eq!(
        one.answer_within(Duration::from_secs(10)),
        Duration::from_secs(10)
    );
    let three: Machines = "127.0.0.1:1,127.0.0.1:2,127.0.0.1:3".parse().unwrap();
    assert!(three.several());
    assert_eq!(
        three.silent_after(Duration::from_secs(10)),
        Duration::from_secs(3)
    );
    for bad in ["", "127.0.0.1", "127.0.0.1:1,", "127.0.0.1:1 127.0.0.1:2"] {
        assert!(bad.parse::<Machines>().is_err(), "{bad}");
    }
}
