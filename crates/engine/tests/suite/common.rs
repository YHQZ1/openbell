use openbell_engine::{Account, ClientOrderId, Command, Engine, Event, TimeInForce};
use openbell_protocol::itch::{Side, Symbol};

pub(crate) const AAA: Symbol = Symbol(*b"AAA     ");
pub(crate) const BBB: Symbol = Symbol(*b"BBB     ");
pub(crate) const ASHA: Account = Account(1);
pub(crate) const BEN: Account = Account(2);
pub(crate) const CHEN: Account = Account(3);

pub(crate) const fn dollars(amount: u64) -> u64 {
    amount * 10_000
}

pub(crate) const fn cents(amount: u64) -> u64 {
    amount * 100
}

pub(crate) fn client(tag: u8) -> ClientOrderId {
    ClientOrderId([tag; 14])
}

pub(crate) fn run(engine: &mut Engine, command: Command) -> Vec<Event> {
    let mut events = Vec::new();
    engine.apply(7, &command, &mut events);
    events
}

pub(crate) fn market() -> Engine {
    let mut engine = Engine::default();
    run(&mut engine, Command::AddStock { symbol: AAA });
    for account in [ASHA, BEN, CHEN] {
        run(&mut engine, Command::OpenAccount { account });
        run(
            &mut engine,
            Command::DepositCash {
                account,
                amount: dollars(10_000),
            },
        );
        run(
            &mut engine,
            Command::DepositShares {
                account,
                symbol: AAA,
                shares: 100,
            },
        );
    }
    run(&mut engine, Command::OpenMarket);
    engine
}

pub(crate) fn enter(
    account: Account,
    request: u32,
    side: Side,
    shares: u32,
    price: u64,
) -> Command {
    Command::Enter {
        account,
        request,
        side,
        shares,
        symbol: AAA,
        price,
        time_in_force: TimeInForce::Day,
        client_order_id: client(b'a'),
    }
}

pub(crate) fn buy(account: Account, request: u32, shares: u32, price: u64) -> Command {
    enter(account, request, Side::Buy, shares, price)
}

pub(crate) fn sell(account: Account, request: u32, shares: u32, price: u64) -> Command {
    enter(account, request, Side::Sell, shares, price)
}

pub(crate) fn replace(
    account: Account,
    original: u32,
    request: u32,
    shares: u32,
    price: u64,
) -> Command {
    Command::Replace {
        account,
        original,
        request,
        shares,
        price,
        time_in_force: TimeInForce::Day,
        client_order_id: client(b'r'),
    }
}

pub(crate) fn cancel(account: Account, request: u32, shares: u32) -> Command {
    Command::Cancel {
        account,
        request,
        shares,
    }
}
