use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

const SECONDS_IN_A_DAY: u64 = 86_400;
const NANOS_IN_A_SECOND: u64 = 1_000_000_000;
const LATEST_TIME: u64 = (1 << 48) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

    #[must_use]
    pub fn today() -> Self {
        Self::after_1970(since_1970() / NANOS_IN_A_SECOND / SECONDS_IN_A_DAY)
    }

    #[must_use]
    pub fn number(self) -> u32 {
        u32::try_from(self.year * 10_000 + self.month * 100 + self.day).unwrap_or(u32::MAX)
    }

    fn midnight(self) -> u64 {
        (self.days_after_1970() * SECONDS_IN_A_DAY).saturating_mul(NANOS_IN_A_SECOND)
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

pub fn wall_clock(day: Day) -> impl FnMut() -> u64 + Send {
    let midnight = day.midnight();
    move || since_1970().saturating_sub(midnight).min(LATEST_TIME)
}

fn since_1970() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(since.as_nanos()).unwrap_or(u64::MAX)
}
