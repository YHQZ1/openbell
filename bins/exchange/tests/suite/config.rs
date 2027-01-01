use std::process::Command as Process;

use openbell_exchange::{Config, ConfigError, Day};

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
    assert_eq!(Day::parse(&Day::today().to_string()), Some(Day::today()));
}

#[test]
fn the_clock_counts_nanoseconds_from_the_days_midnight() {
    let today = Day::today();
    let now = openbell_exchange::wall_clock(today)();
    assert!(now < 86_400_000_000_000 + 60_000_000_000, "{now}");
    let epoch = openbell_exchange::wall_clock(Day::parse("19700101").unwrap())();
    assert_eq!(epoch, (1 << 48) - 1, "never more than ITCH can carry");
    let later = openbell_exchange::wall_clock(Day::parse("29990101").unwrap())();
    assert_eq!(later, 0);
}

#[test]
fn wrong_command_lines_are_explained() {
    let home = Home::new();
    let mut bad_day = home.arguments();
    bad_day[5] = "20270230".into();
    for arguments in [
        Vec::new(),
        vec!["--log".into(), "x".into()],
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
