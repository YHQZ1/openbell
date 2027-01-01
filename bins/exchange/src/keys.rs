use std::collections::BTreeMap;
use std::hint::black_box;
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use openbell_engine::Account;
use sha2::{Digest, Sha256};

type Hash = [u8; 32];

struct Bot {
    account: Account,
    socket: TcpStream,
    revoked: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    valid: BTreeMap<Account, Hash>,
    coming: Option<(u64, BTreeMap<Account, Hash>)>,
    complete: bool,
    bots: BTreeMap<u64, Bot>,
}

impl State {
    fn disconnect(&self, which: impl Fn(Account) -> bool) {
        for bot in self.bots.values().filter(|bot| which(bot.account)) {
            bot.revoked.store(true, Ordering::SeqCst);
            let _closed = bot.socket.shutdown(Shutdown::Both);
        }
    }
}

#[derive(Default)]
pub(crate) struct Keys {
    state: Mutex<State>,
}

pub(crate) enum Refusal {
    TooSoon,
    WrongKey,
}

pub(crate) struct Admitted<'a> {
    keys: &'a Keys,
    connection: u64,
    pub(crate) account: Account,
    revoked: Arc<AtomicBool>,
}

impl Admitted<'_> {
    pub(crate) fn revoked(&self) -> bool {
        self.revoked.load(Ordering::SeqCst)
    }
}

impl Drop for Admitted<'_> {
    fn drop(&mut self) {
        self.keys.lock().bots.remove(&self.connection);
    }
}

impl Keys {
    pub(crate) fn service_connected(&self, connection: u64) {
        self.lock().coming = Some((connection, BTreeMap::new()));
    }

    pub(crate) fn service_gone(&self, connection: u64) {
        let mut state = self.lock();
        if matches!(state.coming, Some((from, _)) if from == connection) {
            state.coming = None;
        }
    }

    pub(crate) fn key(&self, connection: u64, account: Account, hash: Hash) {
        let mut state = self.lock();
        match &mut state.coming {
            Some((from, coming)) if *from == connection => {
                coming.insert(account, hash);
            }
            _ => {
                if state.valid.insert(account, hash) != Some(hash) {
                    state.disconnect(|bot| bot == account);
                }
            }
        }
    }

    pub(crate) fn key_off(&self, account: Account) {
        let mut state = self.lock();
        state.valid.remove(&account);
        if let Some((_, coming)) = &mut state.coming {
            coming.remove(&account);
        }
        state.disconnect(|bot| bot == account);
    }

    pub(crate) fn complete(&self, connection: u64) {
        let mut state = self.lock();
        let Some((_, coming)) = state.coming.take_if(|(from, _)| *from == connection) else {
            return;
        };
        let before = std::mem::replace(&mut state.valid, coming);
        state.disconnect(|bot| before.get(&bot) != state.valid.get(&bot));
        state.complete = true;
    }

    pub(crate) fn admit(
        &self,
        account: Account,
        key: &[u8],
        connection: u64,
        socket: &TcpStream,
    ) -> Result<Admitted<'_>, Refusal> {
        let offered: Hash = Sha256::digest(key.to_ascii_uppercase()).into();
        let mut state = self.lock();
        if !state.complete {
            return Err(Refusal::TooSoon);
        }
        if !same(state.valid.get(&account), &offered) {
            return Err(Refusal::WrongKey);
        }
        let socket = socket.try_clone().map_err(|_| Refusal::TooSoon)?;
        let revoked = Arc::new(AtomicBool::new(false));
        state.bots.insert(
            connection,
            Bot {
                account,
                socket,
                revoked: Arc::clone(&revoked),
            },
        );
        Ok(Admitted {
            keys: self,
            connection,
            account,
            revoked,
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn same(known: Option<&Hash>, offered: &Hash) -> bool {
    let difference = known
        .unwrap_or(&[0; 32])
        .iter()
        .zip(offered)
        .fold(0, |difference, (known, offered)| {
            difference | black_box(known ^ offered)
        });
    known.is_some() & (black_box(difference) == 0)
}
