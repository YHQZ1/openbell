use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use openbell_engine::Account;

use crate::clock::Day;
use crate::stream::Stream;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum To {
    Account(Account),
    Feed,
    Door,
}

pub(crate) struct Today {
    pub(crate) day: Day,
    pub(crate) session: String,
    feed: Arc<Stream>,
    door: Arc<Stream>,
    accounts: Mutex<BTreeMap<Account, Arc<Stream>>>,
}

impl Today {
    pub(crate) fn new(day: Day, accounts: impl Iterator<Item = Account>) -> Self {
        Self {
            day,
            session: format!("OB{day}"),
            feed: Arc::default(),
            door: Arc::default(),
            accounts: Mutex::new(
                accounts
                    .map(|account| (account, Arc::default()))
                    .collect::<BTreeMap<_, _>>(),
            ),
        }
    }

    pub(crate) fn stream(&self, to: To) -> Arc<Stream> {
        match to {
            To::Account(account) => Arc::clone(lock(&self.accounts).entry(account).or_default()),
            To::Feed => Arc::clone(&self.feed),
            To::Door => Arc::clone(&self.door),
        }
    }

    pub(crate) fn end(&self) {
        self.every(Stream::end);
    }

    pub(crate) fn close(&self) {
        self.every(Stream::close);
    }

    fn every(&self, action: impl Fn(&Stream)) {
        action(&self.feed);
        action(&self.door);
        lock(&self.accounts)
            .values()
            .for_each(|stream| action(stream));
    }
}

pub(crate) struct Current(Mutex<Arc<Today>>);

impl Current {
    pub(crate) fn new(today: Arc<Today>) -> Self {
        Self(Mutex::new(today))
    }

    pub(crate) fn get(&self) -> Arc<Today> {
        Arc::clone(&lock(&self.0))
    }

    pub(crate) fn set(&self, today: Arc<Today>) {
        *lock(&self.0) = today;
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
