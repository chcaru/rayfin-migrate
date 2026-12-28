//! Values Tableau writes as text: member literals of color, shape and order assignments, and
//! fixed axis bounds.

use rfm_ir::app::AxisBound;
use serde_json::Value;

/// A member literal: a JSON value, or a date as an ISO timestamp without zone.
#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    /// A string, number, boolean or null.
    Value(Value),
    /// A date or date-time, as `YYYY-MM-DDTHH:MM:SS`.
    Date(String),
}

impl Literal {
    /// The member as the assembly input carries it: a boolean as the text the app's rows hold
    /// (see [`Self::member_key`]).
    #[must_use]
    pub fn to_value(&self) -> Value {
        match self {
            Self::Value(Value::Bool(_)) => Value::String(self.member_key()),
            Self::Value(v) => v.clone(),
            Self::Date(d) => Value::String(d.clone()),
        }
    }

    /// The key the component library matches members by (`memberKey`): the string, the number as
    /// JavaScript prints it, a boolean as the text the app's rows hold it in (`True`, `False`: the
    /// fixture and the query decoder write it as Tableau does), the ISO timestamp of a date (dates
    /// decode as UTC), and the empty string for null.
    #[must_use]
    pub fn member_key(&self) -> String {
        match self {
            Self::Value(Value::String(s)) => s.clone(),
            Self::Value(Value::Bool(b)) => if *b { "True" } else { "False" }.to_owned(),
            Self::Value(Value::Null) => String::new(),
            Self::Value(v) => v.to_string(),
            Self::Date(d) => format!("{d}.000Z"),
        }
    }

    /// The member as a plan's literal: text, a whole number or null, the members a title's
    /// filter can have.
    #[must_use]
    pub fn plan_value(&self) -> Option<rfm_ir::plan::Literal> {
        use rfm_ir::plan::Literal as Plan;
        match self {
            Self::Value(Value::Null) => Some(Plan::Null),
            Self::Value(Value::String(s)) => Some(Plan::String { value: s.clone() }),
            Self::Value(v) => v.as_i64().map(|value| Plan::Integer { value }),
            Self::Date(_) => None,
        }
    }
}

/// Parses a member as Tableau writes it: `"text"` (quotes doubled inside), a number, `true` or
/// `false`, `#date#`, or `%null%`.
#[must_use]
pub fn member(text: &str) -> Option<Literal> {
    let text = text.trim();
    if text == "%null%" {
        return Some(Literal::Value(Value::Null));
    }
    if let Some(inner) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        return Some(Literal::Value(Value::String(inner.replace("\"\"", "\""))));
    }
    if let Some(date) = date(text) {
        return Some(Literal::Date(date));
    }
    match text {
        "true" => return Some(Literal::Value(Value::Bool(true))),
        "false" => return Some(Literal::Value(Value::Bool(false))),
        _ => {}
    }
    number(text).map(Literal::Value)
}

/// A number, whole where its value is: Tableau writes a member of a real field as `13.0`, which
/// JavaScript, and so the app's rows, key as `13`.
fn number(text: &str) -> Option<Value> {
    if let Ok(n) = text.parse::<i64>() {
        return Some(Value::from(n));
    }
    let f = text.parse::<f64>().ok()?;
    if f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
        return Some(Value::from(f as i64));
    }
    serde_json::Number::from_f64(f).map(Value::Number)
}

/// `#YYYY-MM-DD#` or `#YYYY-MM-DD HH:MM:SS#` as `YYYY-MM-DDTHH:MM:SS`.
fn date(text: &str) -> Option<String> {
    let inner = text.strip_prefix('#')?.strip_suffix('#')?.trim();
    let (day, time) = inner.split_once(' ').unwrap_or((inner, "00:00:00"));
    let valid_day = day.len() == 10
        && day.char_indices().all(|(i, c)| {
            if i == 4 || i == 7 {
                c == '-'
            } else {
                c.is_ascii_digit()
            }
        });
    let time = time.split('.').next().unwrap_or(time);
    let valid_time = time.len() == 8
        && time.char_indices().all(|(i, c)| {
            if i == 2 || i == 5 {
                c == ':'
            } else {
                c.is_ascii_digit()
            }
        });
    (valid_day && valid_time).then(|| format!("{day}T{time}"))
}

/// A fixed axis bound: a number, or a date literal.
#[must_use]
pub fn axis_bound(text: &str) -> Option<AxisBound> {
    let text = text.trim();
    if let Some(d) = date(text) {
        return Some(AxisBound::Date(d));
    }
    text.parse::<f64>()
        .ok()
        .filter(|f| f.is_finite())
        .map(AxisBound::Number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_member_literals() {
        assert_eq!(
            member("\"Home \"\"Office\"\"\""),
            Some(Literal::Value(json!("Home \"Office\"")))
        );
        assert_eq!(member("2021"), Some(Literal::Value(json!(2021))));
        assert_eq!(member("0.5"), Some(Literal::Value(json!(0.5))));
        assert_eq!(member("%null%"), Some(Literal::Value(Value::Null)));
        assert_eq!(member("true"), Some(Literal::Value(json!(true))));
        assert_eq!(
            member("#2021-01-01#"),
            Some(Literal::Date("2021-01-01T00:00:00".into()))
        );
        assert_eq!(member("[Region]"), None);
    }

    #[test]
    fn keys_members_as_the_library_does() {
        assert_eq!(member("2021").map(|m| m.member_key()), Some("2021".into()));
        assert_eq!(member("13.0").map(|m| m.member_key()), Some("13".into()));
        assert_eq!(member("-2.0").map(|m| m.member_key()), Some("-2".into()));
        assert_eq!(member("0.5").map(|m| m.member_key()), Some("0.5".into()));
        assert_eq!(member("\"a\"").map(|m| m.member_key()), Some("a".into()));
        assert_eq!(member("true").map(|m| m.member_key()), Some("True".into()));
        assert_eq!(
            member("false").map(|m| m.member_key()),
            Some("False".into())
        );
        assert_eq!(
            member("#2021-01-01 06:30:00#").map(|m| m.member_key()),
            Some("2021-01-01T06:30:00.000Z".into())
        );
    }

    #[test]
    fn parses_axis_bounds() {
        assert_eq!(axis_bound("-1000"), Some(AxisBound::Number(-1000.0)));
        assert_eq!(
            axis_bound("#2020-10-01 00:00:00#"),
            Some(AxisBound::Date("2020-10-01T00:00:00".into()))
        );
        assert_eq!(axis_bound("abc"), None);
    }
}
