use std::env;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, SystemTime};

use openbell_sequencer::{Entry, Error, Header, Log};

const HEADER: Header = Header {
    trading_day: 20_270_101,
    rules_version: 3,
};
const LOG: &str = "OPENBELL_LOG";
const ROLE: &str = "OPENBELL_ROLE";
const ROUNDS: &str = "OPENBELL_KILL_ROUNDS";

fn open_or_create(path: &Path) -> Log {
    match Log::open(path, HEADER) {
        Err(Error::Io(error)) if error.kind() == ErrorKind::NotFound => {
            Log::create(path, HEADER).unwrap()
        }
        opened => opened.unwrap(),
    }
}

fn bytes_of(number: u64) -> Vec<u8> {
    let length = 1 + (number * 7_919 % 3_000) as usize;
    number
        .to_be_bytes()
        .into_iter()
        .cycle()
        .take(length)
        .collect()
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{line}").unwrap();
    out.flush().unwrap();
}

fn count_and_check(log: &Log) -> u64 {
    let mut entries = log.entries();
    let mut count = 0;
    while let Some(entry) = entries.next_entry().unwrap() {
        count += 1;
        assert_eq!(entry.number, count);
        assert_eq!(entry.time, count);
        assert!(entry.bytes == bytes_of(count), "message {count} changed");
    }
    count
}

#[test]
#[ignore = "run as a child process by the other tests"]
fn child_process() {
    let (Ok(role), Some(path)) = (env::var(ROLE), env::var_os(LOG)) else {
        return;
    };
    let mut log = open_or_create(Path::new(&path));
    if role == "hold" {
        say("ready");
        thread::sleep(Duration::from_secs(60));
        return;
    }
    let mut number = count_and_check(&log);
    loop {
        let size = 1 + number % 97;
        let payloads: Vec<Vec<u8>> = (number + 1..=number + size).map(bytes_of).collect();
        let batch: Vec<Entry<'_>> = (number + 1..)
            .zip(&payloads)
            .map(|(time, bytes)| Entry { time, bytes })
            .collect();
        log.append(1, &batch).unwrap();
        number += size;
        say(&format!("confirmed {number}"));
    }
}

struct Running {
    child: Child,
    lines: Receiver<String>,
}

impl Running {
    fn start(role: &str, path: &Path) -> Self {
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--exact", "child_process", "--ignored", "--nocapture"])
            .env(ROLE, role)
            .env(LOG, path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = channel();
        thread::spawn(move || {
            for line in out.split(b'\n').map_while(Result::ok) {
                if sender
                    .send(String::from_utf8_lossy(&line).into_owned())
                    .is_err()
                {
                    break;
                }
            }
        });
        Self { child, lines }
    }

    fn kill(mut self) -> Vec<String> {
        self.child.kill().unwrap();
        let status = self.child.wait().unwrap();
        assert_eq!(status.code(), None, "the child stopped on its own");
        self.lines.iter().collect()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn scratch() -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("day.log");
    (folder, path)
}

#[test]
fn a_second_process_is_refused_until_the_first_is_gone() {
    let (_folder, path) = scratch();
    let holder = Running::start("hold", &path);
    while !holder
        .lines
        .recv_timeout(Duration::from_secs(30))
        .unwrap()
        .ends_with("ready")
    {}
    assert!(matches!(Log::open(&path, HEADER), Err(Error::Locked)));
    assert!(matches!(
        Log::create(&path, HEADER),
        Err(Error::Io(error)) if error.kind() == ErrorKind::AlreadyExists
    ));
    holder.kill();
    Log::open(&path, HEADER).unwrap();
}

#[test]
fn nothing_confirmed_is_lost_when_the_writing_process_is_killed() {
    let rounds: u32 = env::var(ROUNDS).map_or(12, |rounds| rounds.parse().unwrap());
    let mut pause = u64::from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos(),
    );
    let (mut folder, mut path) = scratch();
    let mut confirmed = 0;
    let mut most = 0;
    for round in 0..rounds {
        if round % 12 == 0 {
            (folder, path) = scratch();
            confirmed = 0;
        }
        let writer = Running::start("write", &path);
        pause = pause
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        thread::sleep(Duration::from_micros((pause >> 33) % 150_000));
        for line in writer.kill() {
            if let Some((_, number)) = line.split_once("confirmed ") {
                confirmed = number.parse().unwrap();
            }
        }
        match Log::open(&path, HEADER) {
            Ok(log) => {
                let found = count_and_check(&log);
                assert!(found >= confirmed, "round {round}: {found} < {confirmed}");
                confirmed = found;
                most = most.max(found);
            }
            Err(Error::Io(error)) if error.kind() == ErrorKind::NotFound => {
                assert_eq!(confirmed, 0, "round {round}: the log vanished");
            }
            Err(error) => panic!("round {round}: {error}"),
        }
    }
    println!("{rounds} kills, up to {most} messages in one log");
    assert!(most > 0, "no round got as far as writing");
    drop(folder);
}
