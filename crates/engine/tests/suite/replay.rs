use openbell_engine::{Account, Command, Engine, RULES_VERSION};
use openbell_protocol::itch::Side;

use crate::common::{AAA, ASHA, BEN, CHEN, buy, cancel, client, dollars, replace, run, sell};

fn day() -> Vec<Command> {
    let mut commands = vec![Command::AddStock { symbol: AAA }];
    for account in [ASHA, BEN, CHEN] {
        commands.push(Command::OpenAccount { account });
        commands.push(Command::DepositCash {
            account,
            amount: dollars(10_000),
        });
        commands.push(Command::DepositShares {
            account,
            symbol: AAA,
            shares: 100,
        });
    }
    commands.extend([
        Command::OpenMarket,
        Command::OpenMarket,
        sell(BEN, 1, 10, dollars(10)),
        sell(CHEN, 1, 10, dollars(11)),
        buy(ASHA, 1, 15, dollars(11)),
        buy(ASHA, 2, 20, dollars(9)),
        replace(ASHA, 2, 3, 20, dollars(10)),
        cancel(ASHA, 3, 5),
        sell(ASHA, 4, 5, dollars(10)),
        sell(ASHA, 5, 500, dollars(10)),
        replace(CHEN, 1, 2, 0, dollars(11)),
        Command::Refuse {
            account: BEN,
            request: 2,
            reason: 9,
            client_order_id: client(b'q'),
        },
        buy(BEN, 3, 5, dollars(8)),
        sell(CHEN, 3, 5, dollars(12)),
        Command::CloseMarket,
    ]);
    commands
}

#[test]
fn the_fingerprint_of_a_known_day_never_changes() {
    assert_eq!(RULES_VERSION, 1);
    let mut engine = Engine::default();
    let empty = engine.fingerprint();
    let mut time = 0;
    let mut events = Vec::new();
    for command in day() {
        time += 1;
        engine.apply(time, &command, &mut events);
    }
    assert_eq!(
        (empty, engine.fingerprint()),
        (0xd465_7f55_662f_817f, 0x2ae6_a59e_61b3_3362)
    );
}

#[test]
fn the_fingerprint_covers_who_when_and_what_is_waiting() {
    let after = |commands: &[(u64, Command)]| {
        let mut engine = Engine::default();
        let mut events = Vec::new();
        for command in day().into_iter().take(11) {
            engine.apply(1, &command, &mut events);
        }
        for (time, command) in commands {
            engine.apply(*time, command, &mut events);
        }
        engine.fingerprint()
    };
    let order = buy(ASHA, 1, 5, dollars(9));
    let base = after(&[(1, order)]);
    assert_eq!(after(&[(1, order)]), base);
    for other in [
        (2, order),
        (1, buy(BEN, 1, 5, dollars(9))),
        (1, buy(ASHA, 2, 5, dollars(9))),
        (1, buy(ASHA, 1, 6, dollars(9))),
        (1, buy(ASHA, 1, 5, dollars(8))),
    ] {
        assert_ne!(after(&[other]), base, "{other:?}");
    }
}

#[test]
fn events_are_added_to_what_the_caller_already_has() {
    let mut engine = Engine::default();
    let mut events = Vec::new();
    for command in day() {
        engine.apply(1, &command, &mut events);
    }
    let mut one_at_a_time = Engine::default();
    let separate: Vec<_> = day()
        .into_iter()
        .flat_map(|command| run(&mut one_at_a_time, command))
        .collect();
    assert_eq!(events.len(), separate.len());
    assert!(engine.book(1).unwrap().orders(Side::Buy).next().is_none());
}

#[test]
fn the_fingerprint_knows_who_joined() {
    let account = Account(1_000);
    let mut joined = Engine::default();
    run(
        &mut joined,
        Command::Join {
            account,
            amount: dollars(5),
        },
    );
    let mut opened = Engine::default();
    run(&mut opened, Command::OpenAccount { account });
    run(
        &mut opened,
        Command::DepositCash {
            account,
            amount: dollars(5),
        },
    );
    assert_eq!(joined.cash(account), opened.cash(account));
    assert_ne!(joined.fingerprint(), opened.fingerprint());
}
