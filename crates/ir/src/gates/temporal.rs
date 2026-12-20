//! ISO 8601 dates and wall-clock date-times, as cells carry them.
//!
//! Dates are counted in days and date-times in milliseconds from `1970-01-01T00:00:00`, in the
//! proleptic Gregorian calendar, without a time zone: both Tableau and DAX hold wall-clock
//! values. Years run from 0000 to 9999.
//!
//! Accepted text:
//!
//! | Form | Example |
//! |---|---|
//! | date | `2024-01-31` |
//! | date-time | `2024-01-31T13:45:00`, `2024-01-31 13:45:00`, `2024-01-31T13:45:00.250` |
//! | date-time in UTC | `2024-01-31T13:45:00Z`, read as the wall-clock time it names |
//!
//! Fractions of a second have 1 to 9 digits. Offsets other than `Z` are rejected, because a
//! wall-clock value has no zone and converting would need one.

/// Milliseconds in a day.
pub const MS_PER_DAY: i64 = 86_400_000;

const NANOS_PER_MS: u64 = 1_000_000;

/// A parsed date-time: the day and the time of day in nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTimeParts {
    /// Days from 1970-01-01.
    pub days: i64,
    /// Nanoseconds since midnight, below `86_400 * 10^9`.
    pub nanos: u64,
}

impl DateTimeParts {
    /// Whether the time of day is exactly midnight.
    #[must_use]
    pub const fn is_midnight(self) -> bool {
        self.nanos == 0
    }

    /// Milliseconds from `1970-01-01T00:00:00`, with the fraction rounded half up to the
    /// millisecond (the precision of Tableau's JavaScript dates).
    #[must_use]
    pub const fn millis(self) -> i64 {
        // nanos is below 8.64e13, so the quotient is below 8.64e7 and fits in i64.
        let ms = ((self.nanos + NANOS_PER_MS / 2) / NANOS_PER_MS) as i64;
        self.days * MS_PER_DAY + ms
    }
}

/// Parses `YYYY-MM-DD` into days from 1970-01-01. `None` when the text is not a valid date.
#[must_use]
pub fn parse_date(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = digits(&bytes[0..4])?;
    let month = digits(&bytes[5..7])?;
    let day = digits(&bytes[8..10])?;
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    Some(days_from_civil(i64::from(year), month, day))
}

/// Parses a date-time (see the module documentation). `None` when the text is not valid.
#[must_use]
pub fn parse_date_time(text: &str) -> Option<DateTimeParts> {
    let text = text.strip_suffix('Z').unwrap_or(text);
    let bytes = text.as_bytes();
    if bytes.len() < 19 || !matches!(bytes[10], b'T' | b' ') {
        return None;
    }
    let days = parse_date(text.get(..10)?)?;
    let time = &bytes[11..];
    if time[2] != b':' || time[5] != b':' {
        return None;
    }
    let hour = digits(&time[0..2])?;
    let minute = digits(&time[3..5])?;
    let second = digits(&time[6..8])?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let fraction = &time[8..];
    let mut sub_nanos = 0_u64;
    if !fraction.is_empty() {
        let digits_part = fraction.strip_prefix(b".")?;
        if digits_part.is_empty() || digits_part.len() > 9 {
            return None;
        }
        let mut scale = 100_000_000_u64;
        for byte in digits_part {
            if !byte.is_ascii_digit() {
                return None;
            }
            sub_nanos += u64::from(byte - b'0') * scale;
            scale /= 10;
        }
    }
    let seconds = u64::from(hour) * 3600 + u64::from(minute) * 60 + u64::from(second);
    Some(DateTimeParts {
        days,
        nanos: seconds * 1_000_000_000 + sub_nanos,
    })
}

/// Formats days from 1970-01-01 as `YYYY-MM-DD`.
#[must_use]
pub fn format_date(days: i64) -> String {
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Formats milliseconds from `1970-01-01T00:00:00` as `YYYY-MM-DDTHH:MM:SS`, with `.fff` when
/// the milliseconds are not zero.
#[must_use]
pub fn format_date_time(ms: i64) -> String {
    let days = ms.div_euclid(MS_PER_DAY);
    let of_day = ms.rem_euclid(MS_PER_DAY);
    let (hour, minute) = (of_day / 3_600_000, of_day / 60_000 % 60);
    let (second, milli) = (of_day / 1000 % 60, of_day % 1000);
    let date = format_date(days);
    if milli == 0 {
        format!("{date}T{hour:02}:{minute:02}:{second:02}")
    } else {
        format!("{date}T{hour:02}:{minute:02}:{second:02}.{milli:03}")
    }
}

fn digits(bytes: &[u8]) -> Option<u32> {
    bytes.iter().try_fold(0_u32, |acc, byte| {
        byte.is_ascii_digit()
            .then(|| acc * 10 + u32::from(byte - b'0'))
    })
}

const fn is_leap(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

const fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

// Howard Hinnant's algorithms for the proleptic Gregorian calendar.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_from_march = i64::from((month + 9) % 12);
    let day_of_year = (153 * month_from_march + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip_across_the_calendar() {
        assert_eq!(parse_date("1970-01-01"), Some(0));
        assert_eq!(parse_date("1969-12-31"), Some(-1));
        assert_eq!(parse_date("2000-03-01"), Some(11_017));
        for text in [
            "0000-01-01",
            "0000-02-29",
            "1600-02-29",
            "1900-02-28",
            "2024-02-29",
            "9999-12-31",
        ] {
            let days = parse_date(text).unwrap();
            assert_eq!(format_date(days), text);
        }
        let mut previous = parse_date("1899-12-31").unwrap();
        for day in 0..200_000 {
            let text = format_date(previous + 1);
            let parsed = parse_date(&text).unwrap();
            assert_eq!(parsed, previous + 1, "day {day}: {text}");
            previous = parsed;
        }
    }

    #[test]
    fn invalid_dates_are_rejected() {
        for text in [
            "2023-02-29",
            "1900-02-29",
            "2024-13-01",
            "2024-00-10",
            "2024-04-31",
            "2024-1-01",
            "2024/01/01",
            "20240101",
            "2024-01-01T00:00:00",
            "",
        ] {
            assert_eq!(parse_date(text), None, "{text}");
        }
    }

    #[test]
    fn date_times_parse_with_fractions_and_utc_suffix() {
        let parts = parse_date_time("2024-01-31T13:45:00").unwrap();
        assert_eq!(parts.days, parse_date("2024-01-31").unwrap());
        assert_eq!(parts.nanos, (13 * 3600 + 45 * 60) * 1_000_000_000);
        assert_eq!(parse_date_time("2024-01-31 13:45:00"), Some(parts));
        assert_eq!(parse_date_time("2024-01-31T13:45:00Z"), Some(parts));
        let fraction = parse_date_time("2024-01-31T00:00:00.25").unwrap();
        assert_eq!(fraction.nanos, 250_000_000);
        assert!(!fraction.is_midnight());
        assert!(
            parse_date_time("2024-01-31T00:00:00.000")
                .unwrap()
                .is_midnight()
        );
        let ms = parse_date_time("1970-01-01T00:00:00.0004999").unwrap();
        assert_eq!(ms.millis(), 0);
        let ms = parse_date_time("1970-01-01T00:00:00.0005").unwrap();
        assert_eq!(ms.millis(), 1);
        for text in [
            "2024-01-31T24:00:00",
            "2024-01-31T12:60:00",
            "2024-01-31T12:00:60",
            "2024-01-31T12:00",
            "2024-01-31T12:00:00.",
            "2024-01-31T12:00:00.1234567890",
            "2024-01-31T12:00:00+01:00",
            "2024-01-31X12:00:00",
        ] {
            assert_eq!(parse_date_time(text), None, "{text}");
        }
    }

    #[test]
    fn date_times_format_canonically() {
        let ms = parse_date_time("2024-01-31T13:45:07.120").unwrap().millis();
        assert_eq!(format_date_time(ms), "2024-01-31T13:45:07.120");
        let ms = parse_date_time("1969-12-31 23:59:59").unwrap().millis();
        assert_eq!(format_date_time(ms), "1969-12-31T23:59:59");
        assert_eq!(format_date_time(0), "1970-01-01T00:00:00");
    }
}
