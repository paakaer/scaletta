use std::fmt;

use crate::error::{Error, Result};
use scaletta_core::{DAY_MS, month_start_ms};

/// The stretch of time a report covers. Everything is counted in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    /// Everything on record.
    All,
    /// The last so many days, up to now.
    LastDays(u32),
    /// One calendar month.
    Month { year: i64, month: u32 },
    /// One calendar year.
    Year(i64),
}

impl Period {
    /// Reads a month written as `2026-12`.
    pub fn month(text: &str) -> Result<Self> {
        let bad = || Error::BadMonth(text.to_string());
        let (year, month) = text.trim().split_once('-').ok_or_else(bad)?;
        if year.len() != 4 || month.len() != 2 {
            return Err(bad());
        }
        let year: i64 = year.parse().map_err(|_| bad())?;
        let month: u32 = month.parse().map_err(|_| bad())?;
        if !(1..=12).contains(&month) {
            return Err(bad());
        }
        Ok(Period::Month { year, month })
    }

    /// Reads a year written as `2026`.
    pub fn year(text: &str) -> Result<Self> {
        let trimmed = text.trim();
        if trimmed.len() != 4 {
            return Err(Error::BadYear(text.to_string()));
        }
        trimmed
            .parse()
            .map(Period::Year)
            .map_err(|_| Error::BadYear(text.to_string()))
    }

    /// The period as a range of milliseconds since 1970: from the first
    /// value up to, but not including, the second.
    pub fn range_ms(&self, now_ms: i64) -> (i64, i64) {
        match *self {
            Period::All => (i64::MIN, i64::MAX),
            Period::LastDays(days) => (now_ms - i64::from(days) * DAY_MS, i64::MAX),
            Period::Month { year, month } => {
                let (next_year, next_month) = if month == 12 {
                    (year + 1, 1)
                } else {
                    (year, month + 1)
                };
                (
                    month_start_ms(year, month),
                    month_start_ms(next_year, next_month),
                )
            }
            Period::Year(year) => (month_start_ms(year, 1), month_start_ms(year + 1, 1)),
        }
    }
}

/// How the period is named in a report's heading.
impl fmt::Display for Period {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Period::All => write!(f, "All time"),
            Period::LastDays(1) => write!(f, "The last day"),
            Period::LastDays(days) => write!(f, "The last {days} days"),
            Period::Month { year, month } => write!(f, "{year}-{month:02}"),
            Period::Year(year) => write!(f, "{year}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scaletta_core::parse_timestamp_ms;

    fn at(text: &str) -> i64 {
        parse_timestamp_ms(text).unwrap()
    }

    #[test]
    fn reads_months_and_years() {
        assert_eq!(
            Period::month("2026-12").unwrap(),
            Period::Month {
                year: 2026,
                month: 12
            }
        );
        assert_eq!(Period::year(" 2026 ").unwrap(), Period::Year(2026));

        for text in ["2026", "2026-13", "2026-00", "26-12", "2026-1", "december"] {
            assert!(
                matches!(Period::month(text), Err(Error::BadMonth(_))),
                "{text}"
            );
        }
        for text in ["26", "20267", "next", "2026-12"] {
            assert!(
                matches!(Period::year(text), Err(Error::BadYear(_))),
                "{text}"
            );
        }
    }

    #[test]
    fn a_month_runs_from_its_first_moment_to_the_next_months() {
        let (from, to) = Period::month("2026-12").unwrap().range_ms(0);
        assert_eq!(from, at("2026-12-01T00:00:00Z"));
        assert_eq!(to, at("2027-01-01T00:00:00Z"));

        // February of a leap year has 29 days.
        let (from, to) = Period::month("2024-02").unwrap().range_ms(0);
        assert_eq!(to - from, 29 * DAY_MS);
    }

    #[test]
    fn a_year_runs_from_january_to_january() {
        let (from, to) = Period::Year(2026).range_ms(0);
        assert_eq!(from, at("2026-01-01T00:00:00Z"));
        assert_eq!(to, at("2027-01-01T00:00:00Z"));
    }

    #[test]
    fn last_days_count_back_from_now() {
        let now = at("2026-12-08T12:00:00Z");
        let (from, to) = Period::LastDays(7).range_ms(now);
        assert_eq!(from, at("2026-12-01T12:00:00Z"));
        assert_eq!(to, i64::MAX);
    }

    #[test]
    fn names_itself_for_a_heading() {
        assert_eq!(Period::All.to_string(), "All time");
        assert_eq!(Period::LastDays(30).to_string(), "The last 30 days");
        assert_eq!(Period::month("2026-03").unwrap().to_string(), "2026-03");
        assert_eq!(Period::Year(2026).to_string(), "2026");
    }
}
