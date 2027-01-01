use openbell_marketdata::{
    Command, End, ErrorCode, FeedState, Outgoing, Sample, TakerSide, TradeRow, Update, encode,
    parse_command,
};
use serde_json::Value;

fn trade(id: u64, time: u64, price: u32, shares: u32, taker: Option<TakerSide>) -> TradeRow {
    TradeRow {
        id,
        time,
        price,
        shares,
        taker,
    }
}

#[test]
fn every_message_looks_as_the_shared_examples_say() {
    let messages = [
        Outgoing::Hello {
            date: Some("2019-07-30".to_owned()),
        },
        Outgoing::Hello { date: None },
        Outgoing::Instruments {
            symbols: vec!["AAPL".to_owned(), "MSFT".to_owned()],
        },
        Outgoing::Stock {
            symbol: "AAPL".to_owned(),
            trades: vec![
                trade(2, 14_400_800, 2_000_000, 7, None),
                trade(1, 14_400_200, 1_999_900, 40, Some(TakerSide::Sell)),
            ],
        },
        Outgoing::Update(Update {
            time: 14_401_000,
            paused: false,
            speed: 10,
            seeking: false,
            ended: None,
            faults: 0,
            symbol: Some("AAPL".to_owned()),
            last: Some(2_000_000),
            bids: vec![(1_999_900, 60)],
            asks: vec![(2_000_100, 300)],
            trades: vec![trade(3, 14_400_900, 2_000_100, 10, Some(TakerSide::Buy))],
            samples: vec![Sample {
                time: 14_401_000,
                bids: vec![(1_999_900, 60)],
                asks: vec![],
                last: None,
                bought: 10,
                sold: 40,
                hidden: 7,
            }],
        }),
        Outgoing::Update(Update {
            time: 0,
            paused: true,
            speed: 1,
            seeking: true,
            ended: Some(End::CutOff),
            faults: 3,
            symbol: None,
            last: None,
            bids: vec![],
            asks: vec![],
            trades: vec![],
            samples: vec![],
        }),
        Outgoing::Error {
            code: ErrorCode::UnknownSymbol,
            message: "no stock has that symbol",
        },
        Outgoing::Feed {
            state: FeedState::CatchingUp,
            date: Some("2027-01-01".to_owned()),
            reason: None,
        },
        Outgoing::Feed {
            state: FeedState::Broken,
            date: None,
            reason: Some("the log was replaced".to_owned()),
        },
    ];
    for (state, name) in [
        (FeedState::Connecting, "connecting"),
        (FeedState::Live, "live"),
        (FeedState::Lost, "lost"),
    ] {
        let feed = Outgoing::Feed {
            state,
            date: None,
            reason: None,
        };
        let sent: Value = serde_json::from_str(&encode(&feed)).unwrap();
        assert_eq!(sent["state"], name);
    }
    let examples: Vec<Value> = serde_json::from_str(include_str!("messages.json")).unwrap();
    let sent: Vec<Value> = messages
        .iter()
        .map(|message| serde_json::from_str(&encode(message)).unwrap())
        .collect();

    assert_eq!(sent, examples);
}

#[test]
fn reads_each_command() {
    for (text, command) in [
        (
            r#"{"v":1,"type":"select","symbol":"AAPL"}"#,
            Command::Select {
                symbol: "AAPL".to_owned(),
            },
        ),
        (
            r#"{"v":1,"type":"pause","paused":true}"#,
            Command::Pause { paused: true },
        ),
        (
            r#"{"v":1,"type":"speed","speed":100}"#,
            Command::Speed { speed: 100 },
        ),
        (r#"{"v":1,"type":"restart"}"#, Command::Restart),
    ] {
        assert_eq!(parse_command(text), Ok(command), "{text}");
    }
}

#[test]
fn refuses_anything_else_with_a_reason() {
    for (text, reason) in [
        ("", "not JSON"),
        ("not json", "not JSON"),
        (r#"{"type":"restart"}"#, "version number"),
        (r#"{"v":2,"type":"restart"}"#, "version 1"),
        (r#"{"v":1}"#, "unknown or a field"),
        (r#"{"v":1,"type":"sell"}"#, "unknown or a field"),
        (r#"{"v":1,"type":"select"}"#, "unknown or a field"),
        (r#"{"v":1,"type":"speed","speed":-1}"#, "unknown or a field"),
        (
            r#"{"v":1,"type":"pause","paused":"yes"}"#,
            "unknown or a field",
        ),
    ] {
        let rejected = parse_command(text).unwrap_err();
        assert!(rejected.0.contains(reason), "{text}: {}", rejected.0);
    }
}
