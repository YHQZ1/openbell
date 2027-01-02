use std::collections::BTreeMap;
use std::path::Path;

use openbell_engine::{Account, Command, Engine, Event, RULES_VERSION};
use openbell_protocol::itch::{self, Side};
use openbell_sequencer::{Header, Log};

use crate::portfolio::Portfolio;

const UNITS_IN_A_DOLLAR: u64 = 10_000;
const NANOS_IN_A_DAY: u64 = 86_400_000_000_000;

#[derive(Default)]
pub struct Heard {
    pub portfolios: BTreeMap<u32, Portfolio>,
    pub replies: BTreeMap<u32, u64>,
    pub sent: BTreeMap<u32, u64>,
    pub feed: Vec<Vec<u8>>,
}

#[derive(Default)]
struct Replayed {
    engine: Engine,
    orders: BTreeMap<(u32, u32), Command>,
    repeated: BTreeMap<u32, u64>,
    replies: BTreeMap<u32, u64>,
    feed: Vec<Vec<u8>>,
    cash_in: u64,
    shares_in: BTreeMap<u16, u64>,
    stocks: Vec<itch::Symbol>,
}

fn replay(log: &Path, day: u32) -> Result<Replayed, String> {
    let header = Header {
        trading_day: day,
        rules_version: RULES_VERSION,
    };
    let log = Log::open(log, header).map_err(|error| format!("the log: {error}"))?;
    let mut replayed = Replayed::default();
    let mut events = Vec::new();
    let mut opening = log.opening();
    let mut entries = log.entries();
    loop {
        let (time, bytes) =
            if let Some(entry) = opening.next_entry().map_err(|error| error.to_string())? {
                (entry.time, entry.bytes)
            } else if let Some(stored) = entries.next_entry().map_err(|error| error.to_string())? {
                (stored.time, stored.bytes)
            } else {
                break;
            };
        if bytes.is_empty() {
            continue;
        }
        let time = time % NANOS_IN_A_DAY;
        let command = Command::decode(bytes).map_err(|error| error.to_string())?;
        match command {
            Command::AddStock { symbol } => replayed.stocks.push(symbol),
            Command::DepositCash { amount, .. } => replayed.cash_in += amount,
            Command::DepositShares { symbol, shares, .. } => {
                let locate = (1..)
                    .zip(&replayed.stocks)
                    .find(|&(_, &known)| known == symbol)
                    .map_or(0, |(locate, _)| locate);
                *replayed.shares_in.entry(locate).or_default() += shares;
            }
            Command::Enter {
                account, request, ..
            }
            | Command::Replace {
                account, request, ..
            } => {
                if let Some(first) = replayed.orders.insert((account.0, request), command) {
                    if first != command {
                        return Err(format!(
                            "account {} sent two different orders as {request}",
                            account.0
                        ));
                    }
                    *replayed.repeated.entry(account.0).or_default() += 1;
                }
            }
            _ => {}
        }
        replayed.engine.apply(time, &command, &mut events);
        for event in events.drain(..) {
            match event {
                Event::Reply(reply) => *replayed.replies.entry(reply.account.0).or_default() += 1,
                Event::Feed(message) => {
                    let mut bytes = Vec::new();
                    message
                        .encode(&mut bytes)
                        .map_err(|error| format!("{error:?}"))?;
                    replayed.feed.push(bytes);
                }
                Event::Refused { command, reason } => {
                    return Err(format!("{command:?} refused: {reason:?}"));
                }
            }
        }
    }
    Ok(replayed)
}

pub fn check(log: &Path, day: u32, heard: &Heard) -> Result<(), String> {
    let replayed = replay(log, day)?;
    check_requests(&replayed, heard)?;
    check_balances(&replayed, heard)?;
    check_books(&replayed, heard)
}

fn check_requests(replayed: &Replayed, heard: &Heard) -> Result<(), String> {
    for (&account, &sent) in &heard.sent {
        let logged = replayed
            .orders
            .range((account, 0)..=(account, u32::MAX))
            .count() as u64;
        let repeated = replayed.repeated.get(&account).copied().unwrap_or(0);
        if logged != sent || repeated != 0 {
            return Err(format!(
                "account {account} sent {sent} orders, the log has {logged} and {repeated} again"
            ));
        }
        let made = replayed.replies.get(&account).copied().unwrap_or(0);
        let received = heard.replies.get(&account).copied().unwrap_or(0);
        if made != received {
            return Err(format!(
                "account {account} received {received} replies, the log makes {made}"
            ));
        }
    }
    Ok(())
}

fn check_balances(replayed: &Replayed, heard: &Heard) -> Result<(), String> {
    let mut cash = 0;
    let mut shares: BTreeMap<u16, u64> = BTreeMap::new();
    for (&account, portfolio) in &heard.portfolios {
        let holding = replayed
            .engine
            .cash(Account(account))
            .ok_or_else(|| format!("account {account} is not in the log"))?;
        if holding.total != portfolio.cash() {
            return Err(format!(
                "account {account} has {} dollars in the engine and {} by its replies",
                holding.total / UNITS_IN_A_DOLLAR,
                portfolio.cash() / UNITS_IN_A_DOLLAR
            ));
        }
        cash += holding.total;
        for (locate, &symbol) in (1..).zip(&replayed.stocks) {
            let held = replayed.engine.shares(Account(account), locate).total;
            if held != portfolio.shares(symbol) {
                return Err(format!(
                    "account {account} has {held} {symbol} in the engine and {} by its replies",
                    portfolio.shares(symbol)
                ));
            }
            *shares.entry(locate).or_default() += held;
        }
    }
    if cash != replayed.cash_in || shares != replayed.shares_in {
        return Err("cash or shares appeared or vanished".into());
    }
    Ok(())
}

fn check_books(replayed: &Replayed, heard: &Heard) -> Result<(), String> {
    if replayed.feed != heard.feed {
        return Err(format!(
            "the feed sent {} messages that are not the {} the log makes",
            heard.feed.len(),
            replayed.feed.len()
        ));
    }
    let mut market = openbell_replay::Market::default();
    for message in &heard.feed {
        market.apply(&itch::parse(message).map_err(|error| error.to_string())?);
    }
    let stats = market.stats();
    if !stats.refused.is_empty()
        || stats.out_of_turn.count + stats.crossed.count + stats.locked.count > 0
    {
        return Err(format!("the feed does not make sound books: {stats:?}"));
    }
    for (locate, symbol) in (1..).zip(&replayed.stocks) {
        for side in [Side::Buy, Side::Sell] {
            let own = replayed
                .engine
                .book(locate)
                .into_iter()
                .flat_map(|book| book.orders(side));
            let from_feed = market
                .book(locate)
                .into_iter()
                .flat_map(|book| book.orders(side));
            if !own.eq(from_feed) {
                return Err(format!("the feed rebuilds a different {symbol} book"));
            }
        }
    }
    Ok(())
}
