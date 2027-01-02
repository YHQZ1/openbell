use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use openbell_bots::{ExchangeConfig, Options, Plan, Team, run};
use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::ouch::{
    ClOrdId, Decoded, Inbound, OrderDetails, OrderState, Outbound, TimeInForce,
};
use openbell_protocol::soup::{ClientPacket, ServerPacket};

const LISTENS_FOR: Duration = Duration::from_millis(1_200);

#[derive(Debug)]
struct Visit {
    asked_for: u64,
    session: Vec<u8>,
    orders: Vec<Inbound>,
    heartbeats: usize,
}

fn read_packet(socket: &mut TcpStream) -> Option<Vec<u8>> {
    let mut length = [0; 2];
    socket.read_exact(&mut length).ok()?;
    let mut packet = vec![0; usize::from(u16::from_be_bytes(length))];
    socket.read_exact(&mut packet).ok()?;
    Some(packet)
}

fn say(socket: &mut TcpStream, packet: &ServerPacket<'_>) {
    let mut bytes = Vec::new();
    packet.encode(&mut bytes).unwrap();
    socket.write_all(&bytes).unwrap();
}

fn accept_login(socket: &mut TcpStream, messages: u64, day: &[u8]) -> (u64, Vec<u8>) {
    let packet = read_packet(socket).unwrap();
    let ClientPacket::LoginRequest {
        session, sequence, ..
    } = ClientPacket::decode(&packet).unwrap()
    else {
        panic!("not a login");
    };
    say(
        socket,
        &ServerPacket::LoginAccepted {
            session: day,
            sequence: sequence.min(messages + 1),
        },
    );
    (sequence, session.to_vec())
}

fn first_order_accepted(order: &Inbound) -> Vec<u8> {
    let Inbound::Enter(order) = order else {
        panic!("{order:?}");
    };
    let mut bytes = Vec::new();
    Outbound::Accepted {
        timestamp: 0,
        order: OrderDetails {
            user_ref: order.user_ref,
            side: order.side,
            quantity: order.quantity,
            symbol: order.symbol,
            price: order.price,
            time_in_force: TimeInForce::Day,
            order_number: 1,
            state: OrderState::Live,
            cl_ord_id: ClOrdId([b' '; 14]),
        },
    }
    .encode(&mut bytes);
    bytes
}

fn serve_orders(listener: &TcpListener, fake: Fake, visits: &Sender<Visit>) {
    let mut messages = fake.replies_never_sent;
    let mut answer: Option<Vec<u8>> = None;
    for socket in listener.incoming() {
        let mut socket = socket.unwrap();
        let (asked_for, session) = accept_login(&mut socket, messages, b"FAKE");
        if asked_for == u64::MAX {
            continue;
        }
        let mut visit = Visit {
            asked_for,
            session,
            orders: Vec::new(),
            heartbeats: 0,
        };
        if asked_for <= messages
            && let Some(reply) = &answer
        {
            say(&mut socket, &ServerPacket::SequencedData(reply));
        }
        let started = Instant::now();
        socket
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        while started.elapsed() < LISTENS_FOR {
            let Some(packet) = read_packet(&mut socket) else {
                continue;
            };
            match ClientPacket::decode(&packet).unwrap() {
                ClientPacket::UnsequencedData(message) => {
                    let Decoded::Supported(order) = Inbound::decode(message).unwrap() else {
                        panic!("unsupported order");
                    };
                    visit.orders.push(order);
                    if fake.answer_one && messages == 0 {
                        messages = 1;
                        let reply = first_order_accepted(&order);
                        say(&mut socket, &ServerPacket::SequencedData(&reply));
                        answer = Some(reply);
                    }
                }
                ClientPacket::Heartbeat => visit.heartbeats += 1,
                other => panic!("{other:?}"),
            }
        }
        if visits.send(visit).is_err() {
            return;
        }
    }
}

fn serve_feed(listener: &TcpListener, messages: u64, day: &[u8]) {
    let mut open = Vec::new();
    for socket in listener.incoming() {
        let mut socket = socket.unwrap();
        let (asked_for, _) = accept_login(&mut socket, messages, day);
        if asked_for != u64::MAX {
            open.push(socket);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Fake {
    answer_one: bool,
    replies_never_sent: u64,
    feed_never_sent: u64,
    feed_on_another_day: bool,
}

fn one_maker() -> Team {
    let plan: Plan = serde_json::from_str(
        r#"{"seed":1,"stocks":[{"symbol":"QUILLFOX","price_cents":4200}],
        "bots":[{"name":"mm1","role":"maker","dollars":1000000,"shares_of_each":10000}]}"#,
    )
    .unwrap();
    Team::new(&plan, &ExchangeConfig::for_plan(&plan).unwrap()).unwrap()
}

fn two_visits(fake: Fake) -> (Visit, Visit) {
    let team = one_maker();
    let orders = TcpListener::bind("127.0.0.1:0").unwrap();
    let feed = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = |listener: &TcpListener| -> SocketAddr { listener.local_addr().unwrap() };
    let options = Options {
        orders: address(&orders).into(),
        feed: address(&feed).into(),
        report_every: None,
        run_for: None,
    };
    let (send, visits): (Sender<Visit>, Receiver<Visit>) = channel();
    thread::spawn(move || serve_orders(&orders, fake, &send));
    let day: &[u8] = if fake.feed_on_another_day {
        b"ELSE"
    } else {
        b"FAKE"
    };
    thread::spawn(move || serve_feed(&feed, fake.feed_never_sent, day));
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| run(team, &options, &stop, &mut Vec::new()).unwrap());
        let both = (
            visits.recv_timeout(Duration::from_secs(20)).unwrap(),
            visits.recv_timeout(Duration::from_secs(20)).unwrap(),
        );
        stop.store(true, Ordering::SeqCst);
        both
    })
}

fn number(order: &Inbound) -> u32 {
    match order {
        Inbound::Enter(order) => order.user_ref,
        Inbound::Replace(order) => order.user_ref,
        Inbound::Cancel(order) => panic!("{order:?}"),
    }
}

fn assert_numbers_rise(orders: &[Inbound]) {
    let numbers: Vec<u32> = orders.iter().map(number).collect();
    assert!(numbers.is_sorted_by(|a, b| a < b), "{numbers:?}");
}

#[test]
fn an_order_never_answered_is_sent_again_exactly_as_before() {
    let (first, second) = two_visits(Fake::default());
    assert_eq!(
        (first.asked_for, first.session.as_slice()),
        (1, &b"FAKE"[..])
    );
    assert_eq!(
        (second.asked_for, second.session.as_slice()),
        (1, &b"FAKE"[..])
    );
    assert!(first.orders.len() >= 10, "{first:?}");
    assert!(first.heartbeats >= 1);
    assert_numbers_rise(&first.orders);
    assert_eq!(&second.orders[..first.orders.len()], &first.orders[..]);
    assert_numbers_rise(&second.orders);

    let quillfox = Symbol(*b"QUILLFOX");
    assert!(first.orders.iter().any(|order| matches!(
        order,
        Inbound::Enter(new) if new.side == Side::Sell && new.symbol == quillfox
    )));
}

#[test]
fn an_answered_order_is_not_sent_again_and_its_reply_is_not_counted_twice() {
    let (first, second) = two_visits(Fake {
        answer_one: true,
        ..Fake::default()
    });
    assert_eq!(second.asked_for, 1);
    let answered = &first.orders[0];
    assert!(!second.orders.contains(answered), "{second:?}");
    let unanswered = &first.orders[1..10];
    assert_eq!(&second.orders[..unanswered.len()], unanswered);
}

#[test]
fn nothing_is_decided_until_the_replies_and_the_feed_have_caught_up() {
    for fake in [
        Fake {
            replies_never_sent: 2,
            ..Fake::default()
        },
        Fake {
            feed_never_sent: 2,
            ..Fake::default()
        },
        Fake {
            feed_on_another_day: true,
            ..Fake::default()
        },
    ] {
        let (first, second) = two_visits(fake);
        assert!(first.orders.is_empty(), "{first:?}");
        assert!(second.orders.is_empty(), "{second:?}");
        assert!(first.heartbeats >= 1);
    }
}

#[test]
fn a_reply_that_arrives_after_trading_stops_is_still_heard() {
    let orders = TcpListener::bind("127.0.0.1:0").unwrap();
    let feed = TcpListener::bind("127.0.0.1:0").unwrap();
    let options = Options {
        orders: orders.local_addr().unwrap().into(),
        feed: feed.local_addr().unwrap().into(),
        report_every: None,
        run_for: Some(Duration::from_millis(600)),
    };
    thread::spawn(move || serve_feed(&feed, 0, b"FAKE"));
    thread::spawn(move || {
        let (mut probe, _) = orders.accept().unwrap();
        accept_login(&mut probe, 0, b"FAKE");
        let (mut socket, _) = orders.accept().unwrap();
        accept_login(&mut socket, 0, b"FAKE");
        let order = loop {
            let packet = read_packet(&mut socket).unwrap();
            if let ClientPacket::UnsequencedData(message) = ClientPacket::decode(&packet).unwrap() {
                let Decoded::Supported(order) = Inbound::decode(message).unwrap() else {
                    panic!("unsupported order");
                };
                break order;
            }
        };
        thread::sleep(Duration::from_millis(1_000));
        let reply = first_order_accepted(&order);
        say(&mut socket, &ServerPacket::SequencedData(&reply));
        while read_packet(&mut socket).is_some() {}
    });
    let never = AtomicBool::new(false);
    let outcome = run(one_maker(), &options, &never, &mut Vec::new()).unwrap();
    assert_eq!(outcome.health.replies, 1);
    assert_eq!(outcome.portfolios[0].1.orders().len(), 1);
}

#[test]
fn a_replaced_log_that_has_grown_past_what_was_heard_stops_the_bots() {
    let orders = TcpListener::bind("127.0.0.1:0").unwrap();
    let feed = TcpListener::bind("127.0.0.1:0").unwrap();
    let options = Options {
        orders: orders.local_addr().unwrap().into(),
        feed: feed.local_addr().unwrap().into(),
        report_every: None,
        run_for: Some(Duration::from_secs(8)),
    };
    thread::spawn(move || serve_feed(&feed, 0, b"FAKE"));
    thread::spawn(move || {
        let mut first: Option<Vec<u8>> = None;
        for socket in orders.incoming() {
            let mut socket = socket.unwrap();
            let messages = if first.is_some() { 5 } else { 0 };
            let (asked_for, _) = accept_login(&mut socket, messages, b"FAKE");
            if asked_for == u64::MAX {
                continue;
            }
            if let Some(mut other) = first.clone() {
                other[8] ^= 1;
                say(&mut socket, &ServerPacket::SequencedData(&other));
                while read_packet(&mut socket).is_some() {}
                return;
            }
            let order = loop {
                let packet = read_packet(&mut socket).unwrap();
                let packet = ClientPacket::decode(&packet).unwrap();
                if let ClientPacket::UnsequencedData(message) = packet {
                    let Decoded::Supported(order) = Inbound::decode(message).unwrap() else {
                        panic!("unsupported order");
                    };
                    break order;
                }
            };
            let reply = first_order_accepted(&order);
            say(&mut socket, &ServerPacket::SequencedData(&reply));
            first = Some(reply);
        }
    });
    let never = AtomicBool::new(false);
    let result = run(one_maker(), &options, &never, &mut Vec::new());
    let error = result.map(|_| ()).unwrap_err().to_string();
    assert!(error.contains("lost messages"), "{error}");
}
