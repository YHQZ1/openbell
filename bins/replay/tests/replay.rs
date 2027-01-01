use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use flate2::{Compression, write::GzEncoder};

fn message(kind: u8, len: usize, seconds: u64) -> Vec<u8> {
    let mut m = vec![0; len];
    m[0] = kind;
    m[5..11].copy_from_slice(&(seconds * 1_000_000_000).to_be_bytes()[2..]);
    m
}

fn gzip(messages: &[Vec<u8>]) -> Vec<u8> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    for m in messages {
        gz.write_all(&u16::try_from(m.len()).unwrap().to_be_bytes())
            .unwrap();
        gz.write_all(m).unwrap();
    }
    gz.finish().unwrap()
}

fn save(name: &str, bytes: &[u8]) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn replay(path: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_openbell-replay"))
        .arg(path)
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

#[test]
fn counts_every_message_in_a_complete_file() {
    let day = [
        message(b'S', 12, 1),
        message(b'H', 25, 2),
        message(b'H', 25, 34_200),
    ];
    let output = replay(&save("complete.gz", &gzip(&day)));
    let text = stdout(&output);

    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("S             1\n"), "{text}");
    assert!(text.contains("H             2\n"), "{text}");
    assert!(text.contains("decoded    3 messages"), "{text}");
    assert!(text.contains("last time  09:30:00"), "{text}");
}

#[test]
fn reports_bad_messages_and_keeps_going() {
    let day = [
        message(b'S', 12, 1),
        message(b'D', 18, 2),
        message(b'z', 12, 3),
        message(b'S', 12, 4),
    ];
    let output = replay(&save("bad.gz", &gzip(&day)));
    let text = stdout(&output);

    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("decoded    2 messages"), "{text}");
    assert!(
        text.contains("1 x message 'D' should be 19 bytes, got 18"),
        "{text}"
    );
    assert!(text.contains("1 x unknown message type 'z'"), "{text}");
}

fn about(kind: u8, len: usize, locate: u16, fields: &[(usize, &[u8])]) -> Vec<u8> {
    let mut m = message(kind, len, 14_400);
    m[1..3].copy_from_slice(&locate.to_be_bytes());
    for &(at, field) in fields {
        m[at..at + field.len()].copy_from_slice(field);
    }
    m
}

fn directory(locate: u16, symbol: &[u8; 8]) -> Vec<u8> {
    about(b'R', 39, locate, &[(11, symbol)])
}

fn add(locate: u16, order: u64, side: u8, shares: u32, price: u32) -> Vec<u8> {
    about(
        b'A',
        36,
        locate,
        &[
            (11, &order.to_be_bytes()),
            (19, &[side]),
            (20, &shares.to_be_bytes()),
            (32, &price.to_be_bytes()),
        ],
    )
}

fn execute(locate: u16, order: u64, shares: u32) -> Vec<u8> {
    about(
        b'E',
        31,
        locate,
        &[(11, &order.to_be_bytes()), (19, &shares.to_be_bytes())],
    )
}

#[test]
fn rebuilds_the_books_and_reports_the_checks() {
    let day = [
        directory(1, b"AAPL    "),
        add(1, 10, b'B', 100, 1_999_900),
        add(1, 11, b'B', 200, 1_999_900),
        add(1, 12, b'S', 400, 2_000_300),
        add(2, 30, b'S', 300, 2_000_200),
        execute(1, 10, 40),
    ];
    let path = save("books.gz", &gzip(&day));
    let output = replay(&path);
    let text = stdout(&output);

    assert_eq!(output.status.code(), Some(0), "{text}");
    for line in [
        "changes    5 book changes, 4 orders left\n",
        "priority   1 of 1 executions first in line (100.00%)\n",
        "locked     0 changes left the best bid equal to the best ask\n",
        "crossed    0 changes left the best bid above the best ask\n",
    ] {
        assert!(text.contains(line), "{text}");
    }
    assert!(!text.contains("refused"), "{text}");
    let state = |text: &str| {
        text.lines()
            .find(|line| line.starts_with("state      "))
            .unwrap()
            .to_owned()
    };
    assert_eq!(state(&text).len(), "state      ".len() + 16);
    assert_eq!(state(&stdout(&replay(&path))), state(&text));
}

#[test]
fn exceptions_and_crossed_books_are_reported_without_failing() {
    let day = [
        directory(1, b"AAPL    "),
        add(1, 1, b'B', 100, 500),
        add(1, 2, b'B', 100, 500),
        execute(1, 2, 1),
        execute(1, 1, 1),
        execute(1, 1, 1),
        add(1, 3, b'S', 100, 500),
        add(1, 4, b'S', 100, 499),
    ];
    let output = replay(&save("exceptions.gz", &gzip(&day)));
    let text = stdout(&output);

    assert_eq!(output.status.code(), Some(0), "{text}");
    for line in [
        "priority   2 of 3 executions first in line (66.66%)\n",
        "           0 more at a better price than the order showed\n",
        "           1 others, first one in AAPL at 04:00:00\n",
        "locked     1 changes left the best bid equal to the best ask, first one in AAPL at 04:00:00\n",
        "crossed    1 changes left the best bid above the best ask, first one in AAPL at 04:00:00\n",
        "stopped    0 changes left either while trading in the stock was stopped\n",
    ] {
        assert!(text.contains(line), "{text}");
    }
}

#[test]
fn a_trade_at_a_better_price_than_shown_has_its_own_line() {
    let better = about(
        b'C',
        36,
        1,
        &[
            (11, &2_u64.to_be_bytes()),
            (19, &1_u32.to_be_bytes()),
            (31, b"Y"),
            (32, &501_u32.to_be_bytes()),
        ],
    );
    let day = [
        add(1, 1, b'B', 100, 500),
        add(1, 2, b'B', 100, 500),
        execute(1, 1, 1),
        better,
    ];
    let text = stdout(&replay(&save("better.gz", &gzip(&day))));
    for line in [
        "priority   1 of 2 executions first in line (50.00%)\n",
        "           1 more at a better price than the order showed\n",
        "           0 others\n",
    ] {
        assert!(text.contains(line), "{text}");
    }
}

#[test]
fn the_state_is_printed_at_the_start_of_each_hour() {
    let order = |order, seconds: u64| {
        let mut m = add(1, order, b'B', 100, 500);
        m[5..11].copy_from_slice(&(seconds * 1_000_000_000).to_be_bytes()[2..]);
        m
    };
    let run = |orders: &[Vec<u8>]| {
        let output = replay(&save(&format!("hours-{}.gz", orders.len()), &gzip(orders)));
        stdout(&output)
    };
    let day = [
        order(1, 14_399),
        order(2, 14_400),
        order(3, 14_401),
        order(4, 25_200),
    ];
    let text = run(&day);
    let hours: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("at "))
        .collect();
    let state = |orders| {
        let text = run(orders);
        let (_, state) = text.split_once("state      ").unwrap();
        state.trim_end().to_owned()
    };
    assert_eq!(
        hours,
        [
            format!("at 04:00   state {}", state(&day[..1])),
            format!("at 07:00   state {}", state(&day[..3])),
        ]
    );
}

#[test]
fn a_message_that_does_not_fit_the_book_fails_the_run_at_the_end() {
    let day = [
        add(7, 1, b'B', 100, 500),
        execute(7, 9, 1),
        execute(7, 9, 1),
        execute(7, 1, 101),
        add(7, 2, b'B', 100, 500),
    ];
    let output = replay(&save("refused.gz", &gzip(&day)));
    let text = stdout(&output);

    assert_eq!(output.status.code(), Some(1), "{text}");
    for line in [
        "changes    2 book changes, 2 orders left\n",
        "priority   0 of 0 executions first in line\n",
        "refused    2 x unknown order\n           first in stock 7 at 04:00:00: order 9 is not in the book\n",
        "refused    1 x too many shares\n",
        "state      ",
    ] {
        assert!(text.contains(line), "{text}");
    }
}

#[test]
fn warns_when_the_file_is_cut_off() {
    let mut bytes = gzip(&[message(b'S', 12, 1)]);
    bytes.truncate(bytes.len() - 4);
    let output = replay(&save("cut.gz", &bytes));

    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("the file is cut off"));
}

#[test]
fn fails_cleanly_without_a_readable_file() {
    let output = replay(Path::new("no-such-file.gz"));
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no-such-file.gz"));

    let output = replay(&save("not-gzip.gz", b"plain text, not gzip"));
    assert_eq!(output.status.code(), Some(1));
    assert!(!output.stderr.is_empty());
}
