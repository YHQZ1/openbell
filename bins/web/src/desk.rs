use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::{broadcast, watch};

use crate::portfolio::{Account, Click, ClickId, Order};

const NOTES_WAITING: usize = 256;
pub(crate) const MOST_PAGES: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Status {
    #[default]
    Away,
    CatchingUp,
    Ready,
}

impl Status {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Away => "away",
            Self::CatchingUp => "catching_up",
            Self::Ready => "ready",
        }
    }
}

#[derive(Default)]
pub(crate) struct Ledger {
    pub(crate) status: Status,
    pub(crate) day: Option<String>,
    pub(crate) accounts: BTreeMap<u32, Account>,
    pub(crate) pending: BTreeMap<(u32, ClickId), u32>,
}

impl Ledger {
    pub(crate) fn clicked(&self, account: u32, click: ClickId) -> Option<(Click, Option<Order>)> {
        let account = self.accounts.get(&account)?;
        let click = account.click(click)?;
        let order = match click {
            Click::Accepted(number) => account.order(number),
            Click::Rejected(_) => None,
        };
        Some((click, order))
    }

    pub(crate) fn next_number(&self, account: u32) -> Option<u32> {
        let heard = self.accounts.get(&account)?.last_number();
        let sent = self
            .pending
            .range((account, ClickId([0; 14]))..=(account, ClickId([u8::MAX; 14])))
            .map(|(_, &number)| number)
            .max()
            .unwrap_or(0);
        heard.max(sent).checked_add(1)
    }
}

pub(crate) type Note = Arc<str>;

pub(crate) struct Desk {
    ledger: Mutex<Ledger>,
    pages: Mutex<BTreeMap<u32, broadcast::Sender<Note>>>,
    status: watch::Sender<(Status, Option<String>)>,
    logouts: broadcast::Sender<[u8; 32]>,
}

impl Default for Desk {
    fn default() -> Self {
        Self {
            ledger: Mutex::default(),
            pages: Mutex::default(),
            status: watch::Sender::new((Status::Away, None)),
            logouts: broadcast::Sender::new(NOTES_WAITING),
        }
    }
}

impl Desk {
    pub(crate) fn ledger(&self) -> MutexGuard<'_, Ledger> {
        lock(&self.ledger)
    }

    pub(crate) fn turn(&self, status: Status) {
        let day = {
            let mut ledger = self.ledger();
            ledger.status = status;
            ledger.day.clone()
        };
        self.status.send_if_modified(|told| {
            let news = (status, day);
            let changed = *told != news;
            *told = news;
            changed
        });
    }

    pub(crate) fn watch_status(&self) -> watch::Receiver<(Status, Option<String>)> {
        self.status.subscribe()
    }

    pub(crate) fn watch_logouts(&self) -> broadcast::Receiver<[u8; 32]> {
        self.logouts.subscribe()
    }

    pub(crate) fn log_out(&self, token_hash: [u8; 32]) {
        let _nobody_listening = self.logouts.send(token_hash);
    }

    pub(crate) fn subscribe(&self, person: u32) -> Option<broadcast::Receiver<Note>> {
        let mut pages = lock(&self.pages);
        pages.retain(|_, sender| sender.receiver_count() > 0);
        let sender = pages
            .entry(person)
            .or_insert_with(|| broadcast::Sender::new(NOTES_WAITING));
        (sender.receiver_count() < MOST_PAGES).then(|| sender.subscribe())
    }

    pub(crate) fn tell(&self, person: u32, note: Note) {
        if let Some(sender) = lock(&self.pages).get(&person) {
            let _nobody_listening = sender.send(note);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
