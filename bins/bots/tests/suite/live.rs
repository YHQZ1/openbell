use std::net::SocketAddr;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use openbell_bots::load::{Exchange, Heard, check};
use openbell_bots::{ExchangeConfig, Options, Outcome, Plan, RunError, Team, run};
use openbell_client::{Connection, Heard as Packet};
use openbell_protocol::soup::ClientPacket;
use openbell_sequencer::{Entry, Header, Log};
use tempfile::TempDir;

use crate::support::{MARKET, config, exchange_program, plan};

const PATIENCE: Duration = Duration::from_secs(60);
const DAY: u32 = 20_270_104;
const NOON: &str = "20270104T120000";

struct StopWhenDropped<'a>(&'a AtomicBool);

impl Drop for StopWhenDropped<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

struct Market {
    folder: TempDir,
    plan: Plan,
    config: ExchangeConfig,
    ports: (u16, u16),
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

impl Market {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let plan = plan();
        let config = config(&plan);
        config
            .write_new(&folder.path().join("exchange.json"))
            .unwrap();
        Self {
            folder,
            plan,
            config,
            ports: (free_port(), free_port()),
        }
    }

    fn log(&self) -> PathBuf {
        self.log_of(DAY)
    }

    fn log_of(&self, day: u32) -> PathBuf {
        self.folder.path().join(format!("{day}.log"))
    }

    fn logged(&self) -> u64 {
        std::fs::metadata(self.log()).map_or(0, |file| file.len())
    }

    fn start(&self) -> Exchange {
        self.start_at(NOON)
    }

    fn start_at(&self, now: &str) -> Exchange {
        Exchange::start(
            exchange_program(),
            &self.folder.path().join("exchange.json"),
            self.folder.path(),
            self.ports,
            Some(now),
            &[],
        )
        .unwrap()
    }

    fn team(&self) -> Team {
        Team::new(&self.plan, &self.config).unwrap()
    }

    fn options(&self) -> Options {
        Options {
            orders: SocketAddr::from(([127, 0, 0, 1], self.ports.0)).into(),
            feed: SocketAddr::from(([127, 0, 0, 1], self.ports.1)).into(),
            report_every: Some(Duration::from_secs(1)),
            run_for: None,
        }
    }

    fn wait_for_log(&self, bytes: u64) {
        let started = Instant::now();
        while self.logged() < bytes {
            assert!(started.elapsed() < PATIENCE, "the bots stopped trading");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn trade_while(&self, meanwhile: impl FnOnce()) -> (Result<Outcome, RunError>, String) {
        let stop = AtomicBool::new(false);
        let options = self.options();
        let team = self.team();
        thread::scope(|scope| {
            let bots = scope.spawn(|| {
                let mut report = Vec::new();
                let outcome = run(team, &options, &stop, &mut report);
                (outcome, String::from_utf8(report).unwrap())
            });
            let stopping = StopWhenDropped(&stop);
            meanwhile();
            drop(stopping);
            bots.join().unwrap()
        })
    }

    fn heard(&self, exchange: &Exchange, outcome: &Outcome) -> Heard {
        let mut connection = Connection::log_in(exchange.feed, &self.config.feed, b"", 1).unwrap();
        let mut heard = Heard::default();
        let mut quiet = 0;
        while quiet < 2 {
            match connection.packets.listen().unwrap() {
                Packet::Message(message) => heard.feed.push(message),
                Packet::Heartbeat => quiet += 1,
            }
            openbell_client::send(&connection.socket, &ClientPacket::Heartbeat).unwrap();
        }
        for (name, portfolio) in &outcome.portfolios {
            let account = self
                .config
                .accounts
                .iter()
                .find(|account| &account.username == name)
                .unwrap();
            heard.portfolios.insert(account.id, portfolio.clone());
        }
        heard
    }

    fn assert_sound(&self, mut exchange: Exchange, outcome: &Outcome) -> Heard {
        assert_eq!(outcome.health.rejected, 0, "{}", outcome.health);
        assert_eq!(outcome.feed_refused, 0);
        for (name, portfolio) in &outcome.portfolios {
            assert!(
                portfolio.unanswered().is_empty(),
                "{name}: {:?}",
                portfolio.unanswered()
            );
        }
        let heard = self.heard(&exchange, outcome);
        exchange.stop();
        check(&exchange.log, exchange.day, &heard).unwrap();
        heard
    }
}

#[test]
fn bots_trade_with_each_other_on_the_real_exchange() {
    let market = Market::new();
    let exchange = market.start();
    let (outcome, report) = market.trade_while(|| thread::sleep(Duration::from_secs(4)));
    let outcome = outcome.unwrap();
    let health = &outcome.health;
    assert!(health.trades > 20, "{health}");
    assert_eq!(health.stocks.len(), 5);
    for stock in health.stocks.values() {
        assert!(stock.samples > 10, "{health}");
        assert_eq!(stock.not_two_sided, 0, "{health}");
    }
    assert!(report.contains("requests"), "{report}");

    let day = exchange.day;
    let mut heard = market.assert_sound(exchange, &outcome);

    let (&account, portfolio) = heard.portfolios.iter().next().unwrap();
    let true_portfolio = portfolio.clone();
    heard
        .portfolios
        .insert(account, openbell_bots::Portfolio::default());
    assert!(check(&market.log(), day, &heard).is_err());
    heard.portfolios.remove(&account);
    assert!(check(&market.log(), day, &heard).is_err());
    heard.portfolios.insert(account, true_portfolio);

    heard.sent.insert(account, 1);
    assert!(check(&market.log(), day, &heard).is_err());
    heard.sent.clear();

    let last = heard.feed.pop().unwrap();
    assert!(check(&market.log(), day, &heard).is_err());
    heard.feed.push(last);
    check(&market.log(), day, &heard).unwrap();
}

#[test]
fn bots_carry_on_after_the_exchange_is_killed_and_restarted() {
    let market = Market::new();
    let mut exchange = market.start();
    let mut restarted = None;
    let (outcome, _report) = market.trade_while(|| {
        market.wait_for_log(40_000);
        exchange.stop();
        thread::sleep(Duration::from_millis(700));
        let before = market.logged();
        restarted = Some(market.start());
        market.wait_for_log(before + 40_000);
    });
    let outcome = outcome.unwrap();
    assert!(outcome.health.logins >= 16, "{}", outcome.health);
    market.assert_sound(restarted.unwrap(), &outcome);
}

#[test]
fn bots_carry_on_into_the_next_trading_day() {
    let market = Market::new();
    let mut exchange = market.start_at("20270104T235954");
    let next = market.log_of(DAY + 1);
    let (outcome, report) = market.trade_while(|| {
        market.wait_for_log(20_000);
        let started = Instant::now();
        while std::fs::metadata(&next).map_or(0, |file| file.len()) < 40_000 {
            assert!(started.elapsed() < PATIENCE, "no trading on the next day");
            thread::sleep(Duration::from_millis(20));
        }
    });
    let outcome = outcome.unwrap();
    assert!(outcome.health.logins >= 16, "{report}{}", outcome.health);
    exchange.day = DAY + 1;
    exchange.log = next;
    market.assert_sound(exchange, &outcome);
}

#[test]
fn bots_started_again_pick_up_their_orders_and_money() {
    let market = Market::new();
    let exchange = market.start();
    let (first, _) = market.trade_while(|| market.wait_for_log(40_000));
    let first = first.unwrap();
    let before = market.logged();
    let (second, _) = market.trade_while(|| market.wait_for_log(before + 40_000));
    let second = second.unwrap();
    assert!(second.health.replies > first.health.replies);
    market.assert_sound(exchange, &second);
}

#[test]
fn bots_stop_when_the_exchange_has_forgotten_what_they_heard() {
    let market = Market::new();
    let mut exchange = market.start();
    let mut restarted = None;
    let (outcome, _) = market.trade_while(|| {
        market.wait_for_log(20_000);
        exchange.stop();
        std::fs::remove_file(market.log()).unwrap();
        restarted = Some(market.start());
        thread::sleep(Duration::from_secs(3));
    });
    let error = outcome.unwrap_err().to_string();
    assert!(error.contains("lost messages"), "{error}");
}

#[test]
fn bots_with_a_wrong_password_stop_and_say_so() {
    let mut market = Market::new();
    let _exchange = market.start();
    market.config.accounts[0].password = "not-it".into();
    let (outcome, _) = market.trade_while(|| thread::sleep(Duration::from_secs(1)));
    let error = outcome.unwrap_err().to_string();
    assert!(error.contains("mm1: wrong username or password"), "{error}");
}

#[test]
fn the_program_prepares_a_config_and_trades_for_as_long_as_asked() {
    let market = Market::new();
    let folder = market.folder.path();
    let plan_file = folder.join("market.json");
    std::fs::write(&plan_file, MARKET).unwrap();
    std::fs::remove_file(folder.join("exchange.json")).unwrap();
    let bots = |arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_openbell-bots"))
            .arg(arguments[0])
            .arg("--market")
            .arg(&plan_file)
            .arg("--config")
            .arg(folder.join("exchange.json"))
            .args(&arguments[1..])
            .output()
            .unwrap()
    };
    assert!(bots(&["prepare"]).status.success());
    assert!(!bots(&["prepare"]).status.success());
    let _exchange = market.start();
    let started = Instant::now();
    let output = bots(&[
        "run",
        "--orders",
        &format!("127.0.0.1:{}", market.ports.0),
        "--feed",
        &format!("127.0.0.1:{}", market.ports.1),
        "--seconds",
        "2",
        "--report",
        "0",
    ]);
    assert!(output.status.success());
    assert!(started.elapsed() >= Duration::from_secs(2));
    let said = String::from_utf8(output.stdout).unwrap();
    assert!(said.starts_with("finished:"), "{said}");
    assert!(said.contains("0 rejected"), "{said}");
    assert!(said.contains("QUILLFOX"), "{said}");
}

#[test]
fn two_different_orders_under_one_number_fail_the_check() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("exchange.log");
    let header = Header {
        trading_day: 20_270_101,
        rules_version: openbell_engine::RULES_VERSION,
    };
    let mut log = Log::create(&path, header).unwrap();
    let cancel_then_replace = |shares| openbell_engine::Command::Replace {
        account: openbell_engine::Account(1),
        original: 1,
        request: 2,
        shares,
        price: 10_000,
        time_in_force: openbell_engine::TimeInForce::Day,
        client_order_id: openbell_engine::ClientOrderId([b' '; 14]),
    };
    for (command, sound) in [(5, true), (5, true), (6, false)] {
        let mut bytes = Vec::new();
        cancel_then_replace(command).encode(&mut bytes);
        log.append(
            1,
            &[Entry {
                time: 0,
                bytes: &bytes,
            }],
        )
        .unwrap();
        drop(log);
        let checked = check(&path, 20_270_101, &Heard::default());
        assert_eq!(checked.is_ok(), sound, "{checked:?}");
        log = Log::open(&path, header).unwrap();
        let mut entries = log.entries();
        while entries.next_entry().unwrap().is_some() {}
    }
}
