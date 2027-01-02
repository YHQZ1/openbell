use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use openbell_protocol::door::{Reply, Request};
use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::ouch::ClOrdId;
use openbell_protocol::ouch::{CancelOrder, EnterOrder, Inbound, Outbound, TimeInForce};
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::{mpsc, oneshot};

use crate::config::LinkConfig;
use crate::db::{self, Member};
use crate::desk::{Desk, Status};
use crate::json::{self, is_browser, owner};
use crate::link::{self, Heard, Wire};
use crate::portfolio::{Account, Change, Click, ClickId, Order};
use crate::say;

pub(crate) const PLAY_MONEY: u64 = 1_000_000_000;
const WAITING: usize = 1_024;

#[derive(Clone, Copy)]
pub(crate) struct NewOrder {
    pub(crate) account: u32,
    pub(crate) click: ClickId,
    pub(crate) symbol: Symbol,
    pub(crate) side: Side,
    pub(crate) shares: u32,
    pub(crate) price: u64,
    pub(crate) time_in_force: TimeInForce,
}

#[derive(Debug)]
pub(crate) enum Answer {
    Sent,
    Done(Click, Option<Order>),
    Pending,
    NotWaiting,
    NotJoined,
    OldDay,
    Away,
    Unsure,
}

pub(crate) enum Ask {
    Enter {
        order: NewOrder,
        day: String,
        answer: oneshot::Sender<Answer>,
    },
    Cancel {
        account: u32,
        number: u32,
        day: String,
        answer: oneshot::Sender<Answer>,
    },
    Check {
        person: u32,
    },
}

#[derive(Default)]
struct Connected {
    wire: Option<Wire>,
    catching_up: Option<CatchingUp>,
    asked_to_join: BTreeSet<u32>,
}

struct CatchingUp {
    day: String,
    left: u64,
    accounts: BTreeMap<u32, Account>,
}

struct Clerk {
    desk: Arc<Desk>,
    pool: PgPool,
    link: Connected,
    must_start_over: bool,
}

pub(crate) fn open(config: LinkConfig, desk: Arc<Desk>, pool: PgPool) -> mpsc::Sender<Ask> {
    let (ask, mut asked) = mpsc::channel(WAITING);
    let (tell, mut heard) = mpsc::channel(WAITING);
    tokio::spawn(link::follow("door", config, tell));
    tokio::spawn(async move {
        let mut clerk = Clerk {
            desk,
            pool,
            link: Connected::default(),
            must_start_over: false,
        };
        loop {
            tokio::select! {
                news = heard.recv() => {
                    let Some(news) = news else { return };
                    clerk.hear(news).await;
                }
                request = asked.recv() => {
                    let Some(request) = request else { return };
                    clerk.take(request).await;
                }
            }
        }
    });
    ask
}

impl Clerk {
    async fn hear(&mut self, news: Heard) {
        match news {
            Heard::Joined {
                wire,
                session,
                behind,
                resumed,
            } => {
                if resumed && self.must_start_over {
                    wire.start_over();
                    return;
                }
                self.must_start_over = false;
                let accounts = match self.link.catching_up.take() {
                    _ if !resumed => BTreeMap::new(),
                    Some(half_read) => half_read.accounts,
                    None => self.desk.ledger().accounts.clone(),
                };
                self.link = Connected {
                    wire: Some(wire),
                    catching_up: Some(CatchingUp {
                        day: session,
                        left: behind,
                        accounts,
                    }),
                    asked_to_join: BTreeSet::new(),
                };
                self.desk.turn(Status::CatchingUp);
                if behind == 0 {
                    self.caught_up().await;
                }
            }
            Heard::Message(bytes) => self.message(&bytes).await,
            Heard::Lost => {
                self.link = Connected {
                    catching_up: self.link.catching_up.take(),
                    ..Connected::default()
                };
                self.desk.turn(Status::Away);
            }
        }
    }

    async fn message(&mut self, bytes: &[u8]) {
        if self.link.wire.is_none() {
            return;
        }
        if let Some(catching_up) = &mut self.link.catching_up {
            if apply(&mut catching_up.accounts, bytes).is_err() {
                self.give_up();
                return;
            }
            catching_up.left = catching_up.left.saturating_sub(1);
            if catching_up.left == 0 {
                self.caught_up().await;
            }
            return;
        }
        let heard = apply(&mut self.desk.ledger().accounts, bytes);
        match heard {
            Ok(Some((account, Some(change)))) => self.tell_about(account, &change),
            Ok(Some((account, None))) => {
                let note = json!({"type": "refresh"}).to_string();
                self.desk.tell(owner(account), note.into());
            }
            Ok(None) => {}
            Err(()) => self.give_up(),
        }
    }

    fn give_up(&mut self) {
        say("door: the exchange sent something that does not fit, connecting again");
        if let Some(wire) = self.link.wire.take() {
            wire.start_over();
        }
        self.link.catching_up = None;
        self.must_start_over = true;
        self.desk.turn(Status::Away);
    }

    fn tell_about(&self, account: u32, change: &Change) {
        if is_browser(account) {
            let lost: Vec<ClickId> = {
                let mut ledger = self.desk.ledger();
                if let Some(click) = change.click {
                    ledger.pending.remove(&(account, click));
                }
                let lost = ledger
                    .pending
                    .iter()
                    .filter(|&(&(other, _), &number)| other == account && number <= change.number)
                    .map(|(&(_, click), _)| click)
                    .collect::<Vec<_>>();
                for &click in &lost {
                    ledger.pending.remove(&(account, click));
                }
                lost
            };
            for click in lost {
                self.not_confirmed(account, click);
            }
        }
        let note = json::change(account, change).to_string();
        self.desk.tell(owner(account), note.into());
    }

    fn not_confirmed(&self, account: u32, click: ClickId) {
        let note = json!({"type": "not_confirmed", "click": click.text()});
        self.desk.tell(owner(account), note.to_string().into());
    }

    async fn caught_up(&mut self) {
        let Some(catching_up) = self.link.catching_up.take() else {
            return;
        };
        let unanswered = {
            let mut ledger = self.desk.ledger();
            if ledger.day.as_ref() != Some(&catching_up.day) {
                ledger.pending.clear();
            }
            ledger.day = Some(catching_up.day);
            ledger.accounts = catching_up.accounts;
            std::mem::take(&mut ledger.pending)
        };
        for (account, click) in unanswered.into_keys() {
            if self.desk.ledger().clicked(account, click).is_none() {
                self.not_confirmed(account, click);
            }
        }
        if let Err(why) = self.send_everyone().await {
            say(&format!("door: cannot send the accounts and keys: {why}"));
            self.give_up();
            return;
        }
        self.desk.turn(Status::Ready);
    }

    async fn send_everyone(&mut self) -> Result<(), String> {
        let members = db::members(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
        for member in &members {
            self.join(member).await?;
        }
        for member in &members {
            if let Some(hash) = member.key_hash {
                let account = member.account.saturating_add(1);
                self.send(&Request::Key { account, hash }).await?;
            }
        }
        self.send(&Request::KeysReady).await
    }

    async fn join(&mut self, member: &Member) -> Result<(), String> {
        let bot = member.has_bot.then(|| member.account.saturating_add(1));
        for account in [Some(member.account), bot].into_iter().flatten() {
            let missing = !self.desk.ledger().accounts.contains_key(&account);
            if missing && !self.link.asked_to_join.contains(&account) {
                let join = Request::Join {
                    account,
                    cash: PLAY_MONEY,
                };
                self.send(&join).await?;
                self.link.asked_to_join.insert(account);
            }
        }
        Ok(())
    }

    async fn send(&self, request: &Request<'_>) -> Result<(), String> {
        let wire = self.link.wire.as_ref().ok_or("not connected")?;
        let mut bytes = Vec::new();
        request.encode(&mut bytes);
        wire.send(&bytes).await.map_err(|error| error.to_string())
    }

    async fn order(&self, account: u32, message: Inbound) -> Result<(), String> {
        let mut bytes = Vec::new();
        message.encode(&mut bytes);
        let order = Request::Order {
            account,
            message: &bytes,
        };
        self.send(&order).await
    }

    async fn take(&mut self, request: Ask) {
        match request {
            Ask::Enter { order, day, answer } => {
                let result = self.enter(order, &day).await;
                let _gone = answer.send(result);
            }
            Ask::Cancel {
                account,
                number,
                day,
                answer,
            } => {
                let result = self.cancel(account, number, &day).await;
                let _gone = answer.send(result);
            }
            Ask::Check { person } => {
                if let Err(why) = self.check(person).await {
                    say(&format!("door: cannot send an account or key: {why}"));
                }
            }
        }
    }

    async fn check(&mut self, person: u32) -> Result<(), String> {
        if self.desk.ledger().status != Status::Ready {
            return Ok(());
        }
        let member = db::member(&self.pool, person)
            .await
            .map_err(|error| error.to_string())?;
        let Some(member) = member else {
            return Ok(());
        };
        self.join(&member).await?;
        if member.has_bot {
            let account = member.account.saturating_add(1);
            let key = match member.key_hash {
                Some(hash) => Request::Key { account, hash },
                None => Request::KeyOff { account },
            };
            self.send(&key).await?;
        }
        Ok(())
    }

    async fn enter(&mut self, order: NewOrder, day: &str) -> Answer {
        let NewOrder { account, click, .. } = order;
        let number = {
            let mut ledger = self.desk.ledger();
            if let Some(answer) = settled(&ledger, account, click, day) {
                return answer;
            }
            let Some(number) = ledger.next_number(account) else {
                return Answer::NotJoined;
            };
            ledger.pending.insert((account, click), number);
            number
        };
        let message = Inbound::Enter(EnterOrder {
            user_ref: number,
            side: order.side,
            quantity: order.shares,
            symbol: order.symbol,
            price: order.price,
            time_in_force: order.time_in_force,
            cl_ord_id: ClOrdId(click.0),
        });
        match self.order(account, message).await {
            Ok(()) => Answer::Sent,
            Err(_) => Answer::Unsure,
        }
    }

    async fn cancel(&mut self, account: u32, number: u32, day: &str) -> Answer {
        {
            let ledger = self.desk.ledger();
            if ledger.day.as_deref().is_some_and(|today| today != day) {
                return Answer::OldDay;
            }
            if ledger.status != Status::Ready {
                return Answer::Away;
            }
            if !ledger
                .accounts
                .get(&account)
                .is_some_and(|account| account.waits(number))
            {
                return Answer::NotWaiting;
            }
        }
        let cancel = Inbound::Cancel(CancelOrder {
            user_ref: number,
            quantity: 0,
        });
        match self.order(account, cancel).await {
            Ok(()) => Answer::Sent,
            Err(_) => Answer::Unsure,
        }
    }
}

pub(crate) fn settled(
    ledger: &crate::desk::Ledger,
    account: u32,
    click: ClickId,
    day: &str,
) -> Option<Answer> {
    if ledger.day.as_deref().is_some_and(|today| today != day) {
        return Some(Answer::OldDay);
    }
    if let Some((click, order)) = ledger.clicked(account, click) {
        return Some(Answer::Done(click, order));
    }
    if ledger.pending.contains_key(&(account, click)) {
        return Some(Answer::Pending);
    }
    if ledger.status != Status::Ready {
        return Some(Answer::Away);
    }
    (!ledger.accounts.contains_key(&account)).then_some(Answer::NotJoined)
}

type Heeded = Option<(u32, Option<Change>)>;

fn apply(accounts: &mut BTreeMap<u32, Account>, bytes: &[u8]) -> Result<Heeded, ()> {
    match Reply::decode(bytes).map_err(|_| ())? {
        Reply::Joined { account, cash } => {
            accounts.insert(account, Account::new(cash, is_browser(account)));
            Ok(Some((account, None)))
        }
        Reply::Holds {
            account,
            symbol,
            shares,
        } => {
            accounts.get_mut(&account).ok_or(())?.hold(symbol, shares);
            Ok(Some((account, None)))
        }
        Reply::JoinRefused { .. } => Ok(None),
        Reply::Order { account, message } => {
            let reply = Outbound::decode(message).map_err(|_| ())?;
            let state = accounts.get_mut(&account).ok_or(())?;
            let change = state.hear(&reply).map_err(|_| ())?;
            Ok(change.map(|change| (account, Some(change))))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn after_giving_up_it_never_carries_on_from_what_it_holds() {
        let mut clerk = Clerk {
            desk: Arc::default(),
            pool: PgPool::connect_lazy("postgres://nobody@127.0.0.1:1/none").unwrap(),
            link: Connected::default(),
            must_start_over: false,
        };
        let joined = |wire: &Wire, resumed| Heard::Joined {
            wire: wire.clone(),
            session: "OB20270104".to_owned(),
            behind: 5,
            resumed,
        };
        let wires = [Wire::idle().await, Wire::idle().await, Wire::idle().await];
        clerk.hear(joined(&wires[0], false)).await;
        clerk.hear(Heard::Message(b"nonsense".to_vec())).await;
        clerk.hear(Heard::Lost).await;

        clerk.hear(joined(&wires[1], true)).await;

        assert!(wires[1].is_distrusted());
        assert!(clerk.link.wire.is_none());
        clerk.hear(Heard::Lost).await;
        clerk.hear(joined(&wires[2], false)).await;
        assert!(!wires[2].is_distrusted());
        assert!(clerk.link.wire.is_some());
    }
}
