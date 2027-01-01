mod common;

use std::io::{self, Cursor, Read};
use std::time::Duration;

use common::{FOUR, MILLI, SECOND, add, directory, execute, execute_at, framed, hidden};
use openbell_marketdata::{
    Command, DEPTH, End, ErrorCode, MAX_STEP, MESSAGES_PER_TICK, Outgoing, PENDING_SAMPLES,
    Rejected, Start, TAPE, TakerSide, TradeRow, Update, Viewer,
};

const FOUR_MILLIS: u64 = FOUR / MILLI;

type Tape = Viewer<Box<dyn FnMut() -> io::Result<Cursor<Vec<u8>>>>, Cursor<Vec<u8>>>;

fn play(bytes: Vec<u8>, start: Start) -> Tape {
    Viewer::new(
        Box::new(move || Ok(Cursor::new(bytes.clone()))),
        start,
        Some("2019-07-30".to_owned()),
    )
}

fn drain<O, R>(viewer: &mut Viewer<O, R>) -> Vec<Outgoing>
where
    O: FnMut() -> io::Result<R>,
    R: Read,
{
    std::iter::from_fn(|| viewer.next_message()).collect()
}

fn ready(messages: &[Vec<u8>]) -> Tape {
    let mut viewer = play(framed(messages), Start::FirstOrder);
    viewer.tick(Duration::ZERO);
    drain(&mut viewer);
    viewer
}

fn last_update(messages: Vec<Outgoing>) -> Update {
    messages
        .into_iter()
        .rev()
        .find_map(|message| match message {
            Outgoing::Update(update) => Some(update),
            _ => None,
        })
        .expect("an update")
}

fn run(viewer: &mut Tape, millis: u64) -> Update {
    viewer.tick(Duration::from_millis(millis));
    last_update(drain(viewer))
}

fn select(viewer: &mut Tape, symbol: &str) {
    viewer.handle(Ok(Command::Select {
        symbol: symbol.to_owned(),
    }));
}

fn speed(viewer: &mut Tape, speed: u32) {
    viewer.handle(Ok(Command::Speed { speed }));
}

fn stock_trades(messages: &[Outgoing]) -> Vec<TradeRow> {
    messages
        .iter()
        .find_map(|message| match message {
            Outgoing::Stock { trades, .. } => Some(trades.clone()),
            _ => None,
        })
        .expect("a stock message")
}

fn day() -> Vec<Vec<u8>> {
    vec![
        directory(1, SECOND, "AAPL"),
        directory(2, SECOND, "MSFT"),
        add(1, FOUR, 1, b'B', 100, 1_999_900),
        add(1, FOUR, 2, b'S', 300, 2_000_100),
        add(2, FOUR, 3, b'B', 500, 900_000),
        execute(1, FOUR + 200 * MILLI, 1, 40),
        execute(1, FOUR + 700 * MILLI, 2, 10),
        hidden(1, FOUR + 800 * MILLI, 7, 2_000_000),
        add(1, FOUR + 30 * SECOND, 4, b'B', 100, 1_999_800),
    ]
}

#[test]
fn greets_then_lists_the_stocks_once_it_reaches_the_first_order() {
    let mut viewer = play(framed(&day()), Start::FirstOrder);
    assert_eq!(
        viewer.next_message(),
        Some(Outgoing::Hello {
            date: Some("2019-07-30".to_owned())
        })
    );
    viewer.tick(Duration::ZERO);
    let messages = drain(&mut viewer);

    assert_eq!(
        messages[0],
        Outgoing::Instruments {
            symbols: vec!["AAPL".to_owned(), "MSFT".to_owned()]
        }
    );
    let update = last_update(messages);
    assert_eq!(update.time, FOUR_MILLIS);
    assert!(!update.seeking);
    assert_eq!(update.symbol, None);
    assert!(update.bids.is_empty());
    assert_eq!(update.ended, None);
}

#[test]
fn a_start_time_fast_forwards_and_applies_nothing_later() {
    let mut viewer = play(framed(&day()), Start::At(FOUR + 500 * MILLI));
    viewer.tick(Duration::ZERO);
    drain(&mut viewer);
    select(&mut viewer, "AAPL");
    let messages = drain(&mut viewer);

    assert_eq!(stock_trades(&messages).len(), 1);
    let update = last_update(messages);
    assert_eq!(update.time, FOUR_MILLIS + 500);
    assert_eq!(update.bids, vec![(1_999_900, 60)]);
    assert_eq!(update.asks, vec![(2_000_100, 300)]);
    assert_eq!(update.last, Some(1_999_900));
    assert!(update.samples.is_empty());
}

#[test]
fn a_start_time_past_the_end_ends_at_the_last_message() {
    let mut viewer = play(framed(&day()), Start::At(20 * 3_600 * SECOND));
    viewer.tick(Duration::ZERO);
    let update = last_update(drain(&mut viewer));

    assert_eq!(update.ended, Some(End::Complete));
    assert_eq!(update.time, FOUR_MILLIS + 30_000);
    assert!(!update.seeking);
}

#[test]
fn market_time_moves_at_the_chosen_speed_and_never_by_more_than_one_step() {
    let mut viewer = ready(&day());

    assert_eq!(run(&mut viewer, 16).time, FOUR_MILLIS + 16);
    speed(&mut viewer, 10);
    assert_eq!(run(&mut viewer, 10).time, FOUR_MILLIS + 116);
    speed(&mut viewer, 100);
    assert_eq!(run(&mut viewer, 10).time, FOUR_MILLIS + 1_116);

    viewer.tick(Duration::from_secs(60));
    let update = last_update(drain(&mut viewer));
    assert_eq!(MAX_STEP, Duration::from_millis(100));
    assert_eq!(update.time, FOUR_MILLIS + 11_116);
    assert_eq!(update.speed, 100);
}

#[test]
fn a_message_is_applied_only_when_market_time_reaches_it() {
    let mut viewer = ready(&day());
    select(&mut viewer, "AAPL");

    assert_eq!(run(&mut viewer, 100).bids, vec![(1_999_900, 100)]);
    let update = run(&mut viewer, 100);
    assert_eq!(update.time, FOUR_MILLIS + 200);
    assert_eq!(update.bids, vec![(1_999_900, 60)]);
    assert_eq!(update.last, Some(1_999_900));
    assert_eq!(
        update.trades,
        vec![TradeRow {
            id: 1,
            time: FOUR_MILLIS + 200,
            price: 1_999_900,
            shares: 40,
            taker: Some(TakerSide::Sell),
        }]
    );
    assert!(run(&mut viewer, 100).trades.is_empty());
}

#[test]
fn pausing_freezes_market_time_and_sends_nothing_more() {
    let mut viewer = ready(&day());
    viewer.handle(Ok(Command::Pause { paused: true }));
    let update = last_update(drain(&mut viewer));
    assert!(update.paused);

    viewer.tick(MAX_STEP);
    assert_eq!(viewer.next_message(), None);

    viewer.handle(Ok(Command::Pause { paused: false }));
    let update = run(&mut viewer, 100);
    assert!(!update.paused);
    assert_eq!(update.time, FOUR_MILLIS + 100);
}

#[test]
fn a_sample_is_taken_every_half_second_of_market_time() {
    let mut viewer = ready(&day());
    assert!(run(&mut viewer, 10).samples.is_empty());
    select(&mut viewer, "AAPL");
    speed(&mut viewer, 100);
    let samples = run(&mut viewer, 20).samples;

    assert_eq!(
        samples.iter().map(|s| s.time).collect::<Vec<_>>(),
        vec![
            FOUR_MILLIS + 500,
            FOUR_MILLIS + 1_000,
            FOUR_MILLIS + 1_500,
            FOUR_MILLIS + 2_000
        ]
    );
    assert_eq!(samples[0].bids, vec![(1_999_900, 60)]);
    assert_eq!(samples[0].asks, vec![(2_000_100, 300)]);
    assert_eq!(samples[0].last, Some(1_999_900));
    assert_eq!(
        (samples[0].bought, samples[0].sold, samples[0].hidden),
        (0, 40, 0)
    );
    assert_eq!(samples[1].asks, vec![(2_000_100, 290)]);
    assert_eq!(samples[1].last, Some(2_000_000));
    assert_eq!(
        (samples[1].bought, samples[1].sold, samples[1].hidden),
        (10, 0, 7)
    );
    assert_eq!(
        (samples[2].bought, samples[2].sold, samples[2].hidden),
        (0, 0, 0)
    );
}

#[test]
fn a_sample_does_not_see_what_happens_after_it() {
    let mut viewer = ready(&[
        directory(1, SECOND, "AAPL"),
        add(1, FOUR, 1, b'B', 100, 500),
        add(1, FOUR + 500 * MILLI, 2, b'B', 50, 500),
        add(1, FOUR + 501 * MILLI, 3, b'B', 25, 500),
        add(1, FOUR + 9 * SECOND, 4, b'B', 1, 500),
    ]);
    select(&mut viewer, "AAPL");
    speed(&mut viewer, 100);
    let samples = run(&mut viewer, 10).samples;

    assert_eq!(samples[0].time, FOUR_MILLIS + 500);
    assert_eq!(samples[0].bids, vec![(500, 150)]);
}

#[test]
fn a_viewer_who_is_not_listening_gets_one_newest_update_of_bounded_size() {
    let mut messages = vec![directory(1, SECOND, "AAPL")];
    messages.push(add(1, FOUR, 1, b'B', 1_000, 500));
    for second in 1..=(TAPE as u64 + 30) {
        messages.push(execute(1, FOUR + second * SECOND, 1, 1));
    }
    messages.push(add(1, FOUR + 20_000 * SECOND, 2, b'B', 1, 400));
    let mut viewer = ready(&messages);
    select(&mut viewer, "AAPL");
    drain(&mut viewer);
    speed(&mut viewer, 100);
    for _ in 0..300 {
        viewer.tick(MAX_STEP);
    }
    let outgoing = drain(&mut viewer);

    assert_eq!(outgoing.len(), 1);
    let update = last_update(outgoing);
    assert_eq!(update.time, FOUR_MILLIS + 3_000_000);
    assert_eq!(update.bids, vec![(500, 920)]);
    assert_eq!(update.trades.len(), TAPE);
    assert_eq!(update.trades[0].time, FOUR_MILLIS + 80_000);
    assert_eq!(update.samples.len(), PENDING_SAMPLES);
    assert_eq!(
        update.samples.last().map(|s| s.time),
        Some(FOUR_MILLIS + 2_999_500)
    );
    assert_eq!(
        update.samples[0].time,
        FOUR_MILLIS + 3_000_000 - 500 * PENDING_SAMPLES as u64
    );
}

#[test]
fn a_burst_too_big_for_one_step_slows_the_clock_instead_of_running_ahead() {
    let mut messages = vec![
        directory(1, SECOND, "AAPL"),
        add(1, FOUR, 1, b'B', 1_000_000, 500),
    ];
    let burst = FOUR + 10 * MILLI;
    messages.extend((0..MESSAGES_PER_TICK + 10).map(|_| execute(1, burst, 1, 1)));
    let mut viewer = ready(&messages);

    let update = run(&mut viewer, 100);
    assert_eq!(update.time, FOUR_MILLIS + 10);
    assert_eq!(update.ended, None);
    let update = run(&mut viewer, 100);
    assert_eq!(update.time, FOUR_MILLIS + 10);
    assert_eq!(update.ended, Some(End::Complete));
}

#[test]
fn picking_a_stock_sends_its_recent_trades_and_newest_last_price() {
    let mut viewer = ready(&day());
    speed(&mut viewer, 100);
    run(&mut viewer, 100);
    select(&mut viewer, "AAPL");
    let messages = drain(&mut viewer);

    let trades = stock_trades(&messages);
    assert_eq!(
        trades.iter().map(|t| t.price).collect::<Vec<_>>(),
        vec![2_000_000, 2_000_100, 1_999_900]
    );
    assert_eq!(trades[0].taker, None);
    assert_eq!(trades[1].taker, Some(TakerSide::Buy));
    let update = last_update(messages);
    assert_eq!(update.symbol.as_deref(), Some("AAPL"));
    assert_eq!(update.last, Some(2_000_000));
    assert!(update.trades.is_empty());

    select(&mut viewer, "MSFT");
    let messages = drain(&mut viewer);
    assert!(stock_trades(&messages).is_empty());
    assert_eq!(last_update(messages).last, None);
}

#[test]
fn a_new_pick_drops_what_was_waiting_for_the_old_stock() {
    let mut viewer = ready(&day());
    select(&mut viewer, "AAPL");
    drain(&mut viewer);
    speed(&mut viewer, 100);
    viewer.tick(MAX_STEP);
    select(&mut viewer, "MSFT");
    let update = last_update(drain(&mut viewer));

    assert!(update.trades.is_empty());
    assert!(update.samples.is_empty());
    assert_eq!(update.bids, vec![(900_000, 500)]);
}

#[test]
fn trades_in_another_stock_are_neither_shown_nor_counted() {
    let mut viewer = ready(&[
        directory(1, SECOND, "AAPL"),
        directory(2, SECOND, "MSFT"),
        add(1, FOUR, 1, b'B', 100, 1_999_900),
        add(2, FOUR, 2, b'B', 500, 900_000),
        execute(1, FOUR + 100 * MILLI, 1, 40),
        execute(2, FOUR + 200 * MILLI, 2, 70),
        add(1, FOUR + 30 * SECOND, 3, b'B', 100, 1_999_800),
    ]);
    select(&mut viewer, "AAPL");
    drain(&mut viewer);
    speed(&mut viewer, 10);
    let update = run(&mut viewer, 60);

    let shares: Vec<u32> = update.trades.iter().map(|trade| trade.shares).collect();
    assert_eq!(shares, vec![40]);
    assert_eq!(update.samples[0].sold, 40);
}

#[test]
fn a_new_pick_does_not_inherit_the_old_stocks_volume() {
    let mut viewer = ready(&day());
    select(&mut viewer, "AAPL");
    run(&mut viewer, 100);
    assert_eq!(run(&mut viewer, 100).trades.len(), 1);
    select(&mut viewer, "MSFT");
    speed(&mut viewer, 10);
    let update = run(&mut viewer, 40);

    assert_eq!(update.samples.len(), 1);
    assert_eq!(update.samples[0].sold, 0);
}

#[test]
fn a_start_time_includes_messages_at_exactly_that_time() {
    let mut viewer = play(framed(&day()), Start::At(FOUR + 200 * MILLI));
    viewer.tick(Duration::ZERO);
    drain(&mut viewer);
    select(&mut viewer, "AAPL");
    let messages = drain(&mut viewer);

    assert_eq!(stock_trades(&messages).len(), 1);
    assert_eq!(last_update(messages).bids, vec![(1_999_900, 60)]);
}

#[test]
fn only_visible_printable_and_hidden_executions_count_as_volume() {
    let mut viewer = ready(&[
        directory(1, SECOND, "AAPL"),
        add(1, FOUR, 1, b'B', 100, 500),
        execute_at(1, FOUR + MILLI, 1, 10, 510, b'N'),
        execute_at(1, FOUR + 2 * MILLI, 1, 20, 520, b'Y'),
        add(1, FOUR + 9 * SECOND, 2, b'B', 1, 100),
    ]);
    select(&mut viewer, "AAPL");
    drain(&mut viewer);
    speed(&mut viewer, 10);
    let update = run(&mut viewer, 100);

    assert_eq!(update.trades.len(), 1);
    assert_eq!((update.trades[0].price, update.trades[0].shares), (520, 20));
    assert_eq!(update.samples[0].sold, 20);
    assert_eq!(update.bids, vec![(500, 70)]);
}

#[test]
fn only_the_best_levels_are_sent_best_first() {
    let mut messages = vec![directory(1, SECOND, "AAPL")];
    for level in 0..40 {
        let id = u64::from(level);
        messages.push(add(1, FOUR, id * 2, b'B', 1, 1_000 - level));
        messages.push(add(1, FOUR, id * 2 + 1, b'S', 1, 2_000 + level));
    }
    messages.push(add(1, FOUR + SECOND, 999, b'B', 1, 1));
    let mut viewer = ready(&messages);
    select(&mut viewer, "AAPL");
    let update = run(&mut viewer, 10);

    assert_eq!(update.bids.len(), DEPTH);
    assert_eq!(update.asks.len(), DEPTH);
    assert_eq!(update.bids[0], (1_000, 1));
    assert_eq!(update.asks[0], (2_000, 1));
    assert_eq!(update.bids[DEPTH - 1], (969, 1));
}

#[test]
fn restart_goes_back_to_the_start_and_keeps_the_stock_and_speed() {
    let mut viewer = play(framed(&day()), Start::At(FOUR + 500 * MILLI));
    viewer.tick(Duration::ZERO);
    drain(&mut viewer);
    select(&mut viewer, "AAPL");
    speed(&mut viewer, 100);
    run(&mut viewer, 100);
    viewer.handle(Ok(Command::Pause { paused: true }));
    drain(&mut viewer);

    viewer.handle(Ok(Command::Restart));
    let messages = drain(&mut viewer);
    assert!(stock_trades(&messages).is_empty());
    assert!(last_update(messages).seeking);

    viewer.tick(Duration::ZERO);
    let messages = drain(&mut viewer);
    assert!(
        !messages
            .iter()
            .any(|m| matches!(m, Outgoing::Instruments { .. }))
    );
    assert_eq!(stock_trades(&messages).len(), 1);
    let update = last_update(messages);
    assert_eq!(update.time, FOUR_MILLIS + 500);
    assert_eq!((update.paused, update.speed), (false, 100));
    assert_eq!(update.symbol.as_deref(), Some("AAPL"));
    assert_eq!(update.bids, vec![(1_999_900, 60)]);
    assert_eq!(update.faults, 0);
}

#[test]
fn a_finished_file_says_so_and_can_be_played_again() {
    let mut viewer = ready(&day());
    select(&mut viewer, "AAPL");
    speed(&mut viewer, 100);
    for _ in 0..4 {
        viewer.tick(MAX_STEP);
    }
    let update = last_update(drain(&mut viewer));

    assert_eq!(update.ended, Some(End::Complete));
    assert_eq!(update.time, FOUR_MILLIS + 30_000);
    assert_eq!(
        update.samples.last().map(|s| s.time),
        Some(FOUR_MILLIS + 30_000)
    );
    viewer.tick(MAX_STEP);
    assert_eq!(viewer.next_message(), None);

    viewer.handle(Ok(Command::Restart));
    viewer.tick(Duration::ZERO);
    let update = last_update(drain(&mut viewer));
    assert_eq!(update.ended, None);
    assert_eq!(update.time, FOUR_MILLIS);
}

#[test]
fn a_cut_off_file_is_reported_as_cut_off() {
    let mut bytes = framed(&day());
    bytes.truncate(bytes.len() - 3);
    let mut viewer = play(bytes, Start::At(20 * 3_600 * SECOND));
    viewer.tick(Duration::ZERO);

    assert_eq!(last_update(drain(&mut viewer)).ended, Some(End::CutOff));
}

struct Broken;

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::InvalidData))
    }
}

#[test]
fn a_file_that_cannot_be_read_or_opened_is_reported_as_failed() {
    let mut viewer = Viewer::new(|| Ok(Broken), Start::FirstOrder, None);
    viewer.tick(Duration::ZERO);
    assert_eq!(last_update(drain(&mut viewer)).ended, Some(End::Failed));

    let mut viewer = Viewer::new(
        || Err::<Broken, _>(io::Error::from(io::ErrorKind::NotFound)),
        Start::FirstOrder,
        None,
    );
    viewer.tick(Duration::ZERO);
    assert_eq!(last_update(drain(&mut viewer)).ended, Some(End::Failed));
}

#[test]
fn messages_that_cannot_be_read_or_do_not_fit_are_counted() {
    let mut viewer = ready(&[
        vec![b'z'; 12],
        add(1, FOUR, 1, b'B', 100, 500),
        execute(1, FOUR, 9, 1),
    ]);
    assert_eq!(run(&mut viewer, 10).faults, 2);
}

#[test]
fn a_stock_listed_during_the_day_is_added_to_the_list() {
    let mut viewer = ready(&[
        directory(1, SECOND, "AAPL"),
        add(1, FOUR, 1, b'B', 100, 500),
        directory(2, FOUR + 50 * MILLI, "NEWCO"),
        add(1, FOUR + SECOND, 2, b'B', 1, 1),
    ]);
    viewer.tick(MAX_STEP);
    viewer.tick(Duration::ZERO);

    assert_eq!(
        viewer.next_message(),
        Some(Outgoing::Instruments {
            symbols: vec!["AAPL".to_owned(), "NEWCO".to_owned()]
        })
    );
}

#[test]
fn mistakes_are_answered_with_an_error_and_change_nothing() {
    let mut viewer = ready(&day());
    select(&mut viewer, "NOPE");
    speed(&mut viewer, 7);
    viewer.handle(Err(Rejected("send text, not binary")));
    let codes: Vec<_> = drain(&mut viewer)
        .into_iter()
        .filter_map(|message| match message {
            Outgoing::Error { code, .. } => Some(code),
            _ => None,
        })
        .collect();
    assert_eq!(
        codes,
        vec![
            ErrorCode::UnknownSymbol,
            ErrorCode::BadMessage,
            ErrorCode::BadMessage
        ]
    );
    let update = run(&mut viewer, 10);
    assert_eq!((update.speed, update.symbol), (1, None));

    for _ in 0..100 {
        speed(&mut viewer, 7);
    }
    assert_eq!(drain(&mut viewer).len(), 8);
}
