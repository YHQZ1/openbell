use openbell_engine::{Account, Command, TimeInForce};
use openbell_protocol::itch::{Side, Symbol};
use proptest::prelude::*;

use crate::common::{AAA, BBB, cents, client, dollars};
use crate::reference::Reference;

const CCC: Symbol = Symbol(*b"CCC     ");
const NEVER_ADDED: Symbol = Symbol(*b"ZZZ     ");

#[derive(Clone, Copy, Debug)]
pub(crate) enum Number {
    Next,
    Skip(u32),
    Used(u32),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Target {
    Waiting(usize),
    Any(u32),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Step {
    Enter {
        account: Account,
        number: Number,
        side: Side,
        shares: u32,
        symbol: Symbol,
        price: u64,
        time_in_force: TimeInForce,
    },
    Replace {
        account: Account,
        target: Target,
        number: Number,
        shares: u32,
        price: u64,
        time_in_force: TimeInForce,
    },
    Cancel {
        account: Account,
        target: Target,
        shares: u32,
    },
    Refuse {
        account: Account,
        number: Number,
        reason: u16,
    },
    Setup(Command),
}

impl Step {
    pub(crate) fn command(self, reference: &Reference) -> Command {
        match self {
            Self::Enter {
                account,
                number,
                side,
                shares,
                symbol,
                price,
                time_in_force,
            } => {
                let request = resolve(number, reference.last_request(account));
                Command::Enter {
                    account,
                    request,
                    side,
                    shares,
                    symbol,
                    price,
                    time_in_force,
                    client_order_id: client(request as u8),
                }
            }
            Self::Replace {
                account,
                target,
                number,
                shares,
                price,
                time_in_force,
            } => {
                let request = resolve(number, reference.last_request(account));
                Command::Replace {
                    account,
                    original: find(target, account, reference),
                    request,
                    shares,
                    price,
                    time_in_force,
                    client_order_id: client(request as u8),
                }
            }
            Self::Cancel {
                account,
                target,
                shares,
            } => Command::Cancel {
                account,
                request: find(target, account, reference),
                shares,
            },
            Self::Refuse {
                account,
                number,
                reason,
            } => Command::Refuse {
                account,
                request: resolve(number, reference.last_request(account)),
                reason,
                client_order_id: client(b'x'),
            },
            Self::Setup(command) => command,
        }
    }
}

fn resolve(number: Number, last: u32) -> u32 {
    match number {
        Number::Next => last + 1,
        Number::Skip(by) => last + by,
        Number::Used(back) => last.saturating_sub(back),
    }
}

fn find(target: Target, account: Account, reference: &Reference) -> u32 {
    let waiting: Vec<u32> = reference
        .waiting
        .iter()
        .filter(|order| order.account == account)
        .map(|order| order.request)
        .collect();
    match target {
        Target::Waiting(at) if !waiting.is_empty() => waiting[at % waiting.len()],
        Target::Waiting(_) => 1,
        Target::Any(request) => request,
    }
}

fn account() -> impl Strategy<Value = Account> {
    prop_oneof![
        30 => Just(1),
        30 => Just(2),
        30 => Just(3),
        4 => Just(4),
        12 => Just(5),
        12 => Just(6),
        1 => Just(9),
    ]
    .prop_map(Account)
}

fn symbol() -> impl Strategy<Value = Symbol> {
    prop_oneof![
        60 => Just(AAA),
        30 => Just(BBB),
        3 => Just(CCC),
        1 => Just(NEVER_ADDED),
    ]
}

fn number() -> impl Strategy<Value = Number> {
    prop_oneof![
        16 => Just(Number::Next),
        2 => (2..5u32).prop_map(Number::Skip),
        3 => (0..4u32).prop_map(Number::Used),
    ]
}

fn side() -> impl Strategy<Value = Side> {
    prop_oneof![Just(Side::Buy), Just(Side::Sell)]
}

fn time_in_force() -> impl Strategy<Value = TimeInForce> {
    prop_oneof![
        4 => Just(TimeInForce::Day),
        1 => Just(TimeInForce::ImmediateOrCancel),
    ]
}

fn shares() -> impl Strategy<Value = u32> {
    prop_oneof![
        60 => 1..12u32,
        6 => 12..60u32,
        1 => Just(0),
        1 => Just(999_999),
        1 => Just(1_000_000),
        1 => Just(u32::MAX),
    ]
}

fn price() -> impl Strategy<Value = u64> {
    prop_oneof![
        60 => (0..7u64).prop_map(|step| dollars(100) - cents(3) + cents(step)),
        1 => Just(0),
        1 => Just(dollars(100) + 1),
        1 => Just(9_999),
        1 => Just(dollars(1)),
        1 => Just(1_999_999_900),
        1 => Just(2_000_000_000),
        1 => Just((1 << 32) + dollars(100)),
        1 => Just(u64::MAX),
    ]
}

fn target() -> impl Strategy<Value = Target> {
    prop_oneof![
        8 => (0..8usize).prop_map(Target::Waiting),
        1 => (0..30u32).prop_map(Target::Any),
    ]
}

fn cash_amount() -> impl Strategy<Value = u64> {
    prop_oneof![
        20 => (0..3_000u64).prop_map(dollars),
        1 => Just(u64::MAX),
        1 => Just(u64::MAX - dollars(5_000)),
    ]
}

fn share_amount() -> impl Strategy<Value = u64> {
    prop_oneof![
        20 => 0..40u64,
        1 => Just(u64::MAX),
        1 => Just(u64::MAX - 60),
    ]
}

fn setup() -> impl Strategy<Value = Command> {
    prop_oneof![
        20 => (account(), cash_amount())
            .prop_map(|(account, amount)| Command::DepositCash { account, amount }),
        20 => (account(), symbol(), share_amount()).prop_map(|(account, symbol, shares)| {
            Command::DepositShares {
                account,
                symbol,
                shares,
            }
        }),
        4 => account().prop_map(|account| Command::OpenAccount { account }),
        12 => (account(), cash_amount())
            .prop_map(|(account, amount)| Command::Join { account, amount }),
        4 => symbol()
            .prop_filter("never added", |&symbol| symbol != NEVER_ADDED)
            .prop_map(|symbol| Command::AddStock { symbol }),
        2 => Just(Command::OpenMarket),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        500 => (account(), number(), side(), shares(), symbol(), price(), time_in_force())
            .prop_map(|(account, number, side, shares, symbol, price, time_in_force)| {
                Step::Enter {
                    account,
                    number,
                    side,
                    shares,
                    symbol,
                    price,
                    time_in_force,
                }
            }),
        200 => (account(), target(), number(), shares(), price(), time_in_force()).prop_map(
            |(account, target, number, shares, price, time_in_force)| Step::Replace {
                account,
                target,
                number,
                shares,
                price,
                time_in_force,
            }
        ),
        150 => (account(), target(), prop_oneof![8 => 0..20u32, 1 => Just(u32::MAX)]).prop_map(
            |(account, target, shares)| Step::Cancel {
                account,
                target,
                shares,
            }
        ),
        30 => (account(), number(), any::<u16>()).prop_map(|(account, number, reason)| {
            Step::Refuse {
                account,
                number,
                reason,
            }
        }),
        100 => setup().prop_map(Step::Setup),
        1 => Just(Step::Setup(Command::CloseMarket)),
    ]
}

fn opening() -> Vec<Step> {
    let mut commands = vec![
        Command::AddStock { symbol: AAA },
        Command::AddStock { symbol: BBB },
    ];
    for account in [1, 2, 3].map(Account) {
        commands.push(Command::OpenAccount { account });
        commands.push(Command::DepositCash {
            account,
            amount: dollars(2_500),
        });
        for symbol in [AAA, BBB] {
            commands.push(Command::DepositShares {
                account,
                symbol,
                shares: 25,
            });
        }
    }
    commands.push(Command::OpenMarket);
    commands.into_iter().map(Step::Setup).collect()
}

pub(crate) fn steps() -> impl Strategy<Value = Vec<Step>> {
    (
        prop::collection::vec(step(), 0..250),
        any::<bool>(),
        prop::collection::vec(step(), 0..10),
    )
        .prop_map(|(day, close, after)| {
            let mut steps = opening();
            steps.extend(day);
            if close {
                steps.push(Step::Setup(Command::CloseMarket));
                steps.extend(after);
            }
            steps
        })
}
