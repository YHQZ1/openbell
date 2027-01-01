use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

use openbell_client::{Login, News, follow};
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
        let (address, _logins) = exchange(vec![
            first(),
            on(earlier, &["one", "two", "three"], false),
        ]);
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
