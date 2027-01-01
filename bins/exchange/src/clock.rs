use std::fmt;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const SECONDS_IN_A_DAY: u64 = 86_400;
const NANOS_IN_A_SECOND: u64 = 1_000_000_000;
const NANOS_IN_A_DAY: u64 = SECONDS_IN_A_DAY * NANOS_IN_A_SECOND;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Day {
    year: u64,
    month: u64,
    day: u64,
}

impl Day {
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() != 8 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let number: u64 = text.parse().ok()?;
        let day = Self {
            year: number / 10_000,
            month: number / 100 % 100,
            day: number % 100,
        };
        let real = day.year >= 1970
            && (1..=12).contains(&day.month)
            && (1..=31).contains(&day.day)
            && Self::after_1970(day.days_after_1970()) == day;
        real.then_some(day)
    }

    pub(crate) fn numbered(number: u32) -> Option<Self> {
        Self::parse(&format!("{number:08}"))
    }

    pub(crate) fn engine_time(self, stored: u64) -> u64 {
        if stored < NANOS_IN_A_DAY {
            stored
        } else {
            self.time_of_day(stored)
        }
    }

    #[must_use]
    pub fn of(nanos_since_1970: u64) -> Self {
        Self::after_1970(nanos_since_1970 / NANOS_IN_A_DAY)
    }

    #[must_use]
    pub fn number(self) -> u32 {
        u32::try_from(self.year * 10_000 + self.month * 100 + self.day).unwrap_or(u32::MAX)
    }

    pub(crate) fn time_of_day(self, nanos_since_1970: u64) -> u64 {
        nanos_since_1970
            .saturating_sub(self.midnight())
            .min(NANOS_IN_A_DAY - 1)
    }

    fn midnight(self) -> u64 {
        self.days_after_1970().saturating_mul(NANOS_IN_A_DAY)
    }

    fn days_after_1970(self) -> u64 {
        let year = if self.month <= 2 {
            self.year - 1
        } else {
            self.year
        };
        let month_from_march = (self.month + 9) % 12;
        let day_of_year = (153 * month_from_march + 2) / 5 + self.day - 1;
        let years = year % 400;
        let day_of_era = years * 365 + years / 4 - years / 100 + day_of_year;
        year / 400 * 146_097 + day_of_era - 719_468
    }

    fn after_1970(days: u64) -> Self {
        let days = days + 719_468;
        let day_of_era = days % 146_097;
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_from_march = (5 * day_of_year + 2) / 153;
        let month = (month_from_march + 2) % 12 + 1;
        Self {
            year: days / 146_097 * 400 + year_of_era + u64::from(month <= 2),
            month,
            day: day_of_year - (153 * month_from_march + 2) / 5 + 1,
        }
    }
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.number())
    }
}

#[must_use]
pub fn parse_time(text: &str) -> Option<u64> {
    let (date, time) = text.split_once('T')?;
    let (time, millis) = match time.split_once('.') {
        Some((time, millis)) => (time, digits(millis, 3)?),
        None => (time, 0),
    };
    let time = digits(time, 6)?;
    let (hours, minutes, seconds) = (time / 10_000, time / 100 % 100, time % 100);
    if hours > 23 || minutes > 59 || seconds > 59 {
        return None;
    }
    let seconds = hours * 3_600 + minutes * 60 + seconds;
    Day::parse(date)?
        .midnight()
        .checked_add(seconds * NANOS_IN_A_SECOND + millis * 1_000_000)
}

fn digits(text: &str, length: usize) -> Option<u64> {
    let valid = text.len() == length && text.bytes().all(|byte| byte.is_ascii_digit());
    valid.then(|| text.parse().ok()).flatten()
}

pub fn wall_clock() -> impl FnMut() -> u64 + Send {
    since_1970
}

pub fn clock_from(start: u64) -> impl FnMut() -> u64 + Send {
    let began = Instant::now();
    move || {
        let passed = u64::try_from(began.elapsed().as_nanos()).unwrap_or(u64::MAX);
        start.saturating_add(passed)
    }
}

fn since_1970() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(since.as_nanos()).unwrap_or(u64::MAX)
}
