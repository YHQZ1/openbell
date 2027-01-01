use std::path::{Path, PathBuf};

use openbell_marketdata::{
    Arguments, DEFAULT_PORT, Start, local_origin, parse_arguments, recording_date,
};

fn parse(words: &[&str]) -> Option<Arguments> {
    parse_arguments(words.iter().map(ToString::to_string))
}

#[test]
fn takes_a_file_a_start_time_and_a_port() {
    assert_eq!(
        parse(&["day.gz"]),
        Some(Arguments {
            path: PathBuf::from("day.gz"),
            start: Start::FirstOrder,
            port: DEFAULT_PORT,
        })
    );
    assert_eq!(
        parse(&["--from", "09:30", "day.gz", "--port", "0"]),
        Some(Arguments {
            path: PathBuf::from("day.gz"),
            start: Start::At(34_200_000_000_000),
            port: 0,
        })
    );
    assert_eq!(
        parse(&["day.gz", "--from", "23:59:59"]).map(|a| a.start),
        Some(Start::At(86_399_000_000_000))
    );
}

#[test]
fn refuses_arguments_it_does_not_understand() {
    for words in [
        &[][..],
        &["a.gz", "b.gz"],
        &["a.gz", "--fast"],
        &["a.gz", "--from"],
        &["a.gz", "--from", "9:30"],
        &["a.gz", "--from", "24:00"],
        &["a.gz", "--from", "09:60"],
        &["a.gz", "--from", "09:30:60"],
        &["a.gz", "--from", "09:30:00:00"],
        &["a.gz", "--from", "+9:30"],
        &["a.gz", "--port", "70000"],
        &["--from", "09:30"],
    ] {
        assert_eq!(parse(words), None, "{words:?}");
    }
}

#[test]
fn reads_the_date_from_a_nasdaq_file_name() {
    let date = |name: &str| recording_date(Path::new(name));
    assert_eq!(
        date("data/07302019.NASDAQ_ITCH50.gz").as_deref(),
        Some("2019-07-30")
    );
    assert_eq!(date("12302019-slice.gz").as_deref(), Some("2019-12-30"));
    for name in [
        "day.gz",
        "13012019.gz",
        "07322019.gz",
        "20190730.gz",
        "0730201.gz",
    ] {
        assert_eq!(date(name), None, "{name}");
    }
}

#[test]
fn only_pages_from_this_computer_may_connect() {
    for origin in [
        "http://localhost",
        "http://localhost:5173",
        "https://127.0.0.1:8443",
    ] {
        assert!(local_origin(origin), "{origin}");
    }
    for origin in [
        "",
        "null",
        "localhost:5173",
        "file://localhost",
        "http://example.com",
        "http://localhost.example.com",
        "http://127.0.0.1.example.com",
        "http://localhost:5173.example.com",
        "http://localhost@example.com",
        "http://example.com:80",
        "http://192.168.1.2",
        "http://localhost:",
    ] {
        assert!(!local_origin(origin), "{origin}");
    }
}

#[test]
fn a_bad_config_error_says_where_but_never_what() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("exchange.json");
    std::fs::write(
        &path,
        "{\"feed\":\n{\"username\":\"feed\",\"password\":1234567}}",
    )
    .unwrap();
    let error = openbell_marketdata::feed_login(&path)
        .unwrap_err()
        .to_string();
    assert!(error.contains("line 2, column"), "{error}");
    assert!(!error.contains("1234567"), "{error}");
}
