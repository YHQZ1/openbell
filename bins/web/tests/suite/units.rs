use std::time::{Duration, Instant};

use openbell_protocol::itch::{Side, Symbol};
use openbell_protocol::ouch::{
    CancelReason, ClOrdId, Liquidity, OrderDetails, OrderState, Outbound, TimeInForce,
};
use openbell_web::portfolio::{Account, ClickId, TRADES_KEPT};
use openbell_web::price::{buy_limit, sell_limit};
use openbell_web::throttle::Throttle;
use openbell_web::{Config, ConfigError};
use serde_json::{Value, json};

#[test]
fn a_buy_limit_is_five_percent_above_rounded_down_to_a_real_price() {
    assert_eq!(buy_limit(2_000_200), 2_100_200);
    assert_eq!(buy_limit(1_000_000), 1_050_000);
    assert_eq!(buy_limit(10_000), 10_500);
    assert_eq!(buy_limit(9_999), 10_400);
    assert_eq!(buy_limit(5_000), 5_250);
    assert_eq!(buy_limit(19), 19);
    assert_eq!(buy_limit(1), 1);
    assert_eq!(buy_limit(1_999_999_900), 1_999_999_900);
}

#[test]
fn a_sell_limit_is_five_percent_below_rounded_up_to_a_real_price() {
    assert_eq!(sell_limit(990_000), 940_500);
    assert_eq!(sell_limit(2_000_200), 1_900_200);
    assert_eq!(sell_limit(10_500), 9_975);
    assert_eq!(sell_limit(10_600), 10_100);
    assert_eq!(sell_limit(5_000), 4_750);
    assert_eq!(sell_limit(1), 1);
    for bid in (1..30_000).chain([1_999_999_900]) {
        let bid = if bid >= 10_000 { bid / 100 * 100 } else { bid };
        let limit = sell_limit(bid);
        assert!(limit <= bid && limit * 100 >= bid * 95, "{bid} {limit}");
        assert!(limit < 10_000 || limit % 100 == 0, "{bid} {limit}");
        let limit = buy_limit(bid);
        assert!(limit >= bid, "{bid} {limit}");
        assert!(limit == 1_999_999_900 || limit * 100 <= bid * 105);
        assert!(limit < 10_000 || limit % 100 == 0, "{bid} {limit}");
    }
}

#[test]
fn ten_orders_a_second_in_any_window() {
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let mut throttle = Throttle::default();
    for n in 0..10 {
        assert!(throttle.allow(1, at(n * 10)));
    }
    assert!(!throttle.allow(1, at(500)));
    assert!(throttle.allow(2, at(500)));
    assert!(!throttle.allow(1, at(999)));
    assert!(throttle.allow(1, at(1_000)));
    assert!(!throttle.allow(1, at(1_009)));
    assert!(throttle.allow(1, at(1_010)));
}

#[test]
fn a_click_id_is_fourteen_letters_or_digits() {
    assert_eq!(
        ClickId::parse("aZ09aZ09aZ09aZ").map(ClickId::text),
        Some("aZ09aZ09aZ09aZ".to_owned())
    );
    for bad in [
        "",
        "1234567890123",
        "123456789012345",
        "1234567890123 ",
        "123456789012é",
    ] {
        assert_eq!(ClickId::parse(bad), None, "{bad}");
    }
}

fn accepted(number: u32, side: Side, shares: u32, price: u64) -> Outbound {
    Outbound::Accepted {
        timestamp: 1,
        order: OrderDetails {
            user_ref: number,
            side,
            quantity: shares,
            symbol: Symbol(*b"AAA     "),
            price,
            time_in_force: TimeInForce::Day,
            order_number: u64::from(number),
            state: OrderState::Live,
            cl_ord_id: ClOrdId(*b"click000000001"),
        },
    }
}

fn executed(number: u32, shares: u32, price: u64) -> Outbound {
    Outbound::Executed {
        timestamp: 2,
        user_ref: number,
        quantity: shares,
        price,
        liquidity: Liquidity::Added,
        match_number: 1,
    }
}

fn cancelled(number: u32, shares: u32) -> Outbound {
    Outbound::Canceled {
        timestamp: 3,
        user_ref: number,
        quantity: shares,
        reason: CancelReason::UserRequested,
    }
}

#[test]
fn a_reply_that_cannot_be_true_is_an_error() {
    let mut account = Account::new(1_000, true);
    assert!(account.hear(&executed(1, 1, 1)).is_err());
    assert!(account.hear(&cancelled(1, 1)).is_err());
    account.hear(&accepted(1, Side::Buy, 5, 100)).unwrap();
    assert!(account.clone().hear(&cancelled(1, 6)).is_err());
    assert!(account.clone().hear(&executed(1, 6, 1)).is_err());
    assert!(account.clone().hear(&executed(1, 5, 201)).is_err());
    account.hear(&accepted(2, Side::Sell, 5, 100)).unwrap();
    assert!(account.hear(&executed(2, 1, 100)).is_err());
}

#[test]
fn a_replaced_order_keeps_what_it_had_filled() {
    let mut account = Account::new(1_000, false);
    account.hear(&accepted(1, Side::Buy, 10, 100)).unwrap();
    account.hear(&executed(1, 3, 100)).unwrap();
    let Outbound::Accepted { timestamp, order } = accepted(2, Side::Buy, 4, 50) else {
        unreachable!();
    };
    account
        .hear(&Outbound::Replaced {
            timestamp,
            orig_user_ref: 1,
            order,
        })
        .unwrap();
    assert_eq!(account.order(1), None);
    let order = account.order(2).unwrap();
    assert_eq!((order.shares, order.open, order.filled), (7, 4, 3));
    assert_eq!(account.cash_set_aside(), 200);
}

#[test]
fn a_bot_account_forgets_finished_orders_and_only_so_many_trades_are_kept() {
    let mut bot = Account::new(1_000_000, false);
    let mut browser = Account::new(1_000_000, true);
    for account in [&mut bot, &mut browser] {
        let shares = u32::try_from(TRADES_KEPT).unwrap() + 5;
        account.hear(&accepted(1, Side::Buy, shares, 100)).unwrap();
        for price in 1..=shares {
            account
                .hear(&executed(1, 1, u64::from(price % 100)))
                .unwrap();
        }
        assert_eq!(account.trades().count(), TRADES_KEPT);
        assert_eq!(account.trades().next().unwrap().price, 5);
    }
    assert_eq!(bot.order(1), None);
    assert_eq!(bot.click(ClickId(*b"click000000001")), None);
    assert_eq!(browser.order(1).unwrap().open, 0);
    assert!(browser.click(ClickId(*b"click000000001")).is_some());
}

fn good() -> Value {
    json!({
        "port": 7910,
        "origin": "http://127.0.0.1:7910",
        "database": "postgres://localhost/openbell",
        "github": {
            "client_id": "id",
            "client_secret": "hidden-value",
            "authorize_url": "https://github.com/login/oauth/authorize",
            "token_url": "https://github.com/login/oauth/access_token",
            "user_url": "https://api.github.com/user",
        },
        "door": {"address": "127.0.0.1:7902", "username": "door", "password": "p"},
        "feed": {"address": "127.0.0.1:7901", "username": "feed", "password": "p"},
    })
}

fn problem(change: impl FnOnce(&mut Value)) -> Option<ConfigError> {
    let mut config = good();
    change(&mut config);
    Config::parse(&config.to_string()).err()
}

#[test]
fn a_config_mistake_is_named_without_showing_a_secret() {
    assert_eq!(problem(|_| {}), None);
    assert_eq!(
        problem(|c| c["github"]["client_secret"] = json!("")),
        Some(ConfigError::Empty("github.client_secret"))
    );
    assert_eq!(
        problem(|c| c["database"] = json!("")),
        Some(ConfigError::Empty("database"))
    );
    for origin in [
        "http://openbell.example",
        "http://127.0.0.1:7910/",
        "127.0.0.1:7910",
        "https://a b",
        "http://127.0.0.1.evil.example",
    ] {
        assert_eq!(
            problem(|c| c["origin"] = json!(origin)),
            Some(ConfigError::Origin),
            "{origin}"
        );
    }
    for origin in [
        "http://localhost:5173",
        "http://[::1]:7910",
        "https://openbell.example",
    ] {
        assert_eq!(problem(|c| c["origin"] = json!(origin)), None, "{origin}");
    }
    assert_eq!(
        problem(|c| c["github"]["token_url"] = json!("http://github.com/token")),
        Some(ConfigError::GitHubUrl("token_url"))
    );
    for (name, value) in [("username", "seven77"), ("password", "elevenchars")] {
        assert_eq!(
            problem(|c| c["door"][name] = json!(value)),
            Some(ConfigError::Login("door")),
            "{name}"
        );
    }
    assert_eq!(
        problem(|c| c["feed"]["password"] = json!("a b")),
        Some(ConfigError::Login("feed"))
    );
    assert_eq!(
        problem(|c| c["session_seconds"] = json!(0)),
        Some(ConfigError::SessionLength)
    );
    for config in [
        good()
            .to_string()
            .replace("\"port\":7910", "\"port\":\"hidden-value\""),
        good().to_string().replace("\"door\"", "\"hidden-value\""),
    ] {
        let error = Config::parse(&config).err().unwrap();
        assert!(matches!(error, ConfigError::Syntax { .. }));
        assert!(!error.to_string().contains("hidden-value"), "{error}");
    }
}

#[test]
fn the_status_addresses_are_three_different_ones() {
    let three = "127.0.0.1:7903,127.0.0.1:7923,127.0.0.1:7943";
    assert_eq!(problem(|c| c["status"] = json!(three)), None);
    for status in [
        "",
        "127.0.0.1:7903",
        "127.0.0.1:7903,127.0.0.1:7923",
        "127.0.0.1:7903,127.0.0.1:7923,127.0.0.1:7923",
        "127.0.0.1:7903,127.0.0.1:7923,127.0.0.1:7943,127.0.0.1:7963",
        "127.0.0.1:7903,127.0.0.1:7923,somewhere",
    ] {
        assert_eq!(
            problem(|c| c["status"] = json!(status)),
            Some(ConfigError::Status),
            "{status:?}"
        );
    }
}

#[test]
fn the_example_config_is_complete_but_holds_no_real_values() {
    let text = include_str!("../../example.json");
    assert_eq!(
        Config::parse(text).err(),
        Some(ConfigError::Empty("github.client_id"))
    );
    let mut value: Value = serde_json::from_str(text).unwrap();
    assert_eq!(value["github"]["client_secret"], "");
    assert_eq!(value["door"]["password"], "");
    assert_eq!(value["feed"]["password"], "");
    value["github"]["client_id"] = json!("id");
    value["github"]["client_secret"] = json!("secret");
    value["door"]["password"] = json!("p");
    value["feed"]["password"] = json!("p");
    assert_eq!(Config::parse(&value.to_string()).err(), None);
}
