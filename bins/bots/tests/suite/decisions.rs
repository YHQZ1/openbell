use openbell_bots::{Health, Maker, Quote, Rng, Taker, Team, View, password, symbol};
use openbell_protocol::itch::{Body, Message, Price, Side};
use openbell_protocol::ouch::{EnterOrder, Inbound, TimeInForce};

use crate::support::{accepted, config, plan, portfolio, stock};

const REFERENCE: u64 = 420_000;
const CENT: u64 = 100;

fn message(body: Body) -> Message {
    Message {
        locate: 1,
        tracking: 0,
        timestamp: 0,
        body,
    }
}

fn add(order: u64, side: Side, price: u64) -> Message {
    message(Body::AddOrder {
        order,
        side,
        shares: 100,
        symbol: stock(),
        price: Price(u32::try_from(price).unwrap()),
        firm: None,
    })
}

fn view(bid: Option<u64>, ask: Option<u64>) -> View {
    let mut view = View::default();
    view.apply(&message(Body::StockDirectory {
        symbol: stock(),
        round_lot: 100,
    }));
    if let Some(bid) = bid {
        view.apply(&add(1, Side::Buy, bid));
    }
    if let Some(ask) = ask {
        view.apply(&add(2, Side::Sell, ask));
    }
    view
}

fn entries(requests: &[Inbound]) -> Vec<EnterOrder> {
    requests
        .iter()
        .filter_map(|request| match request {
            Inbound::Enter(order) => Some(*order),
            _ => None,
        })
        .collect()
}

fn first_quotes(maker: &mut Maker, held: &mut openbell_bots::Portfolio) -> Vec<EnterOrder> {
    let view = view(None, None);
    loop {
        let requests = maker.step(&view, held);
        if !requests.is_empty() {
            return entries(&requests);
        }
    }
}

fn middle(orders: &[EnterOrder]) -> u64 {
    let best = |side| {
        orders
            .iter()
            .filter(move |order| order.side == side)
            .map(|order| order.price)
    };
    (best(Side::Buy).max().unwrap() + best(Side::Sell).min().unwrap()) / 2
}

fn maker(usual: u64) -> Maker {
    Maker::new(3, [(stock(), REFERENCE, usual)])
}

#[test]
fn a_maker_quotes_several_levels_on_both_sides_without_crossing_itself() {
    let mut held = portfolio(u64::MAX / 2, 20_000);
    let orders = first_quotes(&mut maker(20_000), &mut held);
    let prices = |side| -> Vec<u64> {
        orders
            .iter()
            .filter(|order| order.side == side)
            .map(|order| order.price)
            .collect()
    };
    let (bids, asks) = (prices(Side::Buy), prices(Side::Sell));
    assert_eq!((bids.len(), asks.len()), (5, 5));
    assert!(bids.is_sorted_by(|a, b| a > b), "{bids:?}");
    assert!(asks.is_sorted_by(|a, b| a < b), "{asks:?}");
    assert_eq!(asks[0] - bids[0], 4 * CENT);
    assert!(orders.iter().all(|order| {
        order.price % CENT == 0 && order.time_in_force == TimeInForce::Day && order.quantity > 0
    }));
}

#[test]
fn a_maker_leans_its_prices_to_work_off_what_it_has_piled_up() {
    let quotes = |held_shares| {
        let mut held = portfolio(u64::MAX / 2, held_shares);
        middle(&first_quotes(&mut maker(20_000), &mut held))
    };
    let level = quotes(20_000);
    assert_eq!(quotes(25_000), level - 10 * CENT);
    assert_eq!(quotes(15_000), level + 10 * CENT);
    assert_eq!(quotes(90_000), level - 20 * CENT);
    assert_eq!(quotes(5_000), level + 20 * CENT);
}

#[test]
fn a_maker_leaves_good_quotes_alone_and_moves_them_when_the_price_moves() {
    let mut held = portfolio(u64::MAX / 2, 20_000);
    let mut maker = maker(20_000);
    for order in first_quotes(&mut maker, &mut held) {
        held.hear(&accepted(
            order.user_ref,
            order.side,
            order.quantity,
            order.price,
        ))
        .unwrap();
    }
    let quiet = view(None, None);
    let mut moved = 0;
    for _ in 0..200 {
        for request in maker.step(&quiet, &mut held) {
            assert!(matches!(request, Inbound::Replace(_)), "{request:?}");
            moved += 1;
        }
    }
    assert!((1..=10).contains(&moved), "{moved} replacements");
}

#[test]
fn a_maker_takes_back_the_orders_it_no_longer_wants() {
    let mut held = portfolio(u64::MAX / 2, 20_000);
    for request in 1..=12 {
        let price = REFERENCE - u64::from(request) * 1_000;
        held.hear(&accepted(request, Side::Buy, 500, price))
            .unwrap();
    }
    let mut maker = maker(20_000);
    let quiet = view(None, None);
    let cancelled = (0..100)
        .map(|_| {
            maker
                .step(&quiet, &mut held)
                .iter()
                .filter(|request| matches!(request, Inbound::Cancel(_)))
                .count()
        })
        .find(|&cancels| cancels > 0);
    assert_eq!(cancelled, Some(7));
    assert_eq!(held.working(stock(), Side::Buy).len(), 5);
}

#[test]
fn bots_of_one_kind_do_not_decide_alike() {
    let plan = plan();
    let mut team = Team::new(&plan, &config(&plan)).unwrap();
    let quiet = View::default();
    let mut orders = |member: usize| -> Vec<(u32, u64)> {
        (0..20)
            .flat_map(|_| team.members[member].bot.step(&quiet))
            .filter_map(|request| match request {
                Inbound::Enter(order) => Some((order.quantity, order.price)),
                _ => None,
            })
            .collect()
    };
    assert_ne!(orders(0), orders(1));
}

#[test]
fn a_maker_follows_trades_but_never_past_a_tenth_from_where_it_started() {
    for (trade, settles_near) in [
        (REFERENCE * 3, REFERENCE * 110 / 100),
        (CENT, REFERENCE * 90 / 100),
        (REFERENCE * 104 / 100, REFERENCE * 104 / 100),
    ] {
        let mut view = view(Some(trade), None);
        view.apply(&message(Body::OrderExecuted {
            order: 1,
            shares: 10,
            match_number: 1,
            price: None,
            printable: true,
        }));
        let mut maker = maker(20_000);
        let mut latest = 0;
        for _ in 0..600 {
            let mut held = portfolio(u64::MAX / 2, 20_000);
            let orders = entries(&maker.step(&view, &mut held));
            if !orders.is_empty() {
                latest = middle(&orders);
            }
        }
        assert!(
            latest.abs_diff(settles_near) <= 12 * CENT,
            "{latest} not {settles_near}"
        );
        assert!((REFERENCE * 90 / 100..=REFERENCE * 110 / 100).contains(&latest));
    }
}

#[test]
fn a_taker_only_takes_what_is_on_offer() {
    let mut taker = Taker::new(1, [(stock(), 10_000)]);
    let mut held = portfolio(u64::MAX / 2, 10_000);
    let empty = view(None, None);
    assert!((0..500).all(|_| taker.step(&empty, &mut held).is_empty()));

    let quoted = view(Some(419_900), Some(420_100));
    let mut orders = Vec::new();
    for _ in 0..2_000 {
        orders.extend(entries(&taker.step(&quoted, &mut held)));
        held = portfolio(u64::MAX / 2, 10_000);
    }
    assert!(orders.len() > 50);
    for order in &orders {
        assert_eq!(order.time_in_force, TimeInForce::Ioc);
        match order.side {
            Side::Buy => assert!((420_100..=420_400).contains(&order.price)),
            Side::Sell => assert!((419_600..=419_900).contains(&order.price)),
        }
    }
    let sizes: Vec<u32> = orders.iter().map(|order| order.quantity).collect();
    assert!(sizes.iter().any(|&size| size >= 500));
    assert!(sizes.iter().any(|&size| size < 100));
}

#[test]
fn a_taker_buys_more_when_short_and_sells_more_when_long() {
    let quoted = view(Some(419_900), Some(420_100));
    let buys = |shares| {
        let mut taker = Taker::new(1, [(stock(), 10_000)]);
        let mut buys = 0_u32;
        let mut all = 0_u32;
        for _ in 0..20_000 {
            let mut held = portfolio(u64::MAX / 2, shares);
            for order in entries(&taker.step(&quoted, &mut held)) {
                all += 1;
                buys += u32::from(order.side == Side::Buy);
            }
        }
        buys * 100 / all
    };
    assert!((85..=95).contains(&buys(1_000)));
    assert!((45..=55).contains(&buys(10_000)));
    assert!((5..=15).contains(&buys(30_000)));
}

#[test]
fn a_taker_waits_for_an_answer_before_ordering_the_same_stock_again() {
    let mut taker = Taker::new(1, [(stock(), 10_000)]);
    let mut held = portfolio(u64::MAX / 2, 10_000);
    let quoted = view(Some(419_900), Some(420_100));
    let sent: usize = (0..500).map(|_| taker.step(&quoted, &mut held).len()).sum();
    assert_eq!(sent, 1);
}

#[test]
fn the_view_follows_the_feed() {
    let mut view = view(Some(419_900), Some(420_100));
    assert_eq!(
        view.quote(stock()),
        Quote {
            bid: Some(419_900),
            ask: Some(420_100),
            last: None,
            bid_levels: 1,
            ask_levels: 1,
        }
    );
    view.apply(&message(Body::OrderExecuted {
        order: 2,
        shares: 100,
        match_number: 1,
        price: None,
        printable: true,
    }));
    let quote = view.quote(stock());
    assert_eq!((quote.ask, quote.last), (None, Some(420_100)));
    assert_eq!((view.trades(), view.refused()), (1, 0));
    assert_eq!(view.quote(symbol("NIMBOWL").unwrap()), Quote::default());
}

#[test]
fn health_counts_how_long_a_book_lacked_a_side_once_it_has_had_both() {
    let two_sided = Quote {
        bid: Some(100),
        ask: Some(400),
        last: Some(300),
        bid_levels: 3,
        ask_levels: 2,
    };
    let one_sided = Quote {
        ask: None,
        last: Some(200),
        ..two_sided
    };
    let mut health = Health::default();
    for quote in [
        one_sided, two_sided, one_sided, one_sided, two_sided, one_sided,
    ] {
        health.sample(stock(), quote);
    }
    let seen = health.stocks[&stock()];
    assert_eq!(seen.samples, 5);
    assert_eq!(seen.not_two_sided, 3);
    assert_eq!(seen.longest_not_two_sided, 2);
    assert_eq!(seen.widest_spread, 300);
    assert_eq!(
        (seen.lowest_last, seen.highest_last),
        (Some(200), Some(300))
    );
    assert_eq!(seen.fewest_levels, Some(2));

    health.holding("mm1", 50, [7, 9].into_iter());
    health.holding("mm1", 60, [3, 4].into_iter());
    let held = health.bots["mm1"];
    assert_eq!(
        (held.lowest_cash, held.lowest_shares, held.highest_shares),
        (50, 3, 9)
    );
}

#[test]
fn passwords_are_made_at_run_time_and_fit_a_login() {
    let one = password().unwrap();
    assert_eq!(one.len(), 10);
    assert!(one.bytes().all(|byte| byte.is_ascii_alphanumeric()));
    assert_ne!(one, password().unwrap());
}

#[test]
fn the_ready_market_has_five_stocks_and_both_kinds_of_bot() {
    let plan = plan();
    assert_eq!(plan.stocks.len(), 5);
    let config = config(&plan);
    let team = Team::new(&plan, &config).unwrap();
    assert_eq!(team.members.len(), 7);
    assert_eq!(team.symbols.len(), 5);
    assert!(
        config
            .accounts
            .iter()
            .all(|account| account.username.len() <= 6)
    );

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("exchange.json");
    config.write_new(&path).unwrap();
    assert!(config.write_new(&path).is_err());
    let read: openbell_bots::ExchangeConfig = openbell_bots::load(&path).unwrap();
    assert_eq!(read.accounts[0].password, config.accounts[0].password);
}

#[test]
fn a_bot_without_an_account_and_a_bad_symbol_are_refused() {
    let plan = plan();
    let mut config = config(&plan);
    config.accounts.remove(2);
    let error = Team::new(&plan, &config).err().unwrap().to_string();
    assert!(error.contains("mm3"), "{error}");
    assert!(symbol("").is_err());
    assert!(symbol("TOOLONGNAME").is_err());
}

#[test]
fn the_same_seed_gives_the_same_numbers() {
    let numbers = |seed| {
        let mut rng = Rng::new(seed);
        (0..50).map(|_| rng.between(-3, 3)).collect::<Vec<_>>()
    };
    assert_eq!(numbers(1), numbers(1));
    assert_ne!(numbers(1), numbers(2));
    assert!(numbers(1).iter().all(|number| (-3..=3).contains(number)));
    assert!((-3..=3).all(|wanted| numbers(1).contains(&wanted)));
}
