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
        message(b'D', 19, 2),
        message(b'D', 19, 34_200),
    ];
    let output = replay(&save("complete.gz", &gzip(&day)));
    let text = stdout(&output);

    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(text.contains("S             1\n"), "{text}");
    assert!(text.contains("D             2\n"), "{text}");
    assert!(text.contains("decoded    3 messages"), "{text}");
    assert!(text.contains("last time  09:30:00"), "{text}");
}

#[test]
fn reports_bad_messages_and_keeps_going() {
    let day = [
        message(b'D', 19, 1),
        message(b'D', 18, 2),
        message(b'z', 12, 3),
        message(b'D', 19, 4),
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

#[test]
fn warns_when_the_file_is_cut_off() {
    let mut bytes = gzip(&[message(b'D', 19, 1)]);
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
