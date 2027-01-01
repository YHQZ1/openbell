#[expect(dead_code, reason = "shared with the file tests, which use all of it")]
mod common;

use std::time::Duration;

use common::{FOUR, MILLI, SECOND, add, directory, execute, hidden};
use openbell_marketdata::{
    Board, Command, ErrorCode, FeedState, KEPT_SAMPLES, Outgoing, Rejected, Sample, TAPE,
    TakerSide, Update, Watcher,
};

const FOUR_MILLIS: u64 = FOUR / MILLI;
const SESSION: &[u8] = b"OB20270102";

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

fn setup() -> Vec<Vec<u8>> {
    vec![
        directory(1, FOUR, "AAPL"),
        directory(2, FOUR, "MSFT"),
        add(1, FOUR, 1, b'B', 1_000_000, 1_999_900),
        add(1, FOUR, 2, b'S', 300, 2_000_100),
    ]
}

fn live() -> Board {
    let mut board = Board::default();
    board.joined(SESSION, setup().len() as u64, ms(0));
    for message in setup() {
        board.message(&message, ms(0));
    }
    board
}

fn hear(board: &mut Board, at: u64, message: Vec<u8>) {
    board.message(&message, ms(at));
}

fn select(watcher: &mut Watcher, board: &Board, symbol: &str) {
    let command = Command::Select {
        symbol: symbol.to_owned(),
    };
    watcher.handle(Ok(command), board);
}

fn watching(board: &mut Board, symbol: &str, at: u64) -> Watcher {
    let mut watcher = Watcher::default();
    watcher.messages(board, ms(at));
    select(&mut watcher, board, symbol);
    watcher.messages(board, ms(at));
    watcher
}

fn update(messages: &[Outgoing]) -> &Update {
    messages
        .iter()
        .find_map(|message| match message {
            Outgoing::Update(update) => Some(update),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no update in {messages:?}"))
}

fn feed_state(messages: &[Outgoing]) -> Option<FeedState> {
    messages.iter().find_map(|message| match message {
        Outgoing::Feed { state, .. } => Some(*state),
        _ => None,
    })
}

fn instruments(messages: &[Outgoing]) -> Option<&[String]> {
    messages.iter().find_map(|message| match message {
        Outgoing::Instruments { symbols } => Some(symbols.as_slice()),
        _ => None,
    })
}

fn trade_times(messages: &[Outgoing]) -> Vec<u64> {
    let trades = messages.iter().find_map(|message| match message {
        Outgoing::Stock { trades, .. } => Some(trades),
        _ => None,
    });
    trades.unwrap().iter().map(|trade| trade.time).collect()
}

fn times(samples: &[Sample]) -> Vec<u64> {
    samples
        .iter()
        .map(|sample| sample.time - FOUR_MILLIS)
        .collect()
}

#[test]
fn before_the_exchange_answers_a_viewer_hears_only_that() {
    let mut board = Board::default();
    let mut watcher = Watcher::default();
    let first = watcher.messages(&mut board, ms(0));
    assert_eq!(
        first,
        [
            Outgoing::Hello { date: None },
            Outgoing::Feed {
                state: FeedState::Connecting,
                date: None,
                reason: None
            },
        ]
    );
    assert_eq!(watcher.messages(&mut board, ms(5_000)), []);
}

#[test]
fn stocks_are_listed_only_once_caught_up() {
    let mut board = Board::default();
    let mut watcher = Watcher::default();
    board.joined(SESSION, 4, ms(0));
    for (number, message) in setup().into_iter().enumerate() {
        let messages = watcher.messages(&mut board, ms(0));
        assert_eq!(instruments(&messages), None, "after {number}");
        if number == 0 {
            assert_eq!(feed_state(&messages), Some(FeedState::CatchingUp));
            assert!(update(&messages).seeking);
            assert!(matches!(
                &messages[0],
                Outgoing::Hello { date: Some(date) } if date == "2027-01-02"
            ));
        }
        board.message(&message, ms(0));
    }
    let messages = watcher.messages(&mut board, ms(0));
    assert_eq!(feed_state(&messages), Some(FeedState::Live));
    assert_eq!(instruments(&messages).unwrap(), ["AAPL", "MSFT"]);
    let shown = update(&messages);
    assert!(!shown.seeking);
    assert!(!shown.paused);
    assert_eq!(
        (shown.speed, shown.ended, shown.symbol.as_deref()),
        (1, None, None)
    );
}

#[test]
fn a_viewer_who_joins_late_gets_the_book_and_the_newest_trades() {
    let mut board = live();
    for number in 1..=60 {
        hear(&mut board, number, execute(1, FOUR + number * MILLI, 1, 10));
    }
    let mut watcher = Watcher::default();
    watcher.messages(&mut board, ms(100));
    select(&mut watcher, &board, "AAPL");
    let messages = watcher.messages(&mut board, ms(100));

    let expected: Vec<u64> = (11..=60).rev().map(|number| FOUR_MILLIS + number).collect();
    assert_eq!(trade_times(&messages), expected);
    assert_eq!(expected.len(), TAPE);
    let shown = update(&messages);
    assert_eq!(shown.bids, [(1_999_900, 999_400)]);
    assert_eq!(shown.asks, [(2_000_100, 300)]);
    assert_eq!(shown.last, Some(1_999_900));
    assert_eq!(shown.trades, []);
    assert_eq!(shown.samples, []);
}

#[test]
fn each_trade_and_each_change_is_sent_once() {
    let mut board = live();
    hear(&mut board, 1, execute(1, FOUR + MILLI, 1, 5));
    let mut watcher = watching(&mut board, "AAPL", 2);
    assert_eq!(watcher.messages(&mut board, ms(3)), []);

    hear(&mut board, 4, execute(1, FOUR + 4 * MILLI, 2, 7));
    hear(&mut board, 5, hidden(1, FOUR + 5 * MILLI, 3, 2_000_000));
    let messages = watcher.messages(&mut board, ms(6));
    let shown = update(&messages);
    let trades: Vec<_> = shown
        .trades
        .iter()
        .map(|trade| (trade.shares, trade.taker))
        .collect();
    assert_eq!(trades, [(3, None), (7, Some(TakerSide::Buy))]);
    assert_eq!(shown.asks, [(2_000_100, 293)]);
    assert_eq!(watcher.messages(&mut board, ms(7)), []);

    hear(&mut board, 8, execute(1, FOUR + 8 * MILLI, 2, 9));
    let messages = watcher.messages(&mut board, ms(9));
    let shares: Vec<_> = update(&messages).trades.iter().map(|t| t.shares).collect();
    assert_eq!(shares, [9]);
}

#[test]
fn a_change_to_another_stock_is_not_sent() {
    let mut board = live();
    let mut watcher = watching(&mut board, "MSFT", 0);
    hear(&mut board, 1, execute(1, FOUR + MILLI, 1, 5));
    assert_eq!(watcher.messages(&mut board, ms(2)), []);
    let mut other = watching(&mut board, "AAPL", 2);
    assert_eq!(other.messages(&mut board, ms(3)), []);
}

#[test]
fn the_book_is_sampled_every_half_second_before_later_messages_apply() {
    let mut board = live();
    let mut watcher = watching(&mut board, "AAPL", 0);
    hear(&mut board, 200, execute(1, FOUR + 200 * MILLI, 1, 40));
    hear(&mut board, 300, execute(1, FOUR + 300 * MILLI, 2, 30));
    hear(
        &mut board,
        400,
        hidden(1, FOUR + 400 * MILLI, 20, 2_000_000),
    );
    hear(&mut board, 700, execute(1, FOUR + 700 * MILLI, 2, 100));
    let messages = watcher.messages(&mut board, ms(700));
    let samples = &update(&messages).samples;

    assert_eq!(times(samples), [500]);
    let first = &samples[0];
    assert_eq!(first.asks, [(2_000_100, 270)]);
    assert_eq!((first.bought, first.sold, first.hidden), (30, 40, 20));
    assert_eq!(first.last, Some(2_000_000));

    let messages = watcher.messages(&mut board, ms(1_700));
    let samples = &update(&messages).samples;
    assert_eq!(times(samples), [1_000, 1_500]);
    assert_eq!(samples[0].bought, 100);
    assert_eq!(samples[1].bought, 0);
    assert_eq!(samples[1].asks, [(2_000_100, 170)]);
}

#[test]
fn market_time_moves_between_messages_and_follows_a_later_one() {
    let mut board = live();
    let mut watcher = watching(&mut board, "AAPL", 0);
    let messages = watcher.messages(&mut board, ms(2_250));
    assert_eq!(update(&messages).time, FOUR_MILLIS + 2_250);

    hear(&mut board, 2_300, execute(1, FOUR + 9 * SECOND, 1, 1));
    let messages = watcher.messages(&mut board, ms(2_400));
    assert_eq!(update(&messages).time, FOUR_MILLIS + 9_100);

    hear(&mut board, 2_500, execute(1, FOUR + SECOND, 1, 1));
    let messages = watcher.messages(&mut board, ms(2_500));
    assert_eq!(update(&messages).time, FOUR_MILLIS + 9_200);
}

#[test]
fn a_viewer_who_does_not_read_keeps_only_the_newest() {
    let mut board = live();
    let mut watcher = watching(&mut board, "AAPL", 0);
    for number in 1..=10_000 {
        hear(
            &mut board,
            number * 100,
            execute(1, FOUR + number * 100 * MILLI, 1, 1),
        );
    }
    let messages = watcher.messages(&mut board, ms(1_000_000));
    assert_eq!(messages.len(), 1);
    let shown = update(&messages);
    assert_eq!(shown.trades.len(), TAPE);
    assert_eq!(shown.trades[0].time, FOUR_MILLIS + 1_000_000);
    assert_eq!(shown.samples.len(), KEPT_SAMPLES);
    assert_eq!(shown.samples.last().unwrap().time, FOUR_MILLIS + 999_500);
    assert_eq!(watcher.messages(&mut board, ms(1_000_000)), []);
}

#[test]
fn a_long_quiet_spell_is_not_sampled_from_the_start() {
    let mut board = live();
    let mut watcher = watching(&mut board, "AAPL", 0);
    let day = 20 * 3_600 * 1_000;
    let messages = watcher.messages(&mut board, ms(day));
    let samples = &update(&messages).samples;
    assert_eq!(samples.len(), KEPT_SAMPLES);
    assert_eq!(samples.last().unwrap().time, FOUR_MILLIS + day - 500);
}

#[test]
fn while_the_exchange_is_away_the_book_stays_and_time_stops() {
    let mut board = live();
    let mut watcher = watching(&mut board, "AAPL", 0);
    board.lost(ms(1_200));
    let messages = watcher.messages(&mut board, ms(1_300));
    assert_eq!(feed_state(&messages), Some(FeedState::Lost));
    let shown = update(&messages);
    assert_eq!(shown.time, FOUR_MILLIS + 1_200);
    assert_eq!(shown.bids, [(1_999_900, 1_000_000)]);
    assert_eq!(times(&shown.samples), [500, 1_000]);
    assert_eq!(watcher.messages(&mut board, ms(60_000)), []);

    let mut late = Watcher::default();
    let messages = late.messages(&mut board, ms(60_000));
    assert_eq!(feed_state(&messages), Some(FeedState::Lost));
    assert_eq!(instruments(&messages).unwrap(), ["AAPL", "MSFT"]);

    board.joined(SESSION, 1, ms(70_000));
    let messages = watcher.messages(&mut board, ms(70_000));
    assert_eq!(feed_state(&messages), Some(FeedState::CatchingUp));
    assert!(update(&messages).seeking);
    hear(&mut board, 70_001, execute(1, FOUR + 30 * SECOND, 1, 25));
    let messages = watcher.messages(&mut board, ms(70_001));
    assert_eq!(feed_state(&messages), Some(FeedState::Live));
    assert_eq!(instruments(&messages), None);
    let shown = update(&messages);
    assert_eq!(shown.bids, [(1_999_900, 999_975)]);
    assert_eq!(shown.trades.len(), 1);
    assert_eq!(shown.samples, []);

    let messages = watcher.messages(&mut board, ms(70_701));
    assert_eq!(times(&update(&messages).samples), [30_500]);
}

#[test]
fn once_the_feed_cannot_be_trusted_no_book_is_shown() {
    let mut board = live();
    let mut watcher = watching(&mut board, "AAPL", 0);
    board.failed("the log was replaced".to_owned());
    let messages = watcher.messages(&mut board, ms(10));
    assert_eq!(
        messages,
        [Outgoing::Feed {
            state: FeedState::Broken,
            date: Some("2027-01-02".to_owned()),
            reason: Some("the log was replaced".to_owned()),
        }]
    );

    select(&mut watcher, &board, "AAPL");
    assert!(matches!(
        watcher.messages(&mut board, ms(20))[..],
        [Outgoing::Error {
            code: ErrorCode::UnknownSymbol,
            ..
        }]
    ));
    let messages = Watcher::default().messages(&mut board, ms(30));
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert_eq!(feed_state(&messages), Some(FeedState::Broken));
}

#[test]
fn a_live_market_refuses_to_be_paused_sped_up_or_restarted() {
    let mut board = live();
    let mut watcher = watching(&mut board, "AAPL", 0);
    for command in [
        Command::Pause { paused: true },
        Command::Speed { speed: 10 },
        Command::Restart,
    ] {
        watcher.handle(Ok(command), &board);
    }
    watcher.handle(Err(Rejected("send text, not binary")), &board);
    select(&mut watcher, &board, "NOPE");
    let messages = watcher.messages(&mut board, ms(1));
    let errors: Vec<_> = messages
        .iter()
        .map(|message| match message {
            Outgoing::Error { code, message } => (*code, *message),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(errors.len(), 5);
    assert!(errors[0].1.contains("cannot be paused"));
    assert_eq!(errors[3].1, "send text, not binary");
    assert_eq!(errors[4].0, ErrorCode::UnknownSymbol);

    for _ in 0..100 {
        watcher.handle(Ok(Command::Restart), &board);
    }
    assert_eq!(watcher.messages(&mut board, ms(2)).len(), 8);
}

#[test]
fn messages_that_cannot_be_read_or_applied_are_counted() {
    let mut board = Board::default();
    board.joined(SESSION, 3, ms(0));
    hear(&mut board, 0, directory(1, FOUR, "AAPL"));
    hear(&mut board, 0, b"?".to_vec());
    hear(&mut board, 0, execute(1, FOUR, 99, 1));
    let mut watcher = Watcher::default();
    let messages = watcher.messages(&mut board, ms(0));
    assert_eq!(feed_state(&messages), Some(FeedState::Live));
    assert_eq!(update(&messages).faults, 2);
}

#[test]
fn an_exchange_with_nothing_to_catch_up_on_is_live_at_once() {
    let mut board = Board::default();
    board.joined(b"NOTADATE", 0, ms(0));
    let messages = Watcher::default().messages(&mut board, ms(0));
    assert_eq!(feed_state(&messages), Some(FeedState::Live));
    assert_eq!(messages[0], Outgoing::Hello { date: None });
}

#[test]
fn a_viewer_follows_the_chosen_stock_into_a_new_day() {
    let mut board = live();
    let mut watcher = watching(&mut board, "MSFT", 0);
    hear(&mut board, 10, execute(1, FOUR + MILLI, 2, 100));
    watcher.messages(&mut board, ms(3_000));

    board.lost(ms(3_000));
    board.new_day();
    board.joined(b"OB20270103", 4, ms(3_100));
    hear(&mut board, 3_100, directory(1, FOUR, "MSFT"));
    let catching_up = watcher.messages(&mut board, ms(3_100));
    assert_eq!(feed_state(&catching_up), Some(FeedState::CatchingUp));
    assert!(update(&catching_up).samples.is_empty());
    assert!(update(&catching_up).bids.is_empty());
    assert!(
        !catching_up
            .iter()
            .any(|message| matches!(message, Outgoing::Stock { .. }))
    );

    for message in [
        directory(2, FOUR, "AAPL"),
        add(1, FOUR, 1, b'B', 700, 1_999_900),
        add(2, FOUR, 2, b'S', 300, 2_000_100),
    ] {
        hear(&mut board, 3_200, message);
    }
    let messages = watcher.messages(&mut board, ms(3_200));
    assert_eq!(instruments(&messages).unwrap(), ["AAPL", "MSFT"]);
    assert!(trade_times(&messages).is_empty());
    let shown = update(&messages);
    assert_eq!(shown.symbol.as_deref(), Some("MSFT"));
    assert_eq!(shown.bids, [(1_999_900, 700)]);
    assert!(shown.asks.is_empty());
    assert_eq!(shown.last, None);
}

#[test]
fn a_chosen_stock_that_is_gone_on_the_new_day_is_shown_empty() {
    let mut board = live();
    let mut watcher = watching(&mut board, "MSFT", 0);
    board.new_day();
    board.joined(b"OB20270103", 2, ms(100));
    hear(&mut board, 100, directory(1, FOUR, "AAPL"));
    hear(&mut board, 100, add(1, FOUR, 1, b'B', 700, 1_999_900));
    let messages = watcher.messages(&mut board, ms(100));
    assert!(trade_times(&messages).is_empty());
    assert!(update(&messages).bids.is_empty());
}

#[test]
fn a_viewer_who_looks_before_the_new_day_arrives_still_gets_the_chosen_stock() {
    let mut board = live();
    let mut watcher = watching(&mut board, "MSFT", 0);
    board.lost(ms(100));
    board.new_day();
    let between = watcher.messages(&mut board, ms(100));
    assert!(trade_times(&between).is_empty());

    board.joined(b"OB20270103", 2, ms(200));
    hear(&mut board, 200, directory(1, FOUR, "MSFT"));
    hear(&mut board, 200, add(1, FOUR, 1, b'B', 700, 1_999_900));
    let messages = watcher.messages(&mut board, ms(200));
    assert_eq!(feed_state(&messages), Some(FeedState::Live));
    assert!(trade_times(&messages).is_empty());
    assert_eq!(update(&messages).bids, [(1_999_900, 700)]);
    let again = watcher.messages(&mut board, ms(201));
    assert!(again.is_empty(), "{again:?}");
}

#[test]
fn a_chosen_stock_listed_after_the_exchange_went_away_again_is_found() {
    let mut board = live();
    let mut watcher = watching(&mut board, "MSFT", 0);
    board.new_day();
    board.joined(b"OB20270103", 2, ms(100));
    hear(&mut board, 100, directory(1, FOUR, "AAPL"));
    board.lost(ms(150));
    watcher.messages(&mut board, ms(150));

    board.joined(b"OB20270103", 1, ms(200));
    hear(&mut board, 200, directory(2, FOUR, "MSFT"));
    hear(&mut board, 200, add(2, FOUR, 1, b'S', 300, 2_000_100));
    let messages = watcher.messages(&mut board, ms(200));
    assert!(trade_times(&messages).is_empty());
    assert_eq!(update(&messages).asks, [(2_000_100, 300)]);
}
