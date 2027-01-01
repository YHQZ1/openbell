use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use openbell_protocol::itch::Side;
use openbell_protocol::ouch::{Inbound, Outbound, TimeInForce};
use openbell_protocol::soup::{ClientPacket, RejectCode};

use crate::common::{
    Client, Exchange, FEED, Home, USERS, connect, encode, enter, is_closed, login, read_packet,
};

const SHORT: &str = ",\"login_timeout_ms\":600,\"idle_timeout_ms\":1500";

fn buy(user_ref: u32) -> Inbound {
    enter(user_ref, Side::Buy, 1, "AAPL", 2_000_000, TimeInForce::Day)
}

fn login_bytes() -> Vec<u8> {
    encode(&ClientPacket::LoginRequest {
        username: b"asha",
        password: b"fake-asha",
        session: b"",
        sequence: 1,
    })
}

fn send(socket: &TcpStream, bytes: &[u8]) {
    let mut socket = socket;
    socket.write_all(bytes).unwrap();
}

fn closed_within(socket: &TcpStream, time: Duration) -> bool {
    let started = Instant::now();
    socket.set_read_timeout(Some(time)).unwrap();
    is_closed(socket) && started.elapsed() < time
}

fn still_serves(exchange: &Exchange, user_ref: u32) {
    let started = Instant::now();
    let ben = Client::join(exchange.orders, USERS[1], u64::MAX);
    ben.send(&buy(user_ref));
    let reply = ben.next_message().unwrap();
    assert!(matches!(
        Outbound::decode(&reply).unwrap(),
        Outbound::Accepted { order, .. } if order.user_ref == user_ref
    ));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn bad_bytes_close_the_connection_and_nothing_else() {
    let home = Home::new();
    let exchange = home.start();
    let mut second_login = login_bytes();
    second_login.extend(login_bytes());
    let before_login: [&[u8]; 6] = [
        &[0, 0],
        &[0xff, 0xff],
        &[4, 1, b'+'],
        &[0, 1, b'?'],
        &[0, 2, b'L', 0],
        &[0, 1, b'R'],
    ];
    let after_login: [&[u8]; 8] = [
        &[0, 0],
        &[0xff, 0xff],
        &[0, 1, b'?'],
        &[0, 1, b'U'],
        &[0, 2, b'U', b'O'],
        &[0, 2, b'U', b'Z'],
        &[0, 1, b'O'],
        &second_login,
    ];
    for bytes in before_login {
        let socket = connect(exchange.orders);
        send(&socket, bytes);
        assert!(closed_within(&socket, Duration::from_secs(3)), "{bytes:?}");
    }
    for bytes in after_login {
        let client = Client::join(exchange.orders, USERS[0], 0);
        send(&client.socket, bytes);
        assert!(
            closed_within(&client.socket, Duration::from_secs(3)),
            "{bytes:?}"
        );
    }
    let feed = Client::join(exchange.feed, FEED, 1);
    feed.send(&buy(1));
    assert!(closed_within(&feed.socket, Duration::from_secs(3)));
    still_serves(&exchange, 1);
}

#[test]
fn debug_packets_split_packets_and_heartbeats_are_fine() {
    let home = Home::new();
    let exchange = home.start();
    let socket = connect(exchange.orders);
    send(&socket, &encode(&ClientPacket::Debug(b"hello")));
    for byte in login_bytes() {
        send(&socket, &[byte]);
    }
    read_packet(&socket).unwrap();
    let mut order = Vec::new();
    buy(1).encode(&mut order);
    let mut together = encode(&ClientPacket::Heartbeat);
    together.extend(encode(&ClientPacket::Debug(b"")));
    together.extend(encode(&ClientPacket::UnsequencedData(&order)));
    order.clear();
    buy(2).encode(&mut order);
    together.extend(encode(&ClientPacket::UnsequencedData(&order)));
    send(&socket, &together);
    for _ in 0..2 {
        let reply = crate::common::next_message(&socket).unwrap();
        assert!(matches!(
            Outbound::decode(&reply).unwrap(),
            Outbound::Accepted { .. }
        ));
    }
}

#[test]
fn silent_and_trickling_connections_are_dropped() {
    let home = Home::with_config(SHORT);
    let exchange = home.start();

    let silent = connect(exchange.orders);
    let started = Instant::now();
    assert!(closed_within(&silent, Duration::from_secs(5)));
    assert!(started.elapsed() >= Duration::from_millis(500));

    let trickling = connect(exchange.orders);
    trickling.set_nodelay(true).unwrap();
    let mut writer = trickling.try_clone().unwrap();
    let dripping = thread::spawn(move || {
        for byte in login_bytes() {
            if writer.write_all(&[byte]).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    });
    assert!(closed_within(&trickling, Duration::from_secs(3)));
    dripping.join().unwrap();

    let idle = Client::join(exchange.orders, USERS[0], 0);
    let started = Instant::now();
    assert!(closed_within(&idle.socket, Duration::from_secs(6)));
    assert!(started.elapsed() >= Duration::from_millis(1_200));

    let alive = Client::join(exchange.orders, USERS[0], 0);
    for _ in 0..6 {
        thread::sleep(Duration::from_millis(500));
        send(&alive.socket, &encode(&ClientPacket::Heartbeat));
    }
    alive.send(&buy(1));
    assert!(alive.next_message().is_ok());
}

#[test]
fn a_quiet_server_sends_heartbeats() {
    let home = Home::new();
    let exchange = home.start();
    let asha = Client::join(exchange.orders, USERS[0], 1);
    let started = Instant::now();
    for _ in 0..2 {
        assert_eq!(read_packet(&asha.socket).unwrap(), b"H");
    }
    assert!(started.elapsed() >= Duration::from_millis(1_500));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_crowd_of_silent_connections_cannot_keep_others_out() {
    let home = Home::new();
    let exchange = home.start();
    let crowd: Vec<TcpStream> = (0..100).map(|_| connect(exchange.orders)).collect();
    still_serves(&exchange, 1);
    assert!(closed_within(&crowd[0], Duration::from_secs(3)));
    assert!(!closed_within(&crowd[99], Duration::from_millis(300)));
}

fn join_until_refused(address: SocketAddr, who: (&str, &str), most: usize) {
    let mut held: Vec<Client> = (0..most).map(|_| Client::join(address, who, 0)).collect();
    assert_eq!(
        login(address, who, b"", 0).unwrap_err(),
        RejectCode::SessionNotAvailable
    );
    drop(held.pop());
    let started = Instant::now();
    while login(address, who, b"", 0).is_err() {
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn each_account_has_a_limited_number_of_connections() {
    let home = Home::new();
    let exchange = home.start();
    join_until_refused(exchange.orders, USERS[0], 4);
    join_until_refused(exchange.feed, FEED, 16);
    still_serves(&exchange, 1);
}

#[test]
fn a_client_that_floods_and_never_reads_stalls_nobody() {
    let home = Home::with_config(",\"idle_timeout_ms\":2000");
    let exchange = home.start();
    let flooder = Client::join(exchange.orders, USERS[0], 1);
    let slow_feed = Client::join(exchange.feed, FEED, 1);
    let socket = flooder.socket.try_clone().unwrap();
    let flood = thread::spawn(move || {
        let started = Instant::now();
        let mut sent = 0;
        let mut bytes = Vec::new();
        while started.elapsed() < Duration::from_secs(30) {
            bytes.clear();
            for _ in 0..500 {
                sent += 1;
                let mut order = Vec::new();
                enter(sent, Side::Buy, 1, "AAPL", 2_000_000, TimeInForce::Ioc).encode(&mut order);
                bytes.extend(encode(&ClientPacket::UnsequencedData(&order)));
            }
            if (&socket).write_all(&bytes).is_err() {
                return Some(sent);
            }
        }
        None
    });
    for user_ref in 1..=5 {
        thread::sleep(Duration::from_millis(200));
        still_serves(&exchange, user_ref);
    }
    let sent = flood.join().unwrap();
    assert!(sent.is_some(), "a reader this slow is dropped in the end");
    still_serves(&exchange, 6);
    drop(slow_feed);
}
