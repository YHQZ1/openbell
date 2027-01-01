use openbell_bots::load::{Heard, check};
use openbell_engine::{Account, ClientOrderId, Command, RULES_VERSION, TimeInForce};
use openbell_sequencer::{Entry, Header, Log};

const DAY: u32 = 20_270_101;

fn replacement(shares: u32) -> Command {
    Command::Replace {
        account: Account(1),
        original: 1,
        request: 2,
        shares,
        price: 10_000,
        time_in_force: TimeInForce::Day,
        client_order_id: ClientOrderId([b' '; 14]),
    }
}

#[test]
fn only_identical_orders_may_share_a_number() {
    for (second, sound) in [(5, true), (6, false)] {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("exchange.log");
        let header = Header {
            trading_day: DAY,
            rules_version: RULES_VERSION,
        };
        let mut log = Log::create(&path, header).unwrap();
        for shares in [5, second] {
            let mut bytes = Vec::new();
            replacement(shares).encode(&mut bytes);
            log.append(
                1,
                &[Entry {
                    time: 0,
                    bytes: &bytes,
                }],
            )
            .unwrap();
        }
        drop(log);
        let checked = check(&path, DAY, &Heard::default());
        assert_eq!(checked.is_ok(), sound, "{checked:?}");
    }
}
