//! The patterns of `DATEPARSE` the planner maps: the row `DATEPARSE` of the function table.
//!
//! Tableau's extract engine, Hyper, reads the pattern with rules of its own, not ICU's. They were
//! measured with Hyper's function `tableau.dateparse` on invented text; the measurements are
//! `tests/fixtures/dateparse_hyper.json`, and the tests check [`Reader::read`] (an interpreter of
//! these rules, built for tests only) against every one of them. The rules:
//!
//! - Whitespace ([`is_space`]) may come before every element of the pattern and at the end of
//!   the text. A space in the pattern needs at least one whitespace character.
//! - Each character of a literal matches itself exactly, case included.
//! - A number reads an optional `+` (or `-`, for the year) and then digits. Outside an abutting
//!   run of numeric fields (`yyyyMMdd`) it takes every digit, leading zeros included; inside one,
//!   the year takes exactly 4 digits, and any other field up to its width (1 for the quarter, 2
//!   otherwise) with at least that many characters left from its first digit. A value out of
//!   range is null.
//! - A month name is a full name, or else an abbreviation with an optional `.`, in any ASCII
//!   case. English (United Kingdom) abbreviates September `Sept`, English (United States) `Sep`.
//!   A quarter name is `Q1` to `Q4` with an optional `.`, or `1st quarter` to `4th quarter`, in
//!   any ASCII case. `am` and `pm` are in any ASCII case and make every hour field run 1 to 12.
//! - A field the pattern does not hold is 1900, January (the quarter's first month), the first
//!   day, or zero.
//!
//! Hyper never goes back to try another reading. Where a reading would need that, and where a
//! form was not measured, the pattern blocks by name instead: a two-digit year (its century
//! pivot), a day name, a fraction of a second, a time zone, `am` or `pm` without an hour, and
//! any other letter, width or arrangement (`pattern`). Neither engine's own parser is used, as
//! Spark's patterns are not Tableau's and DAX has none. The Spark form is one anchored regular
//! expression that never backtracks, the DAX form a scan of the text by position; both then
//! build the value from its fields. A year outside an engine's dates is null (before 1 in Spark,
//! before 1900 in DAX, after 9999 in both), where Hyper's is a date.

use rfm_ir::plan::DateLocale;

/// A field of a pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Year,
    Quarter,
    Month,
    Day,
    Hour,
    Minute,
    Second,
}

impl Field {
    /// The significant digits of the field's largest value in both engines.
    const fn digits(self) -> usize {
        match self {
            Self::Year => 4,
            Self::Quarter => 1,
            _ => 2,
        }
    }
}

/// An element of a pattern; the text is read element by element, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Element {
    /// A numeric field; `run` is its width when it is in an abutting run of numeric fields.
    Number { field: Field, run: Option<usize> },
    /// A month name (`MMM`, `MMMM`, `LLL`).
    MonthName,
    /// A quarter name (`QQQ`, `QQQQ`, `qqq`).
    QuarterName,
    /// `am` or `pm` (`a` to `aaaaa`).
    Meridiem,
    /// One character of a literal.
    Literal(char),
    /// One or more spaces.
    Space,
}

/// A mapped pattern: its elements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reader {
    pub elements: Vec<Element>,
}

/// Whether Hyper's `DATEPARSE` reads `c` as whitespace. Not every Unicode whitespace character
/// is (U+0085, the form feed), and one that is not (U+180E) is.
pub(crate) const fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{180e}' | '\u{2000}'
            ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

/// Every character [`is_space`] takes, in order.
fn spaces() -> impl Iterator<Item = char> {
    ('\0'..='\u{3000}').filter(|&c| is_space(c))
}

/// The locale a workbook's `locale` attribute names, when `DATEPARSE`'s names are measured for
/// it; a workbook without one is read as English (United States).
pub(crate) fn locale(workbook: Option<&str>) -> Option<DateLocale> {
    let Some(name) = workbook else {
        return Some(DateLocale::EnUs);
    };
    match name.to_ascii_lowercase().replace('-', "_").as_str() {
        "en_us" => Some(DateLocale::EnUs),
        "en_gb" => Some(DateLocale::EnGb),
        _ => None,
    }
}

/// A token of a pattern.
enum Token {
    Letters(char, usize),
    Literal(char),
    Space,
}

fn tokens(pattern: &str) -> Result<Vec<Token>, &'static str> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        if c == '\'' {
            if chars.get(i + 1) == Some(&'\'') {
                out.push(Token::Literal('\''));
                i += 2;
                continue;
            }
            i += 1;
            loop {
                match chars.get(i) {
                    None => return Err("pattern"),
                    Some('\'') if chars.get(i + 1) == Some(&'\'') => {
                        out.push(Token::Literal('\''));
                        i += 2;
                    }
                    Some('\'') => {
                        i += 1;
                        break;
                    }
                    // A space inside quotes reads differently from one outside: not mapped.
                    Some(&q) => {
                        out.push(Token::Literal(literal(q)?));
                        i += 1;
                    }
                }
            }
        } else if c == ' ' {
            while chars.get(i) == Some(&' ') {
                i += 1;
            }
            out.push(Token::Space);
        } else if c.is_ascii_alphabetic() {
            let run = chars[i..].iter().take_while(|&&x| x == c).count();
            out.push(Token::Letters(c, run));
            i += run;
        } else {
            out.push(Token::Literal(literal(c)?));
            i += 1;
        }
    }
    Ok(out)
}

/// A literal character the forms can match: not whitespace (which the reading skips), not a
/// control character, and in the Basic Multilingual Plane (DAX's `UNICODE` reads one unit).
fn literal(c: char) -> Result<char, &'static str> {
    if is_space(c) || c.is_whitespace() || c.is_control() || u32::from(c) > 0xFFFF {
        Err("pattern")
    } else {
        Ok(c)
    }
}

/// The element of a run of `n` letters `c`.
fn field(c: char, n: usize) -> Result<Element, &'static str> {
    let number = |field| Ok(Element::Number { field, run: None });
    match (c, n) {
        ('y' | 'Y' | 'u', 2) => Err("two-digit year"),
        ('y', 1 | 3..=5) => number(Field::Year),
        ('M' | 'L', 1 | 2) => number(Field::Month),
        ('M', 3 | 4) | ('L', 3) => Ok(Element::MonthName),
        ('q' | 'Q', 1 | 2) => number(Field::Quarter),
        ('Q', 3 | 4) | ('q', 3) => Ok(Element::QuarterName),
        ('d', 1 | 2) => number(Field::Day),
        ('H' | 'h', 1 | 2) => number(Field::Hour),
        ('m', 1 | 2) => number(Field::Minute),
        ('s', 1 | 2) => number(Field::Second),
        ('a', 1..=5) => Ok(Element::Meridiem),
        ('S', _) => Err("fraction of a second"),
        ('E' | 'e' | 'c', _) => Err("day name"),
        ('z' | 'Z' | 'X' | 'x' | 'O' | 'v' | 'V', _) => Err("time zone"),
        _ => Err("pattern"),
    }
}

/// The width of a field in an abutting run: only the widths measured there.
const fn run_width(c: char, n: usize) -> Option<usize> {
    match (c, n) {
        ('y', 4) => Some(4),
        ('q', 1) => Some(1),
        ('M' | 'd' | 'H' | 'm' | 's', 2) => Some(2),
        _ => None,
    }
}

/// The reader of a pattern, or the name of the construct that blocks it.
pub(crate) fn reader(pattern: &str) -> Result<Reader, &'static str> {
    let mut elements: Vec<(Element, Option<(char, usize)>)> = Vec::new();
    for token in tokens(pattern)? {
        elements.push(match token {
            Token::Space => (Element::Space, None),
            Token::Literal(c) => (Element::Literal(c), None),
            Token::Letters(c, n) => (field(c, n)?, Some((c, n))),
        });
    }
    let mut i = 0;
    while i < elements.len() {
        let len = elements[i..]
            .iter()
            .take_while(|(e, _)| matches!(e, Element::Number { .. }))
            .count();
        if len >= 2 {
            for (e, letters) in &mut elements[i..i + len] {
                let width = letters
                    .and_then(|(c, n)| run_width(c, n))
                    .ok_or("pattern")?;
                if let Element::Number { run, .. } = e {
                    *run = Some(width);
                }
            }
        }
        i += len.max(1);
    }
    let elements: Vec<Element> = elements.into_iter().map(|(e, _)| e).collect();
    check(&elements)?;
    Ok(Reader { elements })
}

/// The arrangements Hyper reads without going back, or whose reading was measured.
fn check(elements: &[Element]) -> Result<(), &'static str> {
    let mut fields = Vec::new();
    for e in elements {
        let f = match *e {
            Element::Number { field, .. } => field,
            Element::MonthName => Field::Month,
            Element::QuarterName => Field::Quarter,
            _ => continue,
        };
        if fields.contains(&f) {
            return Err("pattern");
        }
        fields.push(f);
    }
    let meridiems = elements.iter().filter(|e| **e == Element::Meridiem).count();
    let has = |f| fields.contains(&f);
    if fields.is_empty()
        || meridiems > 1
        || (has(Field::Quarter) && (has(Field::Month) || has(Field::Day)))
    {
        return Err("pattern");
    }
    if meridiems == 1 && !has(Field::Hour) {
        return Err("12-hour clock");
    }
    let number = |e: Element| matches!(e, Element::Number { .. });
    let name = |e: Element| {
        matches!(
            e,
            Element::MonthName | Element::QuarterName | Element::Meridiem
        )
    };
    for pair in elements.windows(2) {
        let blocked = match (pair[0], pair[1]) {
            // A number would take the literal's digit, or the literal the number's sign.
            (x, Element::Literal(c)) if number(x) => c.is_ascii_digit(),
            (Element::Literal(c), y) if number(y) => c.is_ascii_digit() || c == '+',
            // A name's own `.`, or letters that run on from it.
            (x, Element::Literal(c)) if name(x) => c == '.' || c.is_alphabetic(),
            (x, y) if name(x) => name(y) || (number(y) && x != Element::MonthName),
            _ => false,
        };
        if blocked {
            return Err("pattern");
        }
    }
    Ok(())
}

/// The full month names, January first, May among the abbreviations only.
const FULL: [(&str, u32); 11] = [
    ("january", 1),
    ("february", 2),
    ("march", 3),
    ("april", 4),
    ("june", 6),
    ("july", 7),
    ("august", 8),
    ("september", 9),
    ("october", 10),
    ("november", 11),
    ("december", 12),
];

/// The abbreviated month names in a locale, January first.
fn abbreviations(locale: DateLocale) -> [&'static str; 12] {
    let september = match locale {
        DateLocale::EnUs => "sep",
        DateLocale::EnGb => "sept",
    };
    [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", september, "oct", "nov", "dec",
    ]
}

/// Quarter names by their ordinal: `1st quarter` to `4th quarter`.
const ORDINALS: [&str; 4] = ["1st", "2nd", "3rd", "4th"];

/// A Spark SQL string literal.
fn spark_string(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// A character in a Java regular expression, matched exactly.
fn escaped(c: char) -> String {
    if c.is_ascii_alphanumeric() {
        c.to_string()
    } else if c.is_ascii() {
        format!("\\{c}")
    } else {
        format!("\\x{{{:X}}}", u32::from(c))
    }
}

/// What a capturing group of the Spark form's expression holds.
enum Group {
    Number(Field, usize),
    Month(usize),
    Quarter(usize),
    Meridiem(usize),
}

/// A value of the result, as an expression, and the conditions it is in range on.
struct Parts {
    year: Option<String>,
    month: Option<String>,
    quarter: Option<(String, bool)>,
    day: Option<String>,
    hour: Option<String>,
    minute: Option<String>,
    second: Option<String>,
    month_numeric: bool,
    pm: Option<String>,
}

impl Parts {
    fn new() -> Self {
        Self {
            year: None,
            month: None,
            quarter: None,
            day: None,
            hour: None,
            minute: None,
            second: None,
            month_numeric: false,
            pm: None,
        }
    }

    fn set(&mut self, field: Field, value: String) {
        match field {
            Field::Year => self.year = Some(value),
            Field::Quarter => self.quarter = Some((value, true)),
            Field::Month => {
                self.month = Some(value);
                self.month_numeric = true;
            }
            Field::Day => self.day = Some(value),
            Field::Hour => self.hour = Some(value),
            Field::Minute => self.minute = Some(value),
            Field::Second => self.second = Some(value),
        }
    }

    /// The year, month, day, hour, minute and second, the range checks of all but the day, in
    /// each engine's syntax (`between(x, lo, hi)`, `hour12(h, pm)`), and whether the day was
    /// read, which each engine then checks against the month's length.
    fn values(
        &self,
        first_year: u32,
        between: impl Fn(&str, u32, u32) -> String,
        hour12: impl Fn(&str, &str) -> String,
    ) -> ([String; 6], Vec<String>, bool) {
        let mut checks = Vec::new();
        let year = self.year.clone().unwrap_or_else(|| "1900".to_owned());
        if self.year.is_some() {
            checks.push(between(&year, first_year, 9999));
        }
        let month = match (&self.month, &self.quarter) {
            (Some(m), _) => {
                if self.month_numeric {
                    checks.push(between(m, 1, 12));
                }
                m.clone()
            }
            (None, Some((q, numeric))) => {
                if *numeric {
                    checks.push(between(q, 1, 4));
                }
                format!("{q} * 3 - 2")
            }
            (None, None) => "1".to_owned(),
        };
        let hour = match (&self.hour, &self.pm) {
            (Some(h), Some(pm)) => {
                checks.push(between(h, 1, 12));
                hour12(h, pm)
            }
            (Some(h), None) => {
                checks.push(between(h, 0, 23));
                h.clone()
            }
            (None, _) => "0".to_owned(),
        };
        for v in [&self.minute, &self.second].into_iter().flatten() {
            checks.push(between(v, 0, 59));
        }
        let day = self.day.clone().unwrap_or_else(|| "1".to_owned());
        let or_zero = |v: &Option<String>| v.clone().unwrap_or_else(|| "0".to_owned());
        (
            [
                year,
                month,
                day,
                hour,
                or_zero(&self.minute),
                or_zero(&self.second),
            ],
            checks,
            self.day.is_some(),
        )
    }
}

impl Reader {
    /// Whether the pattern reads names or `am` and `pm`, which depend on the locale.
    pub(crate) fn names(&self) -> bool {
        self.elements.iter().any(|e| {
            matches!(
                e,
                Element::MonthName | Element::QuarterName | Element::Meridiem
            )
        })
    }

    /// The Spark form over the text `s` (read more than once): a timestamp, or null. Spark's
    /// regular expressions are Java's; `(?i)` without the Unicode flag folds ASCII case only.
    /// Whitespace other than the space and the tab becomes a tab first, so the expression's
    /// whitespace is `[ \t]`, and a quarter's ordinal still needs the space itself.
    pub(crate) fn spark(&self, s: &str, locale: DateLocale) -> String {
        let others: String = spaces().filter(|&c| c != ' ' && c != '\t').collect();
        let hex: String = others.bytes().map(|b| format!("{b:02X}")).collect();
        let t = format!(
            "translate({s}, decode(unhex('{hex}'), 'UTF-8'), repeat(chr(9), {}))",
            others.chars().count()
        );
        let w = "[ \\t]*+";
        let mut re = String::from("\\A");
        let mut groups = Vec::new();
        let mut count = 0;
        for e in &self.elements {
            match *e {
                Element::Space => re.push_str("[ \\t]++"),
                Element::Literal(c) => {
                    re.push_str(w);
                    re.push_str(&escaped(c));
                }
                Element::Number { field, run } => {
                    count += 1;
                    groups.push(Group::Number(field, count));
                    re.push_str(&match run {
                        None => format!("{w}[+]?+(?>0*([0-9]{{1,{}}}))(?![0-9])", field.digits()),
                        Some(width) if field == Field::Year => {
                            format!("{w}[+]?+([0-9]{{{width}}})")
                        }
                        Some(width) => {
                            format!("{w}[+]?+(?=(?s:.){{{width}}})([0-9]{{1,{width}}}+)")
                        }
                    });
                }
                Element::MonthName => {
                    count += 1;
                    groups.push(Group::Month(count));
                    let full: Vec<&str> = FULL.iter().map(|(n, _)| *n).collect();
                    re.push_str(&format!(
                        "{w}((?>(?i:{})|(?i:{})[.]?))",
                        full.join("|"),
                        abbreviations(locale).join("|")
                    ));
                }
                Element::QuarterName => {
                    groups.push(Group::Quarter(count + 1));
                    count += 2;
                    re.push_str(&format!(
                        "{w}(?>(?i:q([1-4])[.]?|({}) quarter))",
                        ORDINALS.join("|")
                    ));
                }
                Element::Meridiem => {
                    count += 1;
                    groups.push(Group::Meridiem(count));
                    re.push_str(&format!("{w}(?i:(am|pm))"));
                }
            }
        }
        re.push_str(w);
        re.push_str("\\z");
        let re = spark_string(&re);
        let group = |k: usize| format!("regexp_extract({t}, {re}, {k})");
        let mut parts = Parts::new();
        for g in groups {
            match g {
                Group::Number(field, k) => parts.set(field, format!("CAST({} AS INT)", group(k))),
                Group::Month(k) => {
                    parts.month = Some(format!(
                        "((instr('janfebmaraprmayjunjulaugsepoctnovdec', \
                         lower(substr({}, 1, 3))) + 2) div 3)",
                        group(k)
                    ));
                }
                Group::Quarter(k) => {
                    parts.quarter = Some((
                        format!(
                            "CAST(concat({}, substr({}, 1, 1)) AS INT)",
                            group(k),
                            group(k + 1)
                        ),
                        false,
                    ));
                }
                Group::Meridiem(k) => parts.pm = Some(format!("lower({}) = 'pm'", group(k))),
            }
        }
        let ([y, mo, d, h, mi, se], checks, day) = parts.values(
            1,
            |x, lo, hi| format!("{x} BETWEEN {lo} AND {hi}"),
            |h, pm| format!("{h} % 12 + CASE WHEN {pm} THEN 12 ELSE 0 END"),
        );
        let mut value = format!("make_timestamp({y}, {mo}, {d}, {h}, {mi}, {se})");
        // Inside the other checks, so that `make_date` only sees a year and a month in range.
        if day {
            value = format!(
                "CASE WHEN {d} BETWEEN 1 AND day(last_day(make_date({y}, {mo}, 1))) THEN {value} END"
            );
        }
        if !checks.is_empty() {
            value = format!("CASE WHEN {} THEN {value} END", checks.join(" AND "));
        }
        format!("CASE WHEN {t} RLIKE {re} THEN {value} END")
    }

    /// The DAX form over the text `t` (a variable or a column: it is read more than once),
    /// naming its variables with `var`: a date-time, or blank. It reads the text position by
    /// position with `UNICODE`, which is exact (DAX's comparisons of text ignore case, and
    /// `VALUE` reads spaces, signs and separators), and folds a name's ASCII case itself, into
    /// text of ASCII letters, digits, spaces and `.` only, which `EXACT` compares. DAX's dates
    /// begin in 1900, so a year before 1900 is blank, where the Spark form's is a date.
    pub(crate) fn dax(
        &self,
        t: &str,
        locale: DateLocale,
        var: impl FnMut(&str) -> String,
    ) -> String {
        let mut b = Binds {
            text: String::new(),
            var,
        };
        let n = b.bind("n", format!("LEN({t})"));
        let code = |at: &str| format!("UNICODE(MID({t}, {at}, 1) & \" \")");
        let lone: Vec<String> = spaces()
            .filter(|c| !('\u{2000}'..='\u{200a}').contains(c))
            .map(|c| u32::from(c).to_string())
            .collect();
        let lone = lone.join(", ");
        // The first position from `p` on that is not whitespace, or the end.
        let skip = |b: &mut Binds<_>, p: &str| {
            let c = b.name("c");
            format!(
                "MINX(FILTER(GENERATESERIES({p}, {n} + 1), VAR {c} = {} RETURN [Value] > {n} \
                 || NOT({c} IN {{{lone}}} || {c} >= 8192 && {c} <= 8202)), [Value])",
                code("[Value]")
            )
        };
        let mut oks = Vec::new();
        let mut parts = Parts::new();
        let mut p = "1".to_owned();
        // Whether `p` is past whitespace already (after a space of the pattern).
        let mut skipped = false;
        for e in &self.elements {
            let a = if skipped {
                p.clone()
            } else {
                let to = skip(&mut b, &p);
                b.bind("a", to)
            };
            skipped = *e == Element::Space;
            match *e {
                Element::Space => {
                    oks.push(format!("{a} > {p}"));
                    p = a;
                }
                Element::Literal(ch) => {
                    oks.push(format!("{} = {}", code(&a), u32::from(ch)));
                    p = b.bind("p", format!("MIN({a} + 1, {n} + 1)"));
                }
                Element::Number { field, run } => {
                    let start = b.bind("b", format!("{a} + IF({} = 43, 1, 0)", code(&a)));
                    let c = b.name("c");
                    let end = b.bind(
                        "e",
                        format!(
                            "MINX(FILTER(GENERATESERIES({start}, {n} + 1), VAR {c} = {} RETURN \
                             [Value] > {n} || {c} < 48 || {c} > 57), [Value])",
                            code("[Value]")
                        ),
                    );
                    let value = match run {
                        None => {
                            let z = b.bind(
                                "z",
                                format!(
                                    "MINX(FILTER(GENERATESERIES({start}, {end}), [Value] = {end} \
                                     || {} <> 48), [Value])",
                                    code("[Value]")
                                ),
                            );
                            let m = field.digits();
                            oks.push(format!("{end} > {start} && {end} - {z} <= {m}"));
                            p = end;
                            format!("VALUE(\"0\" & MID({t}, {z}, MIN({p} - {z}, {m})))")
                        }
                        Some(width) => {
                            let k = b.bind("k", format!("MIN({end} - {start}, {width})"));
                            oks.push(if field == Field::Year {
                                format!("{k} = {width}")
                            } else {
                                format!("{k} >= 1 && {n} - {start} + 1 >= {width}")
                            });
                            p = b.bind("p", format!("{start} + {k}"));
                            format!("VALUE(\"0\" & MID({t}, {start}, {k}))")
                        }
                    };
                    let v = b.bind("v", value);
                    parts.set(field, v);
                }
                Element::MonthName | Element::QuarterName => {
                    let month = *e == Element::MonthName;
                    let c = b.name("c");
                    let x = b.bind(
                        "x",
                        format!(
                            "CONCATENATEX(GENERATESERIES({a}, MIN({a} + {}, {n})), VAR {c} = {} \
                             RETURN IF({c} >= 65 && {c} <= 90, UNICHAR({c} + 32), \
                             IF({c} >= 97 && {c} <= 122 || {c} >= 48 && {c} <= 57 || {c} = 32 \
                             || {c} = 46, UNICHAR({c}), \"#\")), \"\", [Value], ASC)",
                            if month { 9 } else { 10 },
                            code("[Value]")
                        ),
                    );
                    // A match is its value times 100 plus its length, plus 50 for a form that
                    // may end in `.` (an abbreviation, `Q1`).
                    let case = |text: &str, value: u32| {
                        format!(
                            "EXACT(LEFT({x}, {len}), \"{text}\"), {value}",
                            len = text.len()
                        )
                    };
                    let mut cases = Vec::new();
                    if month {
                        for (name, m) in FULL {
                            cases.push(case(name, m * 100 + name.len() as u32));
                        }
                        for (name, m) in abbreviations(locale).into_iter().zip(1u32..) {
                            cases.push(case(name, m * 100 + 50 + name.len() as u32));
                        }
                    } else {
                        for q in 1..=4u32 {
                            cases.push(case(&format!("q{q}"), q * 100 + 52));
                        }
                        for (name, q) in ORDINALS.into_iter().zip(1u32..) {
                            cases.push(case(&format!("{name} quarter"), q * 100 + 11));
                        }
                    }
                    let f = b.bind("f", format!("SWITCH(TRUE(), {}, 0)", cases.join(", ")));
                    let len = b.bind("l", format!("MOD({f}, 50)"));
                    oks.push(format!("{f} > 0"));
                    p = b.bind(
                        "p",
                        format!(
                            "MIN({a} + {len} + IF(MOD({f}, 100) > 50 \
                             && EXACT(MID({x}, {len} + 1, 1), \".\"), 1, 0), {n} + 1)"
                        ),
                    );
                    let v = b.bind("v", format!("INT({f} / 100)"));
                    if month {
                        parts.month = Some(v);
                    } else {
                        parts.quarter = Some((v, false));
                    }
                }
                Element::Meridiem => {
                    let first = b.bind("m", code(&a));
                    oks.push(format!(
                        "{first} IN {{65, 97, 80, 112}} && {} IN {{77, 109}}",
                        code(&format!("{a} + 1"))
                    ));
                    parts.pm = Some(b.bind("pm", format!("{first} = 80 || {first} = 112")));
                    p = b.bind("p", format!("MIN({a} + 2, {n} + 1)"));
                }
            }
        }
        let end = if skipped { p } else { skip(&mut b, &p) };
        oks.push(format!("{end} = {n} + 1"));
        let ([y, mo, d, h, mi, se], checks, day) = parts.values(
            1900,
            |x, lo, hi| format!("{x} >= {lo} && {x} <= {hi}"),
            |h, pm| format!("MOD({h}, 12) + IF({pm}, 12, 0)"),
        );
        oks.extend(checks);
        let mut value = format!("DATE({y}, {mo}, {d}) + TIME({h}, {mi}, {se})");
        if day {
            value = format!("IF({d} >= 1 && {d} <= DAY(EOMONTH(DATE({y}, {mo}, 1), 0)), {value})");
        }
        format!("({}RETURN IF({}, {value}))", b.text, oks.join(" && "))
    }
}

/// The variables of a DAX form, in order.
struct Binds<F> {
    text: String,
    var: F,
}

impl<F: FnMut(&str) -> String> Binds<F> {
    fn name(&mut self, prefix: &str) -> String {
        (self.var)(prefix)
    }

    fn bind(&mut self, prefix: &str, value: String) -> String {
        let v = self.name(prefix);
        self.text.push_str(&format!("VAR {v} = {value} "));
        v
    }
}

#[cfg(test)]
impl Reader {
    /// Hyper's reading of `text`: the year, month, day, hour, minute and second, or null when
    /// the text does not match or names no valid date and time.
    pub(crate) fn read(&self, text: &str, locale: DateLocale) -> Option<[i64; 6]> {
        let t: Vec<char> = text.chars().collect();
        let skip = |mut p: usize| {
            while t.get(p).is_some_and(|&c| is_space(c)) {
                p += 1;
            }
            p
        };
        let lower = |p: usize, text: &str| {
            let n = text.chars().count();
            t.len() >= p + n
                && t[p..p + n]
                    .iter()
                    .zip(text.chars())
                    .all(|(a, b)| a.to_ascii_lowercase() == b)
        };
        let mut values: Vec<(Field, i64)> = Vec::new();
        let mut pm = None;
        let mut p = 0;
        for e in &self.elements {
            match *e {
                Element::Space => {
                    let q = skip(p);
                    if q == p {
                        return None;
                    }
                    p = q;
                }
                Element::Literal(c) => {
                    p = skip(p);
                    if t.get(p) != Some(&c) {
                        return None;
                    }
                    p += 1;
                }
                Element::Number { field, run } => {
                    p = skip(p);
                    let mut sign = 1;
                    match t.get(p) {
                        Some('+') => p += 1,
                        Some('-') if field == Field::Year => {
                            sign = -1;
                            p += 1;
                        }
                        _ => {}
                    }
                    let digits = t[p..].iter().take_while(|c| c.is_ascii_digit()).count();
                    let k = match run {
                        Some(w) if field == Field::Year && digits < w => return None,
                        Some(w) if t.len() - p < w => return None,
                        Some(w) => digits.min(w),
                        None => digits,
                    };
                    if k == 0 {
                        return None;
                    }
                    let s: String = t[p..p + k].iter().collect();
                    let s = s.trim_start_matches('0');
                    let value: i64 = if s.is_empty() { 0 } else { s.parse().ok()? };
                    values.push((field, sign * value));
                    p += k;
                }
                Element::MonthName => {
                    p = skip(p);
                    if let Some((name, m)) = FULL.iter().find(|(name, _)| lower(p, name)) {
                        p += name.len();
                        values.push((Field::Month, i64::from(*m)));
                    } else {
                        let (name, m) = abbreviations(locale)
                            .into_iter()
                            .zip(1..)
                            .find(|(name, _)| lower(p, name))?;
                        p += name.len();
                        if t.get(p) == Some(&'.') {
                            p += 1;
                        }
                        values.push((Field::Month, m));
                    }
                }
                Element::QuarterName => {
                    p = skip(p);
                    let q = (1..=4).find(|q| lower(p, &format!("q{q}")));
                    if let Some(q) = q {
                        p += 2;
                        if t.get(p) == Some(&'.') {
                            p += 1;
                        }
                        values.push((Field::Quarter, q));
                    } else {
                        let (name, q) = ORDINALS
                            .into_iter()
                            .zip(1..)
                            .find(|(name, _)| lower(p, &format!("{name} quarter")))?;
                        p += name.len() + " quarter".len();
                        values.push((Field::Quarter, q));
                    }
                }
                Element::Meridiem => {
                    p = skip(p);
                    pm = Some(if lower(p, "am") {
                        false
                    } else if lower(p, "pm") {
                        true
                    } else {
                        return None;
                    });
                    p += 2;
                }
            }
        }
        if skip(p) != t.len() {
            return None;
        }
        let get = |f| values.iter().find(|(x, _)| *x == f).map(|(_, v)| *v);
        let year = get(Field::Year).unwrap_or(1900);
        let month = match (get(Field::Month), get(Field::Quarter)) {
            (Some(m), _) => m,
            (None, Some(q)) if (1..=4).contains(&q) => q * 3 - 2,
            (None, Some(_)) => return None,
            (None, None) => 1,
        };
        if !(1..=12).contains(&month) {
            return None;
        }
        let leap =
            year.rem_euclid(4) == 0 && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0);
        let last = match month {
            2 if leap => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        let day = get(Field::Day).unwrap_or(1);
        let hour = get(Field::Hour).unwrap_or(0);
        let hour = match pm {
            Some(pm) if (1..=12).contains(&hour) => hour % 12 + if pm { 12 } else { 0 },
            Some(_) => return None,
            None => hour,
        };
        let (minute, second) = (
            get(Field::Minute).unwrap_or(0),
            get(Field::Second).unwrap_or(0),
        );
        ((1..=last).contains(&day) && hour <= 23 && minute <= 59 && second <= 59)
            .then_some([year, month, day, hour, minute, second])
    }
}

#[cfg(test)]
mod tests {
    use super::{Element, Field, reader};
    use rfm_ir::plan::DateLocale;
    use std::collections::BTreeMap;

    /// Hyper's readings: by locale, pattern and text, the fields of the value, null, or the
    /// error Hyper raised.
    #[derive(serde::Deserialize)]
    struct Record {
        locales: BTreeMap<String, BTreeMap<String, BTreeMap<String, serde_json::Value>>>,
    }

    #[test]
    fn the_reader_reads_as_hyper_does() {
        let record: Record =
            serde_json::from_str(include_str!("../tests/fixtures/dateparse_hyper.json"))
                .unwrap_or_else(|e| panic!("{e}"));
        let (mut read, mut blocked) = (0, 0);
        for (name, patterns) in &record.locales {
            let locale = super::locale(Some(name)).unwrap_or_else(|| panic!("{name}"));
            for (pattern, texts) in patterns {
                let Ok(r) = reader(pattern) else {
                    blocked += 1;
                    continue;
                };
                for (text, hyper) in texts {
                    let expected: Option<[i64; 6]> = serde_json::from_value(hyper.clone())
                        .unwrap_or_else(|_| panic!("{pattern} {text:?}: Hyper says {hyper}"));
                    assert_eq!(r.read(text, locale), expected, "{name} {pattern} {text:?}");
                    read += 1;
                }
            }
        }
        assert!(
            read > 1000 && blocked > 10,
            "{read} read, {blocked} blocked"
        );
    }

    #[test]
    fn numeric_fields_in_an_abutting_run_have_widths() {
        let r = reader("yyyyMMdd'T'HHmm").unwrap_or_else(|e| panic!("{e}"));
        let number = |field, run| Element::Number { field, run };
        assert_eq!(
            r.elements,
            [
                number(Field::Year, Some(4)),
                number(Field::Month, Some(2)),
                number(Field::Day, Some(2)),
                Element::Literal('T'),
                number(Field::Hour, Some(2)),
                number(Field::Minute, Some(2)),
            ]
        );
        let r = reader("MMM yyyy").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            r.elements,
            [
                Element::MonthName,
                Element::Space,
                number(Field::Year, None)
            ]
        );
        assert_eq!(
            reader("'o''clock' h a").map(|r| r.elements.len()),
            Ok(11),
            "a quote inside quotes is a literal"
        );
    }

    #[test]
    fn the_spark_form_is_one_expression_that_never_backtracks() {
        let r = reader("MMM yyyy").unwrap_or_else(|e| panic!("{e}"));
        let spark = r.spark("s", DateLocale::EnGb);
        let re = "'\\\\A[ \\\\t]*+((?>(?i:january|february|march|april|june|july|august|\
                  september|october|november|december)|(?i:jan|feb|mar|apr|may|jun|jul|aug|\
                  sept|oct|nov|dec)[.]?))[ \\\\t]++[ \\\\t]*+[+]?+(?>0*([0-9]{1,4}))(?![0-9])\
                  [ \\\\t]*+\\\\z'";
        assert!(spark.contains(re), "{spark}");
        assert!(
            spark.starts_with("CASE WHEN translate(s, decode(unhex('0A0B0DC2A0E19A80E1A08EE28080"),
            "{spark}"
        );
        let r = reader("yyyyMMdd").unwrap_or_else(|e| panic!("{e}"));
        assert!(
            r.spark("s", DateLocale::EnUs)
                .contains("[ \\\\t]*+[+]?+(?=(?s:.){2})([0-9]{1,2}+)[ \\\\t]*+\\\\z'"),
        );
    }

    #[test]
    fn the_dax_form_reads_characters_by_their_code() {
        let r = reader("h a").unwrap_or_else(|e| panic!("{e}"));
        let mut n = 0;
        let dax = r.dax("__s", DateLocale::EnUs, |p| {
            n += 1;
            format!("__{p}{n}")
        });
        assert!(
            dax.starts_with("(VAR __n1 = LEN(__s) VAR __a3 = MINX(FILTER("),
            "{dax}"
        );
        assert!(
            dax.contains("UNICODE(MID(__s, [Value], 1) & \" \")"),
            "{dax}"
        );
        assert!(dax.contains("IN {65, 97, 80, 112}"), "{dax}");
        assert!(
            dax.ends_with("DATE(1900, 1, 1) + TIME(MOD(__v8, 12) + IF(__pm12, 12, 0), 0, 0)))"),
            "{dax}"
        );
    }

    #[test]
    fn the_locale_is_the_workbooks() {
        assert_eq!(super::locale(None), Some(DateLocale::EnUs));
        assert_eq!(super::locale(Some("en_US")), Some(DateLocale::EnUs));
        assert_eq!(super::locale(Some("en-GB")), Some(DateLocale::EnGb));
        assert_eq!(super::locale(Some("de_DE")), None);
        assert_eq!(super::locale(Some("en_CA")), None);
        assert!(reader("MMM yyyy").is_ok_and(|r| r.names()));
        assert!(reader("yyyy-MM-dd").is_ok_and(|r| !r.names()));
    }

    #[test]
    fn other_patterns_block_by_name() {
        for (pattern, name) in [
            ("dd/MM/yy", "two-digit year"),
            ("EEE yyyy-MM-dd", "day name"),
            ("yyyy-MM-dd a", "12-hour clock"),
            ("yyyy-MM-dd HH:mm:ss.SSS", "fraction of a second"),
            ("yyyy-MM-dd HH:mm:ss Z", "time zone"),
            ("yyyyM", "pattern"),
            ("yMMdd", "pattern"),
            ("yyyyMMd", "pattern"),
            ("hhmm", "pattern"),
            ("yyyy'0'", "pattern"),
            ("'0'yyyy", "pattern"),
            ("'+'yyyy", "pattern"),
            ("yyyy' 'MM", "pattern"),
            ("yyyy\tMM", "pattern"),
            ("MMM.yyyy", "pattern"),
            ("MMM'x' yyyy", "pattern"),
            ("MMMQQQ", "pattern"),
            ("QQQyyyy", "pattern"),
            ("hh:mm ayyyy", "pattern"),
            ("MMMMM yyyy", "pattern"),
            ("qqqq yyyy", "pattern"),
            ("q/yyyy-MM-dd", "pattern"),
            ("QQQ dd", "pattern"),
            ("yyyy-MM-dd yyyy", "pattern"),
            ("hh:mm a a", "pattern"),
            ("yyyy-MM-dd'", "pattern"),
            ("yyyy|MM|dd DDD", "pattern"),
            ("yyyy-ww", "pattern"),
            ("kk:mm", "pattern"),
            ("'-'", "pattern"),
        ] {
            assert_eq!(reader(pattern).map(|_| ()), Err(name), "{pattern}");
        }
    }
}
