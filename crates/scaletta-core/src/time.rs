//! The little date arithmetic scaletta needs, without a date library.
//!
//! Everything is in UTC. A moment is a count of milliseconds since the start
//! of 1970, which is how the listening history stores when a track was played.

use std::fmt;
use std::str::FromStr;

/// Milliseconds in a day.
pub const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// A calendar month, such as December 2026. Written `2026-12`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct YearMonth {
    pub year: i64,
    /// 1 for January up to 12 for December.
    pub month: u32,
}

impl YearMonth {
    /// The month a moment falls in. `unix_secs` is seconds since 1970.
    pub fn containing(unix_secs: u64) -> Self {
        let days = i64::try_from(unix_secs / 86_400).unwrap_or(i64::MAX / 2);
        let (year, month, _day) = civil_from_days(days);
        YearMonth { year, month }
    }

    /// The month before this one.
    pub fn previous(self) -> Self {
        if self.month == 1 {
            YearMonth {
                year: self.year - 1,
                month: 12,
            }
        } else {
            YearMonth {
                year: self.year,
                month: self.month - 1,
            }
        }
    }

    /// The month after this one.
    pub fn next(self) -> Self {
        if self.month == 12 {
            YearMonth {
                year: self.year + 1,
                month: 1,
            }
        } else {
            YearMonth {
                year: self.year,
                month: self.month + 1,
            }
        }
    }

    /// The first moment of the month, in milliseconds since 1970.
    pub fn start_ms(self) -> i64 {
        month_start_ms(self.year, self.month)
    }
}

impl fmt::Display for YearMonth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{:02}", self.year, self.month)
    }
}

/// Reads a month written as `2026-12`.
impl FromStr for YearMonth {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bad = || {
            format!("{text:?} is not a month; write it as a year and month, for example 2026-12")
        };
        let (year, month) = text.trim().split_once('-').ok_or_else(bad)?;
        let year: i64 = number(year, 4).ok_or_else(bad)?;
        let month: u32 = number(month, 2).ok_or_else(bad)?;
        if !(1..=12).contains(&month) {
            return Err(bad());
        }
        Ok(YearMonth { year, month })
    }
}

/// A moment written out in UTC, for example `2026-12-08 19:04 UTC`.
/// `unix_secs` is seconds since 1970.
pub fn format_utc(unix_secs: u64) -> String {
    let days = i64::try_from(unix_secs / 86_400).unwrap_or(i64::MAX / 2);
    let (year, month, day) = civil_from_days(days);
    let seconds_today = unix_secs % 86_400;
    format!(
        "{year}-{month:02}-{day:02} {:02}:{:02} UTC",
        seconds_today / 3_600,
        seconds_today % 3_600 / 60
    )
}

/// The date that lies `days` days after 1970-01-01, as year, month and day.
///
/// The reverse of [`days_from_civil`], also by Howard Hinnant.
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    // The arithmetic keeps both within 1..=31, so the conversions cannot fail.
    (
        year,
        u32::try_from(month).unwrap_or(1),
        u32::try_from(day).unwrap_or(1),
    )
}

/// Days from 1970-01-01 to the given date, which may be before 1970.
///
/// This is Howard Hinnant's `days_from_civil`. It shifts the year to start
/// in March, so the leap day falls at the end and the months before it have
/// a fixed pattern of lengths.
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_from_march = (i64::from(month) + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The first moment of a month, in milliseconds since 1970.
pub fn month_start_ms(year: i64, month: u32) -> i64 {
    days_from_civil(year, month, 1) * DAY_MS
}

/// Reads a timestamp the way Spotify writes it: `2026-12-08T19:04:11.123Z`,
/// with or without the fraction. Returns milliseconds since 1970, or `None`
/// when the text is not in that form.
pub fn parse_timestamp_ms(text: &str) -> Option<i64> {
    let text = text.strip_suffix('Z')?;
    let (date, time) = text.split_once('T')?;

    let mut date_parts = date.split('-');
    let year: i64 = number(date_parts.next()?, 4)?;
    let month: u32 = number(date_parts.next()?, 2)?;
    let day: u32 = number(date_parts.next()?, 2)?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let (clock, fraction) = match time.split_once('.') {
        Some((clock, fraction)) => (clock, Some(fraction)),
        None => (time, None),
    };
    let mut clock_parts = clock.split(':');
    let hour: i64 = number(clock_parts.next()?, 2)?;
    let minute: i64 = number(clock_parts.next()?, 2)?;
    let second: i64 = number(clock_parts.next()?, 2)?;
    if clock_parts.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }

    // Keep the first three digits of the fraction: the milliseconds.
    let millis: i64 = match fraction {
        None => 0,
        Some(digits) if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => {
            let padded = format!("{digits:0<3}");
            padded[..3].parse().ok()?
        }
        Some(_) => return None,
    };

    let days = days_from_civil(year, month, day);
    Some(days * DAY_MS + ((hour * 60 + minute) * 60 + second) * 1000 + millis)
}

/// Reads a release date the way Spotify writes it: `2026-12-08`, or only
/// `2026-12` or `2026` when it knows no more. Returns days since 1970, taking
/// the first day of the month or year when the day is not given.
pub fn parse_date_days(text: &str) -> Option<i64> {
    let mut parts = text.split('-');
    let year: i64 = number(parts.next()?, 4)?;
    let month: u32 = parts.next().map_or(Some(1), |part| number(part, 2))?;
    let day: u32 = parts.next().map_or(Some(1), |part| number(part, 2))?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days_from_civil(year, month, day))
}

/// Parses `text` as a number written with exactly `width` digits.
fn number<T: std::str::FromStr>(text: &str, width: usize) -> Option<T> {
    if text.len() == width && text.bytes().all(|b| b.is_ascii_digit()) {
        text.parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_release_dates_of_any_precision() {
        assert_eq!(parse_date_days("1970-01-02"), Some(1));
        assert_eq!(
            parse_date_days("2026-12-08"),
            Some(days_from_civil(2026, 12, 8))
        );
        assert_eq!(
            parse_date_days("2026-12"),
            Some(days_from_civil(2026, 12, 1))
        );
        assert_eq!(parse_date_days("2026"), Some(days_from_civil(2026, 1, 1)));
        assert_eq!(parse_date_days("2026-13-01"), None);
        assert_eq!(parse_date_days("yesterday"), None);
    }

    #[test]
    fn counts_days_from_1970() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(1970, 1, 2), 1);
        assert_eq!(days_from_civil(1969, 12, 31), -1);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        // 2024 is a leap year: 29 February exists, and March starts a day later.
        assert_eq!(
            days_from_civil(2024, 3, 1) - days_from_civil(2024, 2, 28),
            2
        );
        assert_eq!(
            days_from_civil(2026, 3, 1) - days_from_civil(2026, 2, 28),
            1
        );
    }

    #[test]
    fn turns_day_counts_back_into_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(11_017), (2000, 3, 1));
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
        // Every day of a few years survives the round trip.
        for days in days_from_civil(2023, 1, 1)..days_from_civil(2028, 1, 1) {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
    }

    #[test]
    fn months_know_their_neighbours_and_their_names() {
        let december = YearMonth {
            year: 2026,
            month: 12,
        };
        assert_eq!(december.to_string(), "2026-12");
        assert_eq!(december.previous().to_string(), "2026-11");
        assert_eq!(december.next().to_string(), "2027-01");
        assert_eq!(december.next().previous(), december);
        assert_eq!("2026-12".parse(), Ok(december));
        assert_eq!(
            Some(december.start_ms()),
            parse_timestamp_ms("2026-12-01T00:00:00Z")
        );
        for text in ["2026", "2026-13", "2026-00", "26-12", "2026-1", "december"] {
            assert!(text.parse::<YearMonth>().is_err(), "{text}");
        }
    }

    #[test]
    fn writes_a_moment_out_in_utc() {
        assert_eq!(format_utc(1_796_756_651), "2026-12-08 19:04 UTC");
        assert_eq!(format_utc(0), "1970-01-01 00:00 UTC");
    }

    #[test]
    fn finds_the_month_a_moment_is_in() {
        // 1,796,756,651 seconds after 1970 is 2026-12-08T19:04:11Z.
        let month = YearMonth::containing(1_796_756_651);
        assert_eq!(month.to_string(), "2026-12");
        assert_eq!(YearMonth::containing(0).to_string(), "1970-01");
    }

    #[test]
    fn reads_spotifys_timestamps() {
        // 2026-12-08T19:04:11Z is 1,796,756,651 seconds after 1970.
        assert_eq!(
            parse_timestamp_ms("2026-12-08T19:04:11.123Z"),
            Some(1_796_756_651_123)
        );
        assert_eq!(
            parse_timestamp_ms("2026-12-08T19:04:11Z"),
            Some(1_796_756_651_000)
        );
        // A shorter or longer fraction still means the same thing.
        assert_eq!(
            parse_timestamp_ms("2026-12-08T19:04:11.5Z"),
            Some(1_796_756_651_500)
        );
        assert_eq!(
            parse_timestamp_ms("2026-12-08T19:04:11.123456Z"),
            Some(1_796_756_651_123)
        );
        assert_eq!(parse_timestamp_ms("1970-01-01T00:00:00.000Z"), Some(0));
    }

    #[test]
    fn refuses_anything_else() {
        for text in [
            "",
            "2026-12-08",
            "2026-12-08T19:04:11",
            "2026-12-08 19:04:11Z",
            "2026-13-08T19:04:11Z",
            "2026-12-08T24:04:11Z",
            "2026-12-08T19:04Z",
            "2026-12-08T19:04:11.Z",
            "2026-12-08T19:04:11.12xZ",
            "26-12-08T19:04:11Z",
            "2026-12-08T19:04:11+01:00",
        ] {
            assert_eq!(parse_timestamp_ms(text), None, "{text:?}");
        }
    }

    #[test]
    fn months_start_at_midnight_on_the_first() {
        assert_eq!(
            Some(month_start_ms(2026, 12)),
            parse_timestamp_ms("2026-12-01T00:00:00Z")
        );
        assert_eq!(
            month_start_ms(2027, 1) - month_start_ms(2026, 12),
            31 * DAY_MS
        );
    }
}
