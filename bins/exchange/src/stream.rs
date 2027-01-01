use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use openbell_protocol::soup::ServerPacket;

const MOST_BYTES_AT_ONCE: usize = 64 * 1024;

#[derive(Default)]
struct History {
    packets: Vec<u8>,
    ends: Vec<usize>,
    ended: bool,
    closed: bool,
}

#[derive(Default)]
pub(crate) struct Stream {
    history: Mutex<History>,
    changed: Condvar,
}

pub(crate) enum Taken {
    Messages(u64),
    Nothing,
    End,
    Stop,
}

impl Stream {
    pub(crate) fn push(&self, message: &[u8]) {
        let mut history = self.lock();
        ServerPacket::SequencedData(message)
            .encode(&mut history.packets)
            .expect("our messages are far shorter than a packet can be");
        let end = history.packets.len();
        history.ends.push(end);
    }

    pub(crate) fn announce(&self) {
        let _history = self.lock();
        self.changed.notify_all();
    }

    pub(crate) fn end(&self) {
        self.lock().ended = true;
        self.changed.notify_all();
    }

    pub(crate) fn is_ended(&self) -> bool {
        self.lock().ended
    }

    pub(crate) fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    pub(crate) fn next_number(&self) -> u64 {
        self.lock().ends.len() as u64 + 1
    }

    pub(crate) fn take(
        &self,
        from: u64,
        gone: &AtomicBool,
        wait: Duration,
        out: &mut Vec<u8>,
    ) -> Taken {
        let first = usize::try_from(from - 1).unwrap_or(usize::MAX);
        let (history, _timeout) = self
            .changed
            .wait_timeout_while(self.lock(), wait, |history| {
                history.ends.len() <= first
                    && !history.ended
                    && !history.closed
                    && !gone.load(Ordering::SeqCst)
            })
            .unwrap_or_else(PoisonError::into_inner);
        if history.closed || gone.load(Ordering::SeqCst) {
            return Taken::Stop;
        }
        if history.ends.len() <= first {
            return if history.ended {
                Taken::End
            } else {
                Taken::Nothing
            };
        }
        let start = first
            .checked_sub(1)
            .map_or(0, |before| history.ends[before]);
        let fitting = history.ends[first..]
            .partition_point(|&end| end - start <= MOST_BYTES_AT_ONCE)
            .max(1);
        out.clear();
        out.extend_from_slice(&history.packets[start..history.ends[first + fitting - 1]]);
        Taken::Messages(fitting as u64)
    }

    fn lock(&self) -> MutexGuard<'_, History> {
        self.history.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
