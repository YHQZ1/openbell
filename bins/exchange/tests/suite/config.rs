use std::process::Command as Process;

use openbell_exchange::{Config, ConfigError, Day, clock_from, parse_time};

use crate::common::{BINARY, Home, config_text};

fn error(text: &str) -> ConfigError {
    match Config::parse(text) {
        Ok(_) => panic!("accepted: {text}"),
        Err(error) => error,
    }
}

#[test]
fn the_example_config_is_accepted() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/example.json");
    assert!(Config::load(path.as_ref()).is_ok());
}

#[test]
fn a_config_that_cannot_work_is_refused_before_anything_is_logged() {
    let good = config_text("");
    assert!(Config::parse(&good).is_ok());
    let change = |from: &str, to: &str| {
        let changed = good.replacen(from, to, 1);
        assert_ne!(changed, good, "{from}");
        error(&changed)
    };

    assert_eq!(
        change("\"MSFT\"]", "\"msft\"]"),
        ConfigError::Symbol("msft".into())
    );
    assert_eq!(
        change("\"MSFT\"]", "\"TOOLONGER\"]"),
        ConfigError::Symbol("TOOLONGER".into())
    );
    assert_eq!(
        change("\"username\":\"ben\"", "\"username\":\"ASHA\""),
        ConfigError::SameUsername("ASHA".into())
    );
    assert_eq!(
        change("\"username\":\"ben\"", "\"username\":\"benjamin\""),
        ConfigError::Username("benjamin".into())
    );
    assert_eq!(
        change("fake-ben", "far-too-long"),
        ConfigError::Password("ben".into())
    );
    assert_eq!(
        change("\"dollars\":1000000", "\"dollars\":2000000000000000000"),
        ConfigError::TooMuchMoney(1)
    );
    assert!(matches!(
        change("\"id\":2", "\"id\":1"),
        ConfigError::Setup(refused) if refused.contains("AccountExists")
    ));
    assert!(matches!(
        change("\"MSFT\"]", "\"AAPL\"]"),
        ConfigError::Setup(refused) if refused.contains("StockExists")
    ));
    assert!(matches!(
        change("\"MSFT\":10000", "\"TSLA\":10000"),
        ConfigError::Setup(refused) if refused.contains("UnknownStock")
    ));
    assert_eq!(
        error(&config_text(",\"login_timeout_ms\":0")),
        ConfigError::Timeout
    );
    assert_eq!(
        error(&config_text(",\"idle_timeout_ms\":0")),
        ConfigError::Timeout
    );
    assert!(matches!(
        change("\"dollars\"", "\"dollar\""),
        ConfigError::Syntax { .. }
    ));
}

#[test]
fn an_error_never_repeats_a_password() {
    let secret = "9876543210";
    for text in [
        config_text("").replacen("\"fake-ben\"", secret, 1),
        config_text("").replacen("fake-ben", "9876543210 1", 1),
    ] {
        let error = error(&text);
        assert!(!error.to_string().contains(secret), "{error}");
        assert!(!format!("{error:?}").contains(secret), "{error:?}");
    }
}

#[test]
fn a_day_is_eight_digits_of_a_real_date() {
    for good in ["19700101", "20000229", "20270101", "20271231", "24000229"] {
        assert_eq!(Day::parse(good).unwrap().to_string(), good);
    }
    for bad in [
        "",
        "2027011",
        "202701011",
        "2027-1-1",
        "20270000",
        "20270132",
        "20270229",
        "21000229",
        "20271301",
        "19691231",
        "+2027011",
    ] {
        assert_eq!(Day::parse(bad), None, "{bad}");
    }
}

#[test]
fn a_time_is_a_day_and_a_time_of_that_day() {
    const SECOND: u64 = 1_000_000_000;
    assert_eq!(parse_time("19700101T000000"), Some(0));
    assert_eq!(parse_time("19700102T000001"), Some(86_401 * SECOND));
    assert_eq!(
        parse_time("19700101T123456.789"),
        Some(45_296 * SECOND + 789_000_000)
    );
    for bad in [
        "",
        "20270101",
        "20270101T",
        "20270101T1200",
        "20270101T240000",
        "20270101T126000",
        "20270101T120060",
        "20270101T120000.1",
        "20270101T+20000",
        "20270230T120000",
    ] {
        assert_eq!(parse_time(bad), None, "{bad}");
    }
}

#[test]
fn a_day_starts_at_midnight_utc() {
    let last = parse_time("20270104T235959.999").unwrap() + 999_999;
    assert_eq!(Day::of(last), Day::parse("20270104").unwrap());
    assert_eq!(Day::of(last + 1), Day::parse("20270105").unwrap());
    assert!(Day::parse("20270131").unwrap() < Day::parse("20270201").unwrap());
}

#[test]
fn a_clock_given_a_start_runs_on_from_it() {
    let start = parse_time("20270104T120000").unwrap();
    let mut clock = clock_from(start);
    let first = clock();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let second = clock();
    assert!((start..start + 10_000_000_000).contains(&first));
    assert!(second >= first + 20_000_000);
    assert!(openbell_exchange::wall_clock()() > parse_time("20260101T000000").unwrap());
}

#[test]
fn wrong_command_lines_are_explained() {
    let home = Home::new();
    let mut bad_day = home.arguments();
    bad_day[5] = "20270230T120000".into();
    for arguments in [
        Vec::new(),
        vec!["--logs".into(), "x".into()],
        vec!["--config".into(), "x".into()],
        home.arguments()
            .into_iter()
            .chain(["--loud".into()])
            .collect(),
        bad_day,
    ] {
        let output = Process::new(BINARY).args(&arguments).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        assert!(String::from_utf8_lossy(&output.stderr).starts_with("usage:"));
    }
}
