use std::io::{self, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use openbell_raft::Id;

use crate::peer::{Frame, Hello, read_frame};

const FRAMES_WAITING: usize = 64;
const MOST_SAYING_HELLO: usize = 8;
const HELLO_WITHIN: Duration = Duration::from_secs(2);
const WRITE_WITHIN: Duration = Duration::from_secs(1);
const CONNECT_WITHIN: Duration = Duration::from_millis(500);
const AGAIN_AFTER: Duration = Duration::from_millis(100);

pub type Notices = Arc<dyn Fn(&str) + Send + Sync>;
pub(crate) type Deliver = Arc<dyn Fn(Id, Frame) -> bool + Send + Sync>;

pub(crate) struct Peers {
    queues: [Option<SyncSender<Vec<u8>>>; 3],
}

impl Peers {
    #[cfg(test)]
    pub(crate) fn to(queues: [Option<SyncSender<Vec<u8>>>; 3]) -> Self {
        Self { queues }
    }

    pub(crate) fn send(&self, to: Id, frame: Vec<u8>) {
        if let Some(queue) = &self.queues[to.index()] {
            let _dropped_when_full = queue.try_send(frame);
        }
    }
}

struct Listening {
    hello: Hello,
    deliver: Deliver,
    notices: Notices,
    incoming: Mutex<[Option<TcpStream>; 3]>,
    saying_hello: AtomicUsize,
}

pub(crate) fn start(
    hello: Hello,
    listener: TcpListener,
    addresses: [SocketAddr; 3],
    deliver: Deliver,
    notices: &Notices,
) -> io::Result<Peers> {
    let mut queues = [None, None, None];
    for to in hello.machine.others() {
        let (queue, waiting) = sync_channel(FRAMES_WAITING);
        queues[to.index()] = Some(queue);
        let address = addresses[to.index()];
        let notices = Arc::clone(notices);
        thread::Builder::new()
            .name(format!("send to {to:?}"))
            .spawn(move || keep_sending(hello, to, address, &waiting, &notices))?;
    }
    let listening = Arc::new(Listening {
        hello,
        deliver,
        notices: Arc::clone(notices),
        incoming: Mutex::default(),
        saying_hello: AtomicUsize::new(0),
    });
    thread::Builder::new()
        .name("machines".into())
        .spawn(move || accept(&listening, &listener))?;
    Ok(Peers { queues })
}

fn accept(listening: &Arc<Listening>, listener: &TcpListener) {
    for socket in listener.incoming() {
        let Ok(socket) = socket else {
            thread::sleep(AGAIN_AFTER);
            continue;
        };
        if listening.saying_hello.load(Ordering::SeqCst) >= MOST_SAYING_HELLO {
            continue;
        }
        listening.saying_hello.fetch_add(1, Ordering::SeqCst);
        let shared = Arc::clone(listening);
        let spawned = thread::Builder::new()
            .name("receive".into())
            .spawn(move || receive(&shared, socket));
        if spawned.is_err() {
            listening.saying_hello.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

fn receive(listening: &Listening, mut socket: TcpStream) {
    let mut body = Vec::new();
    let greeted = greet_back(listening, &mut socket, &mut body);
    listening.saying_hello.fetch_sub(1, Ordering::SeqCst);
    let Some(from) = greeted else {
        return;
    };
    let mut buffered = io::BufReader::new(socket);
    while let Ok(frame) = read_frame(&mut buffered, &mut body) {
        if !(listening.deliver)(from, frame) {
            return;
        }
    }
}

fn greet_back(listening: &Listening, socket: &mut TcpStream, body: &mut Vec<u8>) -> Option<Id> {
    socket.set_read_timeout(Some(HELLO_WITHIN)).ok()?;
    socket.set_write_timeout(Some(WRITE_WITHIN)).ok()?;
    let theirs = match read_frame(socket, body) {
        Ok(Frame::Hello(hello)) => hello,
        Ok(_) => return None,
        Err(error) => {
            if error.kind() == io::ErrorKind::InvalidData {
                (listening.notices)(&format!("refusing a connection: {error}"));
            }
            return None;
        }
    };
    socket.write_all(&encoded(listening.hello)).ok()?;
    if objection(listening.hello, theirs, None).is_some() {
        return None;
    }
    socket.set_read_timeout(None).ok()?;
    let from = theirs.machine;
    let mut incoming = listening
        .incoming
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(older) = incoming[from.index()].replace(socket.try_clone().ok()?) {
        let _closed = older.shutdown(Shutdown::Both);
    }
    Some(from)
}

fn keep_sending(
    hello: Hello,
    to: Id,
    address: SocketAddr,
    waiting: &Receiver<Vec<u8>>,
    notices: &Notices,
) {
    let mut said = String::new();
    loop {
        match connect(hello, to, address) {
            Ok(mut socket) => {
                said.clear();
                loop {
                    let frame = match waiting.recv_timeout(AGAIN_AFTER) {
                        Ok(frame) => Some(frame),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => return,
                    };
                    if closed(&socket) {
                        break;
                    }
                    if frame.is_some_and(|frame| socket.write_all(&frame).is_err()) {
                        break;
                    }
                }
            }
            Err(Some(objection)) => {
                if objection != said {
                    notices(&format!("refusing {to:?} at {address}: {objection}"));
                    said = objection;
                }
            }
            Err(None) => {}
        }
        thread::sleep(AGAIN_AFTER);
        while waiting.try_recv().is_ok() {}
    }
}

fn connect(hello: Hello, to: Id, address: SocketAddr) -> Result<TcpStream, Option<String>> {
    let quietly = |_: io::Error| None;
    let mut socket = TcpStream::connect_timeout(&address, CONNECT_WITHIN).map_err(quietly)?;
    socket.set_nodelay(true).map_err(quietly)?;
    socket
        .set_write_timeout(Some(WRITE_WITHIN))
        .map_err(quietly)?;
    socket
        .set_read_timeout(Some(HELLO_WITHIN))
        .map_err(quietly)?;
    socket.write_all(&encoded(hello)).map_err(quietly)?;
    let theirs = match read_frame(&mut socket, &mut Vec::new()) {
        Ok(Frame::Hello(theirs)) => theirs,
        Ok(_) => return Err(Some("it did not say hello".to_owned())),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            return Err(Some(error.to_string()));
        }
        Err(_) => return Err(None),
    };
    match objection(hello, theirs, Some(to)) {
        Some(objection) => Err(Some(objection)),
        None => Ok(socket),
    }
}

fn closed(socket: &TcpStream) -> bool {
    if socket.set_nonblocking(true).is_err() {
        return true;
    }
    let peeked = socket.peek(&mut [0]);
    let blocking = socket.set_nonblocking(false);
    let open = matches!(&peeked, Err(error) if error.kind() == io::ErrorKind::WouldBlock);
    !open || blocking.is_err()
}

fn encoded(hello: Hello) -> Vec<u8> {
    let mut bytes = Vec::new();
    Frame::Hello(hello).encode(&mut bytes);
    bytes
}

fn objection(ours: Hello, theirs: Hello, expected: Option<Id>) -> Option<String> {
    if theirs.machine == ours.machine {
        return Some(format!(
            "it says it is machine {:?}, as this one does",
            theirs.machine
        ));
    }
    if expected.is_some_and(|expected| expected != theirs.machine) {
        return Some(format!("it says it is machine {:?}", theirs.machine));
    }
    if theirs.rules != ours.rules {
        return Some(format!(
            "it runs rules version {} and this machine runs {}, so the engines would drift apart",
            theirs.rules, ours.rules
        ));
    }
    (theirs.setup != ours.setup).then(|| {
        "its stocks, accounts or deposits differ from this machine's, so the engines would drift \
         apart"
            .to_owned()
    })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    fn hello(machine: Id) -> Hello {
        Hello {
            machine,
            rules: 1,
            setup: [7; 32],
        }
    }

    #[test]
    fn only_the_expected_machine_with_the_same_rules_and_setup_is_let_in() {
        let ours = hello(Id::A);
        let good = hello(Id::B);

        assert_eq!(objection(ours, good, Some(Id::B)), None);
        assert_eq!(objection(ours, good, None), None);
        for (theirs, reason) in [
            (hello(Id::A), "as this one does"),
            (hello(Id::C), "it says it is machine C"),
            (Hello { rules: 2, ..good }, "rules version 2"),
            (
                Hello {
                    setup: [8; 32],
                    ..good
                },
                "stocks, accounts or deposits",
            ),
        ] {
            let found = objection(ours, theirs, Some(Id::B)).unwrap();
            assert!(found.contains(reason), "{found}");
        }
    }

    #[test]
    fn a_connection_the_other_side_closed_is_noticed_before_writing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (theirs, _) = listener.accept().unwrap();
        assert!(!closed(&ours));

        drop(theirs);
        thread::sleep(Duration::from_millis(50));

        assert!(closed(&ours));
    }

    fn free_address() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    }

    fn machine_a(b: SocketAddr) -> (Peers, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let addresses = [address, b, free_address()];
        let notices: Notices = Arc::new(|_| {});
        let deliver: Deliver = Arc::new(|_, _| true);
        let peers = start(hello(Id::A), listener, addresses, deliver, &notices).unwrap();
        (peers, address)
    }

    fn is_dropped(socket: &mut TcpStream) -> bool {
        use std::io::Read;

        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        match socket.read(&mut [0]) {
            Ok(read) => read == 0,
            Err(error) => error.kind() == io::ErrorKind::ConnectionReset,
        }
    }

    #[test]
    fn a_connection_that_never_says_hello_is_dropped() {
        let (_peers, address) = machine_a(free_address());

        assert!(is_dropped(&mut TcpStream::connect(address).unwrap()));
    }

    #[test]
    fn a_machine_that_connects_again_replaces_its_older_connection() {
        let (_peers, address) = machine_a(free_address());
        let Ok(mut first) = connect(hello(Id::B), Id::A, address) else {
            panic!("the first was refused");
        };
        assert!(!closed(&first));

        let second = connect(hello(Id::B), Id::A, address);

        assert!(second.is_ok());
        assert!(is_dropped(&mut first));
    }

    #[test]
    fn what_waited_while_a_machine_was_away_is_not_sent_when_it_returns() {
        let b = free_address();
        let (peers, _) = machine_a(b);
        let check = |term| {
            let mut frame = Vec::new();
            Frame::Check {
                term,
                clock: 0,
                state: None,
            }
            .encode(&mut frame);
            frame
        };
        peers.send(Id::B, check(1));
        thread::sleep(AGAIN_AFTER * 3);

        let listener = TcpListener::bind(b).unwrap();
        let (mut socket, _) = listener.accept().unwrap();
        let mut body = Vec::new();
        read_frame(&mut socket, &mut body).unwrap();
        socket.write_all(&encoded(hello(Id::B))).unwrap();
        peers.send(Id::B, check(2));

        let first = read_frame(&mut socket, &mut body).unwrap();
        assert!(matches!(first, Frame::Check { term: 2, .. }));
    }

    #[test]
    fn a_frame_for_a_machine_with_a_full_queue_is_dropped_without_waiting() {
        let (queue, frames) = sync_channel(1);
        let peers = Peers::to([None, Some(queue), None]);
        let (done, finished) = channel();

        thread::spawn(move || {
            peers.send(Id::B, vec![1]);
            peers.send(Id::B, vec![2]);
            done.send(())
        });

        assert!(
            finished.recv_timeout(Duration::from_secs(5)).is_ok(),
            "it waited for room"
        );
        assert_eq!(frames.try_iter().collect::<Vec<_>>(), [vec![1]]);
    }
}
