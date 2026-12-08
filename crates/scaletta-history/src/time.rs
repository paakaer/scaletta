//! The little date arithmetic the history needs, without a date library.
//!
//! Everything is in UTC, and a moment is a count of milliseconds since the
//! start of 1970, which is how the database stores when a track was played.

/// Milliseconds in a day.
pub const DAY_MS: i64 = 24 * 60 * 60 * 1000;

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
