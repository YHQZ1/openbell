use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use openbell_engine::{
    Account, CancelReason, ClientOrderId, Command, Engine, Event, Holding, Liquidity, RejectReason,
    Reply, ReplyBody, TimeInForce,
};
use openbell_protocol::door;
use openbell_protocol::itch::Symbol;
use openbell_protocol::ouch::{self, ClOrdId, Decoded, Inbound, OrderDetails, Outbound};
use openbell_protocol::soup::{ClientPacket, PacketReader, RejectCode, ServerPacket};
use sha2::{Digest, Sha256};

pub(crate) const STOCKS: [&str; 3] = ["AAA", "BBB", "CCC"];
pub(crate) const MAKER: u32 = 1;
pub(crate) const OTHER_MAKER: u32 = 2;
pub(crate) const DOOR_USER: &str = "door";
pub(crate) const DOOR_PASSWORD: &str = "doorsecret";
pub(crate) const FEED_USER: &str = "feed";
pub(crate) const FEED_PASSWORD: &str = "feedsecret";
const IDLE: Duration = Duration::from_millis(2_500);
const MAKER_CASH: u64 = 1_000_000_000_000;
const MAKER_SHARES: u64 = 1_000_000_000;

pub(crate) fn symbol(name: &str) -> Symbol {
    let mut symbol = [b' '; 8];
    symbol[..name.len()].copy_from_slice(name.as_bytes());
    Symbol(symbol)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Port {
    Door,
    Feed,
}

struct Closing {
    account: u32,
    cash: u64,
    shares: Vec<(usize, u64)>,
}

#[derive(Default)]
struct Inner {
    engine: Engine,
    events: Vec<Event>,
    clock: u64,
    day: u32,
    replies: Vec<Vec<u8>>,
    feed: Vec<Vec<u8>>,
    accounts: BTreeSet<u32>,
    keys: BTreeMap<u32, [u8; 32]>,
    keys_ready: bool,
    away: bool,
    feed_away: bool,
    holding: bool,
    muted: bool,
    day_ends_at_login: bool,
    door_logins: usize,
    asked: Vec<u64>,
    cut_at: Option<u64>,
    held: Vec<(u32, Vec<u8>)>,
    door: Option<u64>,
    sockets: BTreeMap<u64, TcpStream>,
    connections: u64,
    heard: Vec<String>,
    violations: Vec<String>,
}

impl Inner {
    fn session(&self) -> String {
        format!("OB202701{:02}", self.day)
    }

    fn apply(&mut self, command: Command) {
        self.clock += 1;
        self.engine.apply(self.clock, &command, &mut self.events);
        let mut bytes = Vec::new();
        for event in std::mem::take(&mut self.events) {
            bytes.clear();
            match event {
                Event::Reply(reply) => {
                    let account = reply.account.0;
                    if account < door::FIRST_ACCOUNT {
                        continue;
                    }
                    outbound(&reply).encode(&mut bytes);
                    let message = &bytes;
                    self.push(&door::Reply::Order { account, message });
                }
                Event::Feed(message) => {
                    message.encode(&mut bytes).unwrap();
                    self.feed.push(bytes.clone());
                }
                Event::Refused { command, reason } => {
                    panic!("the engine refused {command:?}: {reason:?}")
                }
            }
        }
    }

    fn push(&mut self, reply: &door::Reply<'_>) {
        let mut bytes = Vec::new();
        reply.encode(&mut bytes);
        self.replies.push(bytes);
    }

    fn open_day(&mut self, balances: &[Closing]) {
        self.engine = Engine::default();
        self.replies.clear();
        self.feed.clear();
        for name in STOCKS {
            self.apply(Command::AddStock {
                symbol: symbol(name),
            });
        }
        for maker in [MAKER, OTHER_MAKER] {
            let account = Account(maker);
            self.apply(Command::OpenAccount { account });
            self.apply(Command::DepositCash {
                account,
                amount: MAKER_CASH,
            });
            for name in STOCKS {
                self.apply(Command::DepositShares {
                    account,
                    symbol: symbol(name),
                    shares: MAKER_SHARES,
                });
            }
        }
        for Closing {
            account: number,
            cash,
            shares,
        } in balances
        {
            let account = Account(*number);
            self.apply(Command::OpenAccount { account });
            self.apply(Command::DepositCash {
                account,
                amount: *cash,
            });
            self.push(&door::Reply::Joined {
                account: *number,
                cash: *cash,
            });
            for &(stock, shares) in shares {
                let symbol = symbol(STOCKS[stock]);
                self.apply(Command::DepositShares {
                    account,
                    symbol,
                    shares,
                });
                self.push(&door::Reply::Holds {
                    account: *number,
                    symbol,
                    shares,
                });
            }
        }
        self.apply(Command::OpenMarket);
    }

    fn trade(&mut self, account: u32, message: &[u8]) {
        let account = Account(account);
        let command = match Inbound::decode(message) {
            Ok(Decoded::Supported(Inbound::Enter(order))) => Command::Enter {
                account,
                request: order.user_ref,
                side: order.side,
                shares: order.quantity,
                symbol: order.symbol,
                price: order.price,
                time_in_force: in_force(order.time_in_force),
                client_order_id: ClientOrderId(order.cl_ord_id.0),
            },
            Ok(Decoded::Supported(Inbound::Replace(order))) => Command::Replace {
                account,
                original: order.orig_user_ref,
                request: order.user_ref,
                shares: order.quantity,
                price: order.price,
                time_in_force: in_force(order.time_in_force),
                client_order_id: ClientOrderId(order.cl_ord_id.0),
            },
            Ok(Decoded::Supported(Inbound::Cancel(cancel))) => Command::Cancel {
                account,
                request: cancel.user_ref,
                shares: cancel.quantity,
            },
            _ => {
                self.violations.push("an order that is not OUCH".to_owned());
                return;
            }
        };
        self.apply(command);
    }

    fn join(&mut self, account: u32, cash: u64) {
        if !self.accounts.insert(account) {
            self.push(&door::Reply::JoinRefused { account });
            return;
        }
        let number = Account(account);
        self.apply(Command::OpenAccount { account: number });
        self.apply(Command::DepositCash {
            account: number,
            amount: cash,
        });
        self.push(&door::Reply::Joined { account, cash });
    }

    fn request(&mut self, message: &[u8]) -> bool {
        let request = match door::Request::decode(message) {
            Ok(request) => request,
            Err(error) => {
                self.violations.push(error.to_string());
                return false;
            }
        };
        let account = match request {
            door::Request::Join { account, .. }
            | door::Request::Order { account, .. }
            | door::Request::Key { account, .. }
            | door::Request::KeyOff { account } => Some(account),
            door::Request::KeysReady => None,
        };
        let joins = matches!(request, door::Request::Join { .. });
        if let Some(account) = account
            && (!(1_000..=999_999).contains(&account)
                || (!joins && !self.accounts.contains(&account)))
        {
            self.violations
                .push(format!("a request for account {account}"));
            return false;
        }
        match request {
            door::Request::Join { account, cash } => {
                self.heard.push(format!("join {account}"));
                self.join(account, cash);
            }
            door::Request::Order { account, message } => {
                self.heard.push(format!("order {account}"));
                if self.holding {
                    self.held.push((account, message.to_vec()));
                } else {
                    self.trade(account, message);
                }
            }
            door::Request::Key { account, hash } => {
                self.heard.push(format!("key {account}"));
                self.keys.insert(account, hash);
            }
            door::Request::KeyOff { account } => {
                self.heard.push(format!("key off {account}"));
                self.keys.remove(&account);
            }
            door::Request::KeysReady => {
                self.heard.push("keys ready".to_owned());
                self.keys_ready = true;
            }
        }
        true
    }

    fn hang_up(&mut self) {
        for socket in std::mem::take(&mut self.sockets).into_values() {
            let _closed = socket.shutdown(Shutdown::Both);
        }
        self.door = None;
    }
}

#[derive(Default)]
struct Shared {
    inner: Mutex<Inner>,
    changed: Condvar,
}

#[derive(Clone)]
pub(crate) struct Exchange {
    shared: Arc<Shared>,
    pub(crate) door: SocketAddr,
    pub(crate) feed: SocketAddr,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Balances {
    pub(crate) cash: Holding,
    pub(crate) shares: Vec<Holding>,
}

impl Exchange {
    pub(crate) fn start() -> Self {
        let door = TcpListener::bind("127.0.0.1:0").unwrap();
        let feed = TcpListener::bind("127.0.0.1:0").unwrap();
        let shared: Arc<Shared> = Arc::default();
        {
            let mut inner = shared.inner.lock().unwrap();
            inner.day = 1;
            inner.open_day(&[]);
        }
        let exchange = Self {
            door: door.local_addr().unwrap(),
            feed: feed.local_addr().unwrap(),
            shared,
        };
        for (listener, port) in [(door, Port::Door), (feed, Port::Feed)] {
            let exchange = exchange.clone();
            thread::spawn(move || {
                for socket in listener.incoming().flatten() {
                    let exchange = exchange.clone();
                    thread::spawn(move || {
                        let _gone = exchange.serve(socket, port);
                    });
                }
            });
        }
        exchange
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.shared.inner.lock().unwrap()
    }

    fn change<T>(&self, change: impl FnOnce(&mut Inner) -> T) -> T {
        let result = change(&mut self.lock());
        self.shared.changed.notify_all();
        result
    }

    pub(crate) fn stop(&self) {
        self.change(|inner| {
            inner.away = true;
            inner.keys.clear();
            inner.keys_ready = false;
            inner.hang_up();
        });
    }

    pub(crate) fn come_back(&self) {
        self.change(|inner| inner.away = false);
    }

    pub(crate) fn stop_feed(&self, away: bool) {
        self.change(|inner| {
            inner.feed_away = away;
            if away {
                let door = inner.door;
                for (&number, socket) in &inner.sockets {
                    if Some(number) != door {
                        let _closed = socket.shutdown(Shutdown::Both);
                    }
                }
                inner.sockets.retain(|&number, _| Some(number) == door);
            }
        });
    }

    pub(crate) fn mute(&self, muted: bool) {
        self.change(|inner| inner.muted = muted);
    }

    pub(crate) fn end_the_day_at_the_next_login(&self) {
        self.change(|inner| inner.day_ends_at_login = true);
    }

    pub(crate) fn door_logins(&self) -> usize {
        self.lock().door_logins
    }

    pub(crate) fn door_asked(&self) -> Vec<u64> {
        self.lock().asked.clone()
    }

    pub(crate) fn cut_the_door_after(&self, messages: Option<u64>) {
        self.change(|inner| inner.cut_at = messages);
    }

    pub(crate) fn door_messages(&self) -> u64 {
        self.lock().replies.len() as u64
    }

    pub(crate) fn replace_the_log(&self) {
        self.change(|inner| {
            inner.hang_up();
            inner.accounts.clear();
            inner.open_day(&[]);
        });
    }

    pub(crate) fn replace_the_log_with_a_longer_one(&self, account: u32, cash: u64) {
        self.change(|inner| {
            let length = inner.replies.len();
            inner.hang_up();
            inner.open_day(&[Closing {
                account,
                cash,
                shares: vec![(0, 1); length],
            }]);
        });
    }

    pub(crate) fn say_nonsense(&self) {
        self.change(|inner| inner.replies.push(b"?".to_vec()));
    }

    pub(crate) fn hold(&self) {
        self.change(|inner| inner.holding = true);
    }

    pub(crate) fn held(&self) -> usize {
        self.lock().held.len()
    }

    pub(crate) fn lose_held(&self) {
        self.change(|inner| {
            inner.holding = false;
            inner.held.clear();
        });
    }

    pub(crate) fn release(&self) {
        self.change(|inner| {
            inner.holding = false;
            for (account, message) in std::mem::take(&mut inner.held) {
                inner.trade(account, &message);
            }
        });
    }

    pub(crate) fn send(&self, account: u32, order: Inbound) {
        let mut message = Vec::new();
        order.encode(&mut message);
        self.change(|inner| inner.trade(account, &message));
    }

    pub(crate) fn new_day(&self) {
        self.change(|inner| {
            inner.apply(Command::CloseMarket);
            let balances: Vec<_> = inner
                .accounts
                .iter()
                .map(|&number| {
                    let account = Account(number);
                    let shares = (0..STOCKS.len())
                        .filter_map(|stock| {
                            let locate = u16::try_from(stock + 1).unwrap();
                            let held = inner.engine.shares(account, locate).total;
                            (held > 0).then_some((stock, held))
                        })
                        .collect();
                    Closing {
                        account: number,
                        cash: inner.engine.cash(account).unwrap().total,
                        shares,
                    }
                })
                .collect();
            inner.hang_up();
            inner.held.clear();
            inner.keys.clear();
            inner.keys_ready = false;
            inner.day += 1;
            inner.open_day(&balances);
        });
    }

    pub(crate) fn balances(&self, account: u32) -> Option<Balances> {
        let inner = self.lock();
        let account = Account(account);
        Some(Balances {
            cash: inner.engine.cash(account)?,
            shares: (1..=u16::try_from(STOCKS.len()).unwrap())
                .map(|locate| inner.engine.shares(account, locate))
                .collect(),
        })
    }

    pub(crate) fn fills(&self, account: u32) -> usize {
        let inner = self.lock();
        inner
            .replies
            .iter()
            .filter(|bytes| {
                matches!(
                    door::Reply::decode(bytes).unwrap(),
                    door::Reply::Order { account: owner, message }
                        if owner == account && message[0] == b'E'
                )
            })
            .count()
    }

    pub(crate) fn accepted(&self, account: u32) -> Vec<String> {
        let inner = self.lock();
        inner
            .replies
            .iter()
            .filter_map(|bytes| match door::Reply::decode(bytes).unwrap() {
                door::Reply::Order {
                    account: owner,
                    message,
                } if owner == account => match Outbound::decode(message).unwrap() {
                    Outbound::Accepted { order, .. } => {
                        Some(String::from_utf8_lossy(&order.cl_ord_id.0).into_owned())
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    pub(crate) fn heard(&self) -> Vec<String> {
        self.lock().heard.clone()
    }

    pub(crate) fn forget_heard(&self) {
        self.lock().heard.clear();
    }

    pub(crate) fn keys_ready(&self) -> bool {
        self.lock().keys_ready
    }

    pub(crate) fn lets_in(&self, account: u32, key: &str) -> bool {
        let inner = self.lock();
        let hash: [u8; 32] = Sha256::digest(key.to_ascii_uppercase().as_bytes()).into();
        inner.keys_ready && inner.keys.get(&account) == Some(&hash)
    }

    pub(crate) fn violations(&self) -> Vec<String> {
        self.lock().violations.clone()
    }

    fn serve(&self, socket: TcpStream, port: Port) -> io::Result<()> {
        socket.set_read_timeout(Some(IDLE))?;
        let mut packets = Packets {
            socket: socket.try_clone()?,
            reader: PacketReader::new(u16::MAX),
            buffer: Vec::new(),
        };
        let login = packets.next()?;
        let Ok(ClientPacket::LoginRequest {
            username,
            password,
            session,
            sequence,
        }) = ClientPacket::decode(&login)
        else {
            return Ok(());
        };
        let (number, from) = {
            let mut inner = self.lock();
            if inner.away || (port == Port::Feed && inner.feed_away) {
                return Ok(());
            }
            let (user, secret) = match port {
                Port::Door => (DOOR_USER, DOOR_PASSWORD),
                Port::Feed => (FEED_USER, FEED_PASSWORD),
            };
            let refusal = if username != user.as_bytes() || password != secret.as_bytes() {
                Some(RejectCode::NotAuthorized)
            } else if (!session.is_empty() && session != inner.session().as_bytes())
                || (port == Port::Door && inner.door.is_some())
            {
                Some(RejectCode::SessionNotAvailable)
            } else {
                None
            };
            if let Some(code) = refusal {
                return send(&socket, &ServerPacket::LoginRejected(code));
            }
            inner.connections += 1;
            let number = inner.connections;
            inner.sockets.insert(number, socket.try_clone()?);
            if port == Port::Door {
                inner.door = Some(number);
                inner.door_logins += 1;
                inner.asked.push(sequence);
                inner.keys_ready = false;
            }
            let stream = match port {
                Port::Door => &inner.replies,
                Port::Feed => &inner.feed,
            };
            let next = stream.len() as u64 + 1;
            let from = match sequence {
                0 => (next - 1).max(1),
                wanted => wanted.min(next),
            };
            let session = inner.session();
            send(
                &socket,
                &ServerPacket::LoginAccepted {
                    session: session.as_bytes(),
                    sequence: from,
                },
            )?;
            (number, from)
        };
        if port == Port::Door && self.change(|inner| std::mem::take(&mut inner.day_ends_at_login)) {
            self.new_day();
        }
        let writer = {
            let exchange = self.clone();
            let socket = socket.try_clone()?;
            thread::spawn(move || exchange.write(&socket, port, number, from))
        };
        while let Ok(packet) = packets.next() {
            match ClientPacket::decode(&packet) {
                Ok(ClientPacket::UnsequencedData(message)) if port == Port::Door => {
                    let welcome = self.change(|inner| {
                        inner.sockets.contains_key(&number) && inner.request(message)
                    });
                    if !welcome {
                        break;
                    }
                }
                Ok(ClientPacket::Heartbeat | ClientPacket::Debug(_)) => {}
                _ => break,
            }
        }
        self.change(|inner| {
            inner.sockets.remove(&number);
            if inner.door == Some(number) {
                inner.door = None;
            }
        });
        let _closed = socket.shutdown(Shutdown::Both);
        let _finished = writer.join();
        Ok(())
    }

    fn write(&self, socket: &TcpStream, port: Port, number: u64, mut next: u64) {
        let mut inner = self.lock();
        while inner.sockets.contains_key(&number) {
            let stream = match port {
                Port::Door => &inner.replies,
                Port::Feed => &inner.feed,
            };
            let mut bytes = Vec::new();
            let most = inner.cut_at.filter(|_| port == Port::Door);
            let cut = most.is_some_and(|most| stream.len() as u64 > most);
            let most = most.map_or(usize::MAX, |most| usize::try_from(most).unwrap());
            for message in stream
                .iter()
                .take(most)
                .skip(usize::try_from(next - 1).unwrap())
            {
                ServerPacket::SequencedData(message)
                    .encode(&mut bytes)
                    .unwrap();
                next += 1;
            }
            let muted = inner.muted;
            drop(inner);
            if muted {
                bytes.clear();
            } else if bytes.is_empty() {
                ServerPacket::Heartbeat.encode(&mut bytes).unwrap();
            }
            if (&*socket).write_all(&bytes).is_err() {
                return;
            }
            if cut {
                let _closed = socket.shutdown(Shutdown::Both);
                return;
            }
            inner = self.lock();
            let sent = next;
            inner = self
                .shared
                .changed
                .wait_timeout_while(inner, Duration::from_millis(500), |inner| {
                    let stream = match port {
                        Port::Door => &inner.replies,
                        Port::Feed => &inner.feed,
                    };
                    inner.sockets.contains_key(&number) && stream.len() as u64 + 1 == sent
                })
                .unwrap()
                .0;
        }
    }
}

struct Packets {
    socket: TcpStream,
    reader: PacketReader,
    buffer: Vec<u8>,
}

impl Packets {
    fn next(&mut self) -> io::Result<Vec<u8>> {
        loop {
            let mut input = self.buffer.as_slice();
            let packet = self
                .reader
                .read(&mut input)
                .map_err(io::Error::other)?
                .map(<[u8]>::to_vec);
            let taken = self.buffer.len() - input.len();
            self.buffer.drain(..taken);
            if let Some(packet) = packet {
                return Ok(packet);
            }
            let mut chunk = [0; 4096];
            let read = self.socket.read(&mut chunk)?;
            if read == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }
}

fn send(mut socket: &TcpStream, packet: &ServerPacket<'_>) -> io::Result<()> {
    let mut bytes = Vec::new();
    packet.encode(&mut bytes).map_err(io::Error::other)?;
    socket.write_all(&bytes)
}

fn in_force(time_in_force: ouch::TimeInForce) -> TimeInForce {
    match time_in_force {
        ouch::TimeInForce::Day => TimeInForce::Day,
        ouch::TimeInForce::Ioc => TimeInForce::ImmediateOrCancel,
    }
}

fn on_the_wire(time_in_force: TimeInForce) -> ouch::TimeInForce {
    match time_in_force {
        TimeInForce::Day => ouch::TimeInForce::Day,
        TimeInForce::ImmediateOrCancel => ouch::TimeInForce::Ioc,
    }
}

fn outbound(reply: &Reply) -> Outbound {
    let timestamp = reply.time;
    let details =
        |user_ref, order_number, side, quantity, symbol, price, tif, id: ClientOrderId| {
            OrderDetails {
                user_ref,
                side,
                quantity,
                symbol,
                price,
                time_in_force: on_the_wire(tif),
                order_number,
                state: ouch::OrderState::Live,
                cl_ord_id: ClOrdId(id.0),
            }
        };
    match reply.body {
        ReplyBody::Accepted {
            request,
            order,
            side,
            shares,
            symbol,
            price,
            time_in_force,
            client_order_id,
        } => Outbound::Accepted {
            timestamp,
            order: details(
                request,
                order,
                side,
                shares,
                symbol,
                price,
                time_in_force,
                client_order_id,
            ),
        },
        ReplyBody::Replaced {
            original,
            request,
            order,
            side,
            shares: _,
            open,
            symbol,
            price,
            time_in_force,
            client_order_id,
        } => Outbound::Replaced {
            timestamp,
            orig_user_ref: original,
            order: details(
                request,
                order,
                side,
                open,
                symbol,
                price,
                time_in_force,
                client_order_id,
            ),
        },
        ReplyBody::Cancelled {
            request,
            shares,
            reason,
            ..
        } => Outbound::Canceled {
            timestamp,
            user_ref: request,
            quantity: shares,
            reason: match reason {
                CancelReason::Requested | CancelReason::InvalidReplace => {
                    ouch::CancelReason::UserRequested
                }
                CancelReason::ImmediateOrCancel => ouch::CancelReason::ImmediateOrCancel,
                CancelReason::MarketClosed => ouch::CancelReason::Closed,
            },
        },
        ReplyBody::SelfTradePrevented {
            request,
            shares,
            prevented,
            price,
            ..
        } => Outbound::AiqCanceled {
            timestamp,
            user_ref: request,
            decremented: shares,
            prevented,
            price,
        },
        ReplyBody::Executed {
            request,
            shares,
            price,
            liquidity,
            match_number,
            ..
        } => Outbound::Executed {
            timestamp,
            user_ref: request,
            quantity: shares,
            price,
            liquidity: match liquidity {
                Liquidity::Added => ouch::Liquidity::Added,
                Liquidity::Removed => ouch::Liquidity::Removed,
            },
            match_number,
        },
        ReplyBody::Rejected {
            request,
            reason,
            client_order_id,
        } => Outbound::Rejected {
            timestamp,
            user_ref: request,
            reason: match reason {
                RejectReason::NotEnoughCash | RejectReason::NotEnoughShares => {
                    ouch::RejectReason::InsufficientFunds
                }
                RejectReason::UnknownStock => ouch::RejectReason::InvalidSymbol,
                RejectReason::MarketNotOpen => ouch::RejectReason::DestinationClosed,
                RejectReason::InvalidSize => ouch::RejectReason::InvalidQuantity,
                RejectReason::InvalidPrice => ouch::RejectReason::InvalidPrice,
                _ => ouch::RejectReason::Other,
            },
            cl_ord_id: ClOrdId(client_order_id.0),
        },
    }
}
