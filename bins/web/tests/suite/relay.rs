use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const LOOKS_EVERY: Duration = Duration::from_millis(20);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    To(SocketAddr),
    Closed,
    Silent,
}

#[derive(Clone)]
pub(crate) struct Relay {
    pub(crate) address: SocketAddr,
    way: Arc<Mutex<Way>>,
}

impl Relay {
    pub(crate) fn start(way: Way) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = Self {
            address: listener.local_addr().unwrap(),
            way: Arc::new(Mutex::new(way)),
        };
        let accepting = relay.clone();
        thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                let relay = accepting.clone();
                thread::spawn(move || relay.carry(socket));
            }
        });
        relay
    }

    pub(crate) fn turn(&self, way: Way) {
        *self.way.lock().unwrap() = way;
    }

    pub(crate) fn upstream(&self) -> SocketAddr {
        match self.way() {
            Way::To(address) => address,
            Way::Closed | Way::Silent => panic!("the relay leads nowhere"),
        }
    }

    fn way(&self) -> Way {
        *self.way.lock().unwrap()
    }

    fn carry(&self, near: TcpStream) {
        let opened = self.way();
        let far = match opened {
            Way::Closed => return,
            Way::Silent => None,
            Way::To(address) => Some(TcpStream::connect(address).unwrap()),
        };
        let Some(far) = far else {
            while self.way() != Way::Closed {
                thread::sleep(LOOKS_EVERY);
            }
            return;
        };
        let back = (far.try_clone().unwrap(), near.try_clone().unwrap());
        let relay = self.clone();
        thread::spawn(move || relay.copy(back.0, back.1, opened));
        self.copy(near, far, opened);
    }

    fn copy(&self, mut from: TcpStream, mut to: TcpStream, opened: Way) {
        from.set_read_timeout(Some(LOOKS_EVERY)).unwrap();
        let mut buffer = [0; 4096];
        loop {
            let read = from.read(&mut buffer);
            match self.way() {
                way if way == opened => {}
                Way::Silent => {
                    thread::sleep(LOOKS_EVERY);
                    continue;
                }
                _ => break,
            }
            match read {
                Ok(0) => break,
                Ok(read) => {
                    if to.write_all(&buffer[..read]).is_err() {
                        break;
                    }
                }
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
        let _closed = from.shutdown(Shutdown::Both);
        let _closed = to.shutdown(Shutdown::Both);
    }
}
