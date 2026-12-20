//! Reading the value of date literals.
//!
//! Tableau accepts many date formats between `#` signs, some of which depend on the locale of
//! the author (`#3/4/2024#` is March 4 in the United States and April 3 elsewhere). Only the
//! forms with a single reading get a value:
//!
//! - ISO: `YYYY-MM-DD`, optionally followed by a space or `T` and `HH:MM` or `HH:MM:SS`;
//! - English month names, full or abbreviated to three letters: `January 31, 2024` or
//!   `Jan 31, 2024`, optionally followed by `H:MM[:SS]` and `AM` or `PM` (or a 24-hour time).
//!
//! Everything else is kept as written, without a value.

use rfm_ir::calc::{DateValue, TimeOfDay};

/// The outcome of reading a date literal's text (without the `#` signs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DateReading {
    /// A recognized form naming a real date.
    Value(DateValue),
    /// A recognized form that does not name a real date or time.
    Invalid,
    /// Not a recognized form.
    Unrecognized,
}

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

pub(crate) fn read(text: &str) -> DateReading {
    let text = text.trim();
    let parsed = read_iso(text).or_else(|| read_english(text));
    match parsed {
        None => DateReading::Unrecognized,
        Some(Some(value)) => DateReading::Value(value),
        Some(None) => DateReading::Invalid,
    }
}

/// Parses a run of 1 to `max` ASCII digits.
fn number(text: &str, min: usize, max: usize) -> Option<u32> {
    if text.len() < min || text.len() > max || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// `Some(None)` means the shape is recognized but the value is not a real date.
fn read_iso(text: &str) -> Option<Option<DateValue>> {
    let (date, time) = match text.find([' ', 'T']) {
        Some(i) => (&text[..i], Some(text[i + 1..].trim_start())),
        None => (text, None),
    };
    let mut parts = date.split('-');
    let year = number(parts.next()?, 4, 4)?;
    let month = number(parts.next()?, 1, 2)?;
    let day = number(parts.next()?, 1, 2)?;
    if parts.next().is_some() {
        return None;
    }
    let time = match time {
        None => None,
        Some(time) => Some(read_time(time, false)?),
    };
    Some(make(year, month, day, time))
}

fn read_english(text: &str) -> Option<Option<DateValue>> {
    let (month_name, rest) = text.split_once(' ')?;
    let month_name = month_name.to_ascii_lowercase();
    let month = MONTHS.iter().position(|full| {
        *full == month_name || (month_name.len() == 3 && full.starts_with(&month_name))
    })?;
    let (day, rest) = rest.trim_start().split_once(',')?;
    let rest = rest.trim_start();
    let (year, time) = match rest.split_once(' ') {
        Some((year, time)) => (year, Some(time.trim())),
        None => (rest, None),
    };
    let day = number(day.trim(), 1, 2)?;
    let year = number(year, 4, 4)?;
    let time = match time {
        None => None,
        Some(time) => Some(read_time(time, true)?),
    };
    // `position` is below 12.
    let month = u32::try_from(month + 1).ok()?;
    Some(make(year, month, day, time))
}

/// `Some(None)` is a recognized time that is out of range.
fn read_time(text: &str, allow_meridiem: bool) -> Option<Option<TimeOfDay>> {
    let (clock, meridiem) = match text.rsplit_once(' ') {
        Some((clock, suffix)) if allow_meridiem => {
            let suffix = suffix.to_ascii_uppercase();
            match suffix.as_str() {
                "AM" => (clock.trim_end(), Some(false)),
                "PM" => (clock.trim_end(), Some(true)),
                _ => return None,
            }
        }
        Some(_) => return None,
        None => (text, None),
    };
    let mut parts = clock.split(':');
    let hour = number(parts.next()?, 1, 2)?;
    let minute = number(parts.next()?, 2, 2)?;
    let second = match parts.next() {
        Some(second) => number(second, 2, 2)?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    let hour = match meridiem {
        None if hour <= 23 => Some(hour),
        Some(pm) if (1..=12).contains(&hour) => Some(hour % 12 + if pm { 12 } else { 0 }),
        _ => None,
    };
    let valid = hour.filter(|_| minute <= 59 && second <= 59);
    Some(valid.and_then(|hour| {
        Some(TimeOfDay {
            hour: u8::try_from(hour).ok()?,
            minute: u8::try_from(minute).ok()?,
            second: u8::try_from(second).ok()?,
        })
    }))
}

fn make(year: u32, month: u32, day: u32, time: Option<Option<TimeOfDay>>) -> Option<DateValue> {
    let time = match time {
        None => None,
        Some(time) => Some(time?),
    };
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if day == 0 || day > days_in_month {
        return None;
    }
    Some(DateValue {
        year: i32::try_from(year).ok()?,
        month: u8::try_from(month).ok()?,
        day: u8::try_from(day).ok()?,
        time,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i32, month: u8, day: u8) -> DateValue {
        DateValue {
            year,
            month,
            day,
            time: None,
        }
    }

    fn at(value: DateValue, hour: u8, minute: u8, second: u8) -> DateValue {
        DateValue {
            time: Some(TimeOfDay {
                hour,
                minute,
                second,
            }),
            ..value
        }
    }

    #[test]
    fn reads_iso_dates_and_times() {
        assert_eq!(read("2024-01-31"), DateReading::Value(date(2024, 1, 31)));
        assert_eq!(read(" 2024-1-5 "), DateReading::Value(date(2024, 1, 5)));
        assert_eq!(
            read("2024-01-31 13:05:09"),
            DateReading::Value(at(date(2024, 1, 31), 13, 5, 9))
        );
        assert_eq!(
            read("2024-01-31T07:30"),
            DateReading::Value(at(date(2024, 1, 31), 7, 30, 0))
        );
    }

    #[test]
    fn reads_english_dates_and_times() {
        assert_eq!(
            read("August 22, 2005"),
            DateReading::Value(date(2005, 8, 22))
        );
        assert_eq!(read("aug 22, 2005"), DateReading::Value(date(2005, 8, 22)));
        assert_eq!(
            read("January 23, 1972 12:32:00 AM"),
            DateReading::Value(at(date(1972, 1, 23), 0, 32, 0))
        );
        assert_eq!(
            read("January 23, 1972 12:32 PM"),
            DateReading::Value(at(date(1972, 1, 23), 12, 32, 0))
        );
        assert_eq!(
            read("January 23, 1972 1:02:03 pm"),
            DateReading::Value(at(date(1972, 1, 23), 13, 2, 3))
        );
    }

    #[test]
    fn rejects_impossible_dates() {
        assert_eq!(read("2023-02-29"), DateReading::Invalid);
        assert_eq!(read("2024-02-29"), DateReading::Value(date(2024, 2, 29)));
        assert_eq!(read("1900-02-29"), DateReading::Invalid);
        assert_eq!(read("2000-02-29"), DateReading::Value(date(2000, 2, 29)));
        assert_eq!(read("2024-13-01"), DateReading::Invalid);
        assert_eq!(read("2024-01-01 24:00"), DateReading::Invalid);
        assert_eq!(read("March 1, 2024 13:00 PM"), DateReading::Invalid);
    }

    #[test]
    fn leaves_locale_dependent_forms_alone() {
        for text in [
            "3/25/1986",
            "25.03.1986",
            "1986",
            "Marc 1, 2024",
            "2024-01-01 noon",
            "",
        ] {
            assert_eq!(read(text), DateReading::Unrecognized, "{text}");
        }
    }
}
