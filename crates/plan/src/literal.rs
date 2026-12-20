//! Literal text: the one reading of numbers, dates and times that the translator writes into
//! the plan and both emitters accept.
//!
//! A plan literal is text ([`rfm_ir::plan::Literal`]) in a fixed, locale-independent form:
//!
//! - a real is `-?digits[.digits][e-?digits]` and finite, as Rust's shortest round-trip
//!   formatting writes it ([`format_real`]);
//! - a date is `YYYY-MM-DD`, a real calendar date (month 1 to 12, the day within the month,
//!   leap years included), years 0001 to 9999;
//! - a time is `HH:MM:SS` with hours below 24 and minutes and seconds below 60.
//!
//! Each emitter checks the text again with these functions before writing it, because a plan
//! can come from elsewhere than the translator (a parameter value, a hand-edited plan), and
//! refuses anything else rather than letting the engine read it in some other way.

/// Formats a finite real so that both engines read it back exactly: Rust's shortest
/// round-trip form, with `.0` appended when it has neither a point nor an exponent.
pub(crate) fn format_real(v: f64) -> String {
    let s = format!("{v:?}");
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}

/// The value of a real literal in the plan's form, when it is one and is finite.
pub(crate) fn real(text: &str) -> Option<f64> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e.strip_prefix('-').unwrap_or(e))),
        None => (unsigned, None),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (mantissa, None),
    };
    let well_formed = digits(whole) && fraction.is_none_or(digits) && exponent.is_none_or(digits);
    if !well_formed {
        return None;
    }
    text.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// The year, month and day of a date in the plan's form (`YYYY-MM-DD`), when it is a real
/// calendar date between 0001-01-01 and 9999-12-31.
pub(crate) fn date(text: &str) -> Option<(u32, u32, u32)> {
    let b = text.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let year = number(text.get(0..4)?)?;
    let month = number(text.get(5..7)?)?;
    let day = number(text.get(8..10)?)?;
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    (year >= 1 && (1..=days).contains(&day)).then_some((year, month, day))
}

/// The hours, minutes and seconds of a time in the plan's form (`HH:MM:SS`), when each is in
/// range.
pub(crate) fn time(text: &str) -> Option<(u32, u32, u32)> {
    let b = text.as_bytes();
    if b.len() != 8 || b[2] != b':' || b[5] != b':' {
        return None;
    }
    let hour = number(text.get(0..2)?)?;
    let minute = number(text.get(3..5)?)?;
    let second = number(text.get(6..8)?)?;
    (hour < 24 && minute < 60 && second < 60).then_some((hour, minute, second))
}

/// Days from 1970-01-01 to a date of the proleptic Gregorian calendar (H. Hinnant's
/// `days_from_civil`).
pub(crate) const fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = month as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date `days` after 1970-01-01, as (year, month, day) (H. Hinnant's `civil_from_days`).
pub(crate) const fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

/// Year, month and day, or hours, minutes and seconds.
pub(crate) type Triple = (u32, u32, u32);

/// The date and time of a date-time in the plan's form (`YYYY-MM-DDTHH:MM:SS`).
pub(crate) fn date_time(text: &str) -> Option<(Triple, Triple)> {
    let (d, t) = text.split_once('T')?;
    Some((date(d)?, time(t)?))
}

/// The canonical text of a real literal: its value written by [`format_real`], so that an
/// emitter never passes on text it has not formed itself (a long or oddly written number
/// that one engine might read as a different type or value).
pub(crate) fn canonical_real(text: &str) -> Option<String> {
    real(text).map(format_real)
}

/// A finite real in plain decimal notation, without an exponent: the digits of its shortest
/// round-trip form with the point moved, for engines that do not read exponents.
pub(crate) fn plain_decimal(v: f64) -> String {
    let text = format_real(v);
    let Some((mantissa, exponent)) = text.split_once('e') else {
        return text;
    };
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    let exponent: i64 = exponent.parse().unwrap_or_default();
    // The position of the decimal point counted from the start of `digits`.
    let point = i64::try_from(whole.len()).unwrap_or_default() + exponent;
    let digits_len = i64::try_from(digits.len()).unwrap_or_default();
    let (int_part, frac_part) = if point <= 0 {
        let zeros = "0".repeat(usize::try_from(-point).unwrap_or_default());
        ("0".to_owned(), format!("{zeros}{digits}"))
    } else if point >= digits_len {
        let zeros = "0".repeat(usize::try_from(point - digits_len).unwrap_or_default());
        (format!("{digits}{zeros}"), String::new())
    } else {
        let at = usize::try_from(point).unwrap_or_default();
        (digits[..at].to_owned(), digits[at..].to_owned())
    };
    let frac_part = frac_part.trim_end_matches('0');
    let frac_part = if frac_part.is_empty() { "0" } else { frac_part };
    format!("{sign}{int_part}.{frac_part}")
}

fn number(digits: &str) -> Option<u32> {
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reals_round_trip_in_one_form() {
        for v in [
            0.0,
            -0.0,
            1.0,
            0.1,
            0.3 + 0.000_000_000_000_000_04,
            1e-7,
            1e16,
            1.5e300,
        ] {
            let text = format_real(v);
            assert_eq!(real(&text).map(f64::to_bits), Some(v.to_bits()), "{text}");
        }
        assert_eq!(format_real(2.0), "2.0");
        assert_eq!(format_real(1e-7), "1e-7");
    }

    #[test]
    fn reals_outside_the_form_are_refused() {
        for text in [
            "", "-", "inf", "-inf", "NaN", "infinity", "+1", ".5", "5.", "1e", "1e+5", "1,5",
            "1_000", " 1", "1 ", "0x10", "1e999", "١٢", "1.5D",
        ] {
            assert_eq!(real(text), None, "{text:?}");
        }
        assert_eq!(real("-12.5e-3"), Some(-0.0125));
    }

    #[test]
    fn plain_decimals_keep_the_value() {
        for (v, text) in [
            (1e-7, "0.0000001"),
            (-1.25e-5, "-0.0000125"),
            (1e16, "10000000000000000.0"),
            (1.2345678901234568e20, "123456789012345680000.0"),
            (0.5, "0.5"),
            (-0.0, "-0.0"),
            (3.0, "3.0"),
        ] {
            assert_eq!(plain_decimal(v), text);
            assert_eq!(text.parse::<f64>().map(f64::to_bits), Ok(v.to_bits()));
        }
        let tiny = plain_decimal(5e-324);
        assert_eq!(tiny.parse::<f64>(), Ok(5e-324));
        assert!(!tiny.contains('e'));
        assert_eq!(canonical_real("1.50"), Some("1.5".to_owned()));
        assert_eq!(canonical_real("1e400"), None);
    }

    #[test]
    fn dates_are_calendar_dates() {
        assert_eq!(date("2024-02-29"), Some((2024, 2, 29)));
        assert_eq!(date("2000-02-29"), Some((2000, 2, 29)));
        assert_eq!(date("0001-01-01"), Some((1, 1, 1)));
        for text in [
            "2023-02-29",
            "1900-02-29",
            "2021-13-01",
            "2021-00-10",
            "2021-04-31",
            "2021-01-00",
            "0000-01-01",
            "2021-1-01",
            "2021/01/01",
            "+021-01-01",
            "2021-01-0'",
            "２０２１-01-01",
        ] {
            assert_eq!(date(text), None, "{text:?}");
        }
    }

    #[test]
    fn times_are_in_range() {
        assert_eq!(time("23:59:59"), Some((23, 59, 59)));
        for text in [
            "24:00:00",
            "12:60:00",
            "12:00:60",
            "1:00:00",
            "12:00",
            "12:00:00.5",
        ] {
            assert_eq!(time(text), None, "{text:?}");
        }
        assert_eq!(
            date_time("2021-03-04T05:06:07"),
            Some(((2021, 3, 4), (5, 6, 7)))
        );
        assert_eq!(date_time("2021-03-04 05:06:07"), None);
    }
}
