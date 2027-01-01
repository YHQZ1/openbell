use std::collections::BTreeSet;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener};
use std::process::Command as Process;
use std::thread;
use std::time::{Duration, Instant};

use openbell_protocol::itch::Side;
use openbell_protocol::ouch::{Inbound, Outbound, TimeInForce};
use openbell_protocol::soup::{ClientPacket, ServerPacket};

use crate::common::{
    BINARY, Client, Exchange, Home, PATIENCE, USERS, connect, decode_replies, encode, enter,
    is_closed, read_packet,
};

const NOON: &str = "20270104T120000";
const NAMES: [&str; 3] = ["a", "b", "c"];
pub(crate) const A_WHILE: Duration = Duration::from_millis(20);

pub(crate) struct Machines {
    pub(crate) running: [Option<Exchange>; 3],
    pub(crate) homes: [Home; 3],
    addresses: String,
    pub(crate) now: String,
}

fn free_addresses() -> String {
    let held: Vec<TcpListener> = (0..3)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    held.iter()
        .map(|listener| listener.local_addr().unwrap().to_string())
        .collect::<Vec<_>>()
        .join(",")
}

impl Machines {
    pub(crate) fn new() -> Self {
        Self {
            running: [None, None, None],
            homes: [Home::new(), Home::new(), Home::new()],
            addresses: free_addresses(),
            now: NOON.to_owned(),
        }
    }

    pub(crate) fn started() -> Self {
        let mut machines = Self::new();
        for index in 0..3 {
            machines.start(index);
        }
        machines
    }

    pub(crate) fn process(&self, index: usize) -> Process {
        let mut arguments = self.homes[index].arguments();
        let now = arguments.iter().position(|word| word == "--now").unwrap();
        arguments[now + 1].clone_from(&self.now);
        let mut process = Process::new(BINARY);
        process
            .args(arguments)
            .args(["--machine", NAMES[index], "--machines", &self.addresses])
            .arg("--fingerprints");
        process
    }

    pub(crate) fn start(&mut self, index: usize) {
        self.running[index] = Some(Exchange::spawn(self.process(index)).ready());
    }

    pub(crate) fn kill(&mut self, index: usize) {
        self.running[index] = None;
    }

    pub(crate) fn machine(&self, index: usize) -> &Exchange {
        self.running[index].as_ref().expect("a running machine")
    }

    pub(crate) fn leader_among(&self, among: &[usize]) -> (usize, Client) {
        let started = Instant::now();
        while started.elapsed() < PATIENCE {
            for &index in among {
                let Some(machine) = &self.running[index] else {
                    continue;
                };
                if let Some(client) = try_login(machine.orders, USERS[0], 1) {
                    return (index, client);
                }
            }
            thread::sleep(A_WHILE);
        }
        panic!("no machine of {among:?} took a client");
    }

    pub(crate) fn leader(&self) -> (usize, Client) {
        self.leader_among(&[0, 1, 2])
    }

    pub(crate) fn followers(&self, leader: usize) -> [usize; 2] {
        match leader {
            0 => [1, 2],
            1 => [0, 2],
            _ => [0, 1],
        }
    }

    pub(crate) fn refuses_clients(&self, index: usize) -> bool {
        try_login(self.machine(index).orders, USERS[0], 1).is_none()
    }

    pub(crate) fn agree(&self, among: &[usize]) {
        let started = Instant::now();
        loop {
            let states: Vec<_> = among
                .iter()
                .map(|&index| self.machine(index).states())
                .collect();
            for other in &states[1..] {
                for (key, state) in other {
                    if let Some(first) = states[0].get(key) {
                        assert_eq!(first, state, "the copies differ at {key:?}");
                    }
                }
            }
            let last = states
                .iter()
                .filter_map(|states| states.keys().last())
                .max();
            if states.iter().all(|states| states.keys().last() == last) {
                return;
            }
            assert!(
                started.elapsed() < PATIENCE,
                "a machine did not catch up: {:?}",
                states
                    .iter()
                    .map(|states| states.keys().last())
                    .collect::<Vec<_>>()
            );
            thread::sleep(A_WHILE);
        }
    }
}

pub(crate) fn try_login(address: SocketAddr, who: (&str, &str), from: u64) -> Option<Client> {
    let mut socket = connect(address);
    let request = ClientPacket::LoginRequest {
        username: who.0.as_bytes(),
        password: who.1.as_bytes(),
        session: b"",
        sequence: from,
    };
    socket.write_all(&encode(&request)).ok()?;
    let packet = read_packet(&socket).ok()?;
    match ServerPacket::decode(&packet).unwrap() {
        ServerPacket::LoginAccepted { session, sequence } => Some(Client {
            session: session.to_vec(),
            sequence,
            socket,
        }),
        other => panic!("{other:?} in answer to a login"),
    }
}

pub(crate) fn order(request: u32) -> Inbound {
    let side = if request % 2 == 0 {
        Side::Buy
    } else {
        Side::Sell
    };
    let price = 2_000_000 + u64::from(request % 7) * 100;
    enter(request, side, 10, "AAPL", price, TimeInForce::Day)
}

#[derive(Default)]
pub(crate) struct Orders {
    pub(crate) asked: u32,
    pub(crate) heard: Vec<Vec<u8>>,
}

impl Orders {
    pub(crate) fn accepted(&self) -> Vec<u32> {
        decode_replies(&self.heard)
            .iter()
            .filter_map(|reply| match reply {
                Outbound::Accepted { order, .. } => Some(order.user_ref),
                _ => None,
            })
            .collect()
    }

    fn take(client: &Client) -> io::Result<Option<Vec<u8>>> {
        let packet = read_packet(&client.socket)?;
        match ServerPacket::decode(&packet).unwrap() {
            ServerPacket::SequencedData(message) => Ok(Some(message.to_vec())),
            ServerPacket::Heartbeat => Ok(None),
            other => panic!("unexpected {other:?}"),
        }
    }

    pub(crate) fn hear_until(&mut self, client: &Client, request: u32) -> bool {
        let started = Instant::now();
        while !self.accepted().contains(&request) {
            match Self::take(client) {
                Ok(message) => self.heard.extend(message),
                Err(_) => return false,
            }
            assert!(started.elapsed() < PATIENCE, "no reply to order {request}");
        }
        true
    }

    pub(crate) fn trade(&mut self, client: &Client, count: u32) {
        for _ in 0..count {
            self.asked += 1;
            client.send(&order(self.asked));
        }
        assert!(self.hear_until(client, self.asked), "the leader left");
    }

    pub(crate) fn send_without_waiting(&mut self, client: &Client, count: u32) {
        for _ in 0..count {
            self.asked += 1;
            let mut message = Vec::new();
            order(self.asked).encode(&mut message);
            let packet = encode(&ClientPacket::UnsequencedData(&message));
            let _lost_with_the_leader = (&client.socket).write_all(&packet);
        }
    }

    pub(crate) fn move_to(&mut self, machines: &Machines, among: &[usize]) -> (usize, Client) {
        loop {
            let (leader, _) = machines.leader_among(among);
            let from = self.heard.len() as u64 + 1;
            let Some(client) = try_login(machines.machine(leader).orders, USERS[0], from) else {
                continue;
            };
            assert_eq!(client.sequence, from, "the new leader has fewer messages");
            return (leader, client);
        }
    }

    pub(crate) fn finish(&mut self, machines: &Machines, among: &[usize]) {
        let (leader, client) = self.move_to(machines, among);
        let confirmed = self.accepted().into_iter().max().unwrap_or(0);
        for request in confirmed + 1..=self.asked {
            client.send(&order(request));
        }
        assert!(self.hear_until(&client, self.asked), "the leader left");
        let again = try_login(machines.machine(leader).orders, USERS[0], 1).unwrap();
        let whole = Self::everything(&again);
        assert_eq!(
            whole[..self.heard.len()],
            self.heard,
            "the leader's stream differs from what was heard"
        );
        self.heard = whole;
        let accepted = self.accepted();
        let once: BTreeSet<u32> = accepted.iter().copied().collect();
        assert_eq!(once.len(), accepted.len(), "an order happened twice");
        assert_eq!(
            once,
            (1..=self.asked).collect(),
            "a confirmed order was lost"
        );
    }

    pub(crate) fn everything(client: &Client) -> Vec<Vec<u8>> {
        let mut all = Vec::new();
        while let Some(message) = Self::take(client).unwrap() {
            all.push(message);
        }
        all
    }
}

#[test]
fn three_machines_are_one_exchange_and_only_the_leader_takes_clients() {
    let machines = Machines::started();
    let (leader, client) = machines.leader();
    for follower in machines.followers(leader) {
        assert!(machines.refuses_clients(follower));
    }
    let mut orders = Orders::default();

    orders.trade(&client, 50);
    orders.finish(&machines, &[leader]);

    machines.agree(&[0, 1, 2]);
    assert_eq!(client.session, b"OB20270104");
}

#[test]
fn killing_the_leader_loses_and_repeats_nothing_and_it_comes_back_as_a_follower() {
    let mut machines = Machines::started();
    let (first, client) = machines.leader();
    let mut orders = Orders::default();
    orders.trade(&client, 30);
    orders.send_without_waiting(&client, 30);

    machines.kill(first);
    let others = machines.followers(first);
    orders.finish(&machines, &others);
    machines.start(first);

    machines.agree(&[0, 1, 2]);
    assert!(machines.refuses_clients(first));
}

#[test]
fn trading_goes_on_without_one_follower_which_catches_up_when_it_returns() {
    let mut machines = Machines::started();
    let (leader, client) = machines.leader();
    let [gone, _] = machines.followers(leader);
    let mut orders = Orders::default();
    orders.trade(&client, 10);

    machines.kill(gone);
    orders.trade(&client, 200);
    machines.start(gone);
    orders.trade(&client, 10);

    machines.agree(&[0, 1, 2]);
}

#[test]
fn with_two_machines_dead_trading_stops_until_one_is_back() {
    let mut machines = Machines::started();
    let (leader, client) = machines.leader();
    let [first, second] = machines.followers(leader);
    let mut orders = Orders::default();
    orders.trade(&client, 10);

    machines.kill(first);
    machines.kill(second);
    orders.send_without_waiting(&client, 5);
    assert!(
        is_closed(&client.socket),
        "a leader on its own kept its client"
    );
    assert!(machines.refuses_clients(leader));
    machines.start(first);

    orders.finish(&machines, &[leader, first]);
    machines.agree(&[leader, first]);
}

fn signal(machine: &Exchange, signal: &str) {
    let sent = Process::new("kill")
        .args([signal, &machine.process.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
}

#[test]
fn a_frozen_leader_confirms_nothing_when_it_wakes_and_gives_up_the_lead() {
    let machines = Machines::started();
    let (old, client) = machines.leader();
    let others = machines.followers(old);
    let mut orders = Orders::default();
    orders.trade(&client, 10);

    signal(machines.machine(old), "-STOP");
    orders.send_without_waiting(&client, 5);
    let (new, _) = machines.leader_among(&others);
    signal(machines.machine(old), "-CONT");

    let mut heard_from_the_old = Orders::default();
    while let Ok(packet) = read_packet(&client.socket) {
        if let ServerPacket::SequencedData(message) = ServerPacket::decode(&packet).unwrap() {
            heard_from_the_old.heard.push(message.to_vec());
        }
    }
    let confirmed_since = heard_from_the_old
        .accepted()
        .into_iter()
        .filter(|&request| request > 10)
        .count();
    assert_eq!(confirmed_since, 0);
    assert_ne!(new, old);
    orders.finish(&machines, &others);
    machines.agree(&[0, 1, 2]);
}
