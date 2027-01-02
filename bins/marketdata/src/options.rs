use std::ffi::OsStr;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use openbell_client::Machines;

use crate::viewer::Start;

pub const DEFAULT_PORT: u16 = 7878;

#[derive(Debug, PartialEq, Eq)]
pub struct Arguments {
    pub path: PathBuf,
    pub start: Start,
    pub port: u16,
}

const FEED_PORT: u16 = 7901;

#[derive(Debug, PartialEq, Eq)]
pub struct LiveArguments {
    pub config: PathBuf,
    pub feed: Machines,
    pub port: u16,
}

pub fn parse_live_arguments(mut words: impl Iterator<Item = String>) -> Option<LiveArguments> {
    let mut config = None;
    let mut feed = Machines::from(SocketAddr::from((Ipv4Addr::LOCALHOST, FEED_PORT)));
    let mut port = DEFAULT_PORT;
    while let Some(word) = words.next() {
        match word.as_str() {
            "--config" => config = Some(PathBuf::from(words.next()?)),
            "--feed" => feed = words.next()?.parse().ok()?,
            "--port" => port = words.next()?.parse().ok()?,
            _ => return None,
        }
    }
    Some(LiveArguments {
        config: config?,
        feed,
        port,
    })
}

pub fn parse_arguments(mut words: impl Iterator<Item = String>) -> Option<Arguments> {
    let mut path = None;
    let mut start = Start::FirstOrder;
    let mut port = DEFAULT_PORT;
    while let Some(word) = words.next() {
        match word.as_str() {
            "--from" => start = Start::At(parse_time(&words.next()?)?),
            "--port" => port = words.next()?.parse().ok()?,
            flag if flag.starts_with('-') => return None,
            _ if path.is_none() => path = Some(PathBuf::from(word)),
            _ => return None,
        }
    }
    Some(Arguments {
        path: path?,
        start,
        port,
    })
}

fn parse_time(text: &str) -> Option<u64> {
    let mut parts = text.split(':');
    let hours = two_digits(parts.next()?, 23)?;
    let minutes = two_digits(parts.next()?, 59)?;
    let seconds = parts.next().map_or(Some(0), |part| two_digits(part, 59))?;
    if parts.next().is_some() {
        return None;
    }
    Some((hours * 3_600 + minutes * 60 + seconds) * 1_000_000_000)
}

fn two_digits(text: &str, most: u64) -> Option<u64> {
    let digits = text.len() == 2 && text.bytes().all(|byte| byte.is_ascii_digit());
    let value = text.parse().ok().filter(|&value| value <= most);
    value.filter(|_| digits)
}

#[must_use]
pub fn recording_date(path: &Path) -> Option<String> {
    let name = path.file_name().and_then(OsStr::to_str)?;
    let digits = name.get(..8)?;
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let month: u32 = digits[..2].parse().ok()?;
    let day: u32 = digits[2..4].parse().ok()?;
    let year = &digits[4..];
    let real = (1..=12).contains(&month) && (1..=31).contains(&day) && year.starts_with("20");
    real.then(|| format!("{year}-{month:02}-{day:02}"))
}
