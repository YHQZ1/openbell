use openbell_protocol::itch::Side;
use openbell_protocol::ouch::{
    CancelOrder, ClOrdId, EnterOrder, Inbound, ReplaceOrder, TimeInForce,
};
use serde_json::Value;

use crate::exchange::{Exchange, MAKER, OTHER_MAKER, STOCKS, symbol};
use crate::harness::{Person, World};

const TRADES: usize = 10_000;

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        u32::try_from(self.0 % u64::from(limit)).unwrap()
    }
}

fn act(random: &mut Random, exchange: &Exchange, account: u32, next: &mut u32) {
    let side = if random.below(2) == 0 {
        Side::Buy
    } else {
        Side::Sell
    };
    let price = 1_000_000 + u64::from(random.below(21)) * 100;
    let shares = 1 + random.below(40);
    let time_in_force = if random.below(3) == 0 {
        TimeInForce::Ioc
    } else {
        TimeInForce::Day
    };
    let old = 1 + random.below((*next).max(1));
    let order = match random.below(10) {
        0 => Inbound::Cancel(CancelOrder {
            user_ref: old,
            quantity: random.below(2) * random.below(20),
        }),
        1 => {
            *next += 1;
            Inbound::Replace(ReplaceOrder {
                orig_user_ref: old,
                user_ref: *next,
                quantity: shares * 2,
                price,
                time_in_force,
                cl_ord_id: ClOrdId(*b"replacement   "),
            })
        }
        _ => {
            *next += 1;
            Inbound::Enter(EnterOrder {
                user_ref: *next,
                side,
                quantity: shares,
                symbol: symbol(STOCKS[random.below(3) as usize]),
                price,
                time_in_force,
                cl_ord_id: ClOrdId(*b"random order  "),
            })
        }
    };
    exchange.send(account, order);
}

fn matches_the_engine(world: &World, account: u32, shown: &Value) {
    let balances = world.exchange.balances(account).unwrap();
    assert_eq!(shown["cash"], balances.cash.total, "{account}");
    assert_eq!(
        shown["cash_set_aside"], balances.cash.set_aside,
        "{account}"
    );
    for (name, holding) in STOCKS.iter().zip(&balances.shares) {
        let held = shown["shares"]
            .as_array()
            .unwrap()
            .iter()
            .find(|share| share["symbol"] == *name);
        let total = held.map_or(0, |share| share["shares"].as_u64().unwrap());
        let set_aside = held.map_or(0, |share| share["set_aside"].as_u64().unwrap());
        assert_eq!(
            (total, set_aside),
            (holding.total, holding.set_aside),
            "{account} {name}"
        );
    }
    let orders = shown["orders"].as_array().unwrap();
    let cash: u64 = orders
        .iter()
        .filter(|order| order["side"] == "buy")
        .map(|order| order["open"].as_u64().unwrap() * order["price"].as_u64().unwrap())
        .sum();
    assert_eq!(cash, balances.cash.set_aside, "{account}");
}

#[tokio::test(flavor = "multi_thread")]
async fn after_ten_thousand_random_trades_every_portfolio_matches_the_engine() {
    let mut world = World::start().await;
    let mut people: Vec<Person> = Vec::new();
    let mut accounts = vec![(MAKER, 0), (OTHER_MAKER, 0)];
    for (id, name) in [(1, "asha"), (2, "ben"), (3, "cleo")] {
        let person = world.person(id, name).await;
        let (status, _) = person.post("/api/key", &serde_json::json!({})).await;
        assert_eq!(status, 201);
        person
            .until_portfolio("the bot account", |p| !p["bot"].is_null())
            .await;
        accounts.push((person.account, 0));
        accounts.push((person.account + 1, 0));
        people.push(person);
    }

    let mut random = Random(0x0005_EED0_BE11);
    for day in 0..2 {
        let mut trades = 0;
        let mut actions = 0;
        while trades < TRADES / 2 {
            let at = random.below(u32::try_from(accounts.len()).unwrap()) as usize;
            let (account, next) = &mut accounts[at];
            act(&mut random, &world.exchange, *account, next);
            actions += 1;
            if actions % 500 == 0 {
                trades = people
                    .iter()
                    .flat_map(|person| [person.account, person.account + 1])
                    .map(|account| world.exchange.fills(account))
                    .sum();
            }
            assert!(actions < 200_000, "only {trades} trades");
        }
        for person in &people {
            let wanted = [person.account, person.account + 1]
                .map(|account| world.exchange.balances(account).unwrap().cash);
            person
                .until_portfolio("caught up", |p| {
                    p["browser"]["cash"] == wanted[0].total
                        && p["bot"]["cash"] == wanted[1].total
                        && p["browser"]["cash_set_aside"] == wanted[0].set_aside
                        && p["bot"]["cash_set_aside"] == wanted[1].set_aside
                })
                .await;
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let shown_again = person.portfolio().await;
            matches_the_engine(&world, person.account, &shown_again["browser"]);
            matches_the_engine(&world, person.account + 1, &shown_again["bot"]);
        }
        if day == 0 {
            let before = people[0].portfolio().await;
            world.restart_service().await;
            let after = people[0]
                .until_portfolio("read again", |p| p["exchange"] == "ready")
                .await;
            assert_eq!(before, after);
            let old = people[0].day.clone();
            world.exchange.new_day();
            for person in &mut people {
                person
                    .until_portfolio("the new day", |p| {
                        p["exchange"] == "ready" && p["day"] != old.as_str()
                    })
                    .await;
            }
            for (_, next) in &mut accounts {
                *next = 0;
            }
        }
    }
}
