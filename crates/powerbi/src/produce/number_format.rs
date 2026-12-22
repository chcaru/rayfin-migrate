#[derive(Clone, Copy, PartialEq, Eq)]
struct Section {
    decimals: usize,
    commas: usize,
    percent: bool,
}

#[derive(PartialEq, Eq)]
pub(super) enum Pattern {
    Unscaled,
    Scaled,
}

pub(super) fn classify(text: &str) -> Option<Pattern> {
    if !compatible_literals(text) {
        return None;
    }
    let mut rest = text;
    let first = section(&mut rest)?;
    for _ in 0..2 {
        if rest.is_empty() {
            break;
        }
        rest = rest.strip_prefix(';')?;
        if section(&mut rest)? != first {
            return None;
        }
    }
    rest.is_empty()
        .then_some(if first.percent || first.commas != 0 {
            Pattern::Scaled
        } else {
            Pattern::Unscaled
        })
}

fn section(rest: &mut &str) -> Option<Section> {
    while let Some(tail) = literal(rest) {
        *rest = tail;
    }
    *rest = rest
        .strip_prefix("#,##0")
        .or_else(|| rest.strip_prefix("#,0"))
        .or_else(|| rest.strip_prefix('0'))?;
    let commas = run(rest, ',');
    let decimals = if let Some(tail) = rest.strip_prefix('.') {
        *rest = tail;
        let n = run(rest, '0');
        if n == 0 {
            return None;
        }
        n
    } else {
        0
    };
    if commas > 3 || decimals > 5 {
        return None;
    }
    let mut percent = false;
    while !rest.is_empty() && !rest.starts_with(';') {
        if let Some(tail) = rest.strip_prefix('%').filter(|_| !percent) {
            percent = true;
            *rest = tail;
        } else {
            *rest = literal(rest)?;
        }
    }
    Some(Section {
        decimals,
        commas,
        percent,
    })
}

fn run(rest: &mut &str, ch: char) -> usize {
    let tail = rest.trim_start_matches(ch);
    let n = rest.len() - tail.len();
    *rest = tail;
    n
}

fn literal(text: &str) -> Option<&str> {
    let mut chars = text.chars();
    match chars.next()? {
        ' ' | '$' | '€' | '£' | '¥' | '+' | '-' | '(' | ')' => Some(chars.as_str()),
        '\\' if chars.next()? != '"' => Some(chars.as_str()),
        '"' => chars.as_str().split_once('"').map(|(_, tail)| tail),
        _ => None,
    }
}

fn compatible_literals(text: &str) -> bool {
    let mut quoted = false;
    let mut previous_e = false;
    let mut exposed_e = false;
    for ch in text.chars() {
        // The assembler also detects exponents after stripping quoted spans.
        if matches!(ch, '/' | '?')
            || (matches!(ch, '+' | '-') && (previous_e || (!quoted && exposed_e)))
        {
            return false;
        }
        previous_e = matches!(ch, 'E' | 'e');
        if ch == '"' {
            quoted = !quoted;
        } else if !quoted {
            exposed_e = previous_e;
        }
    }
    true
}

pub(crate) fn adorns_only(text: &str) -> bool {
    let mut chars = text.chars();
    let (mut quoted, mut digit, mut section_digit, mut comma, mut point) =
        (false, false, false, false, false);
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if chars.next().is_none() {
                    return false;
                }
            }
            '"' => quoted = !quoted,
            _ if quoted => {}
            '0' | '#' => {
                digit = true;
                section_digit = true;
                comma = false;
            }
            ',' if digit => comma = true,
            '.' if !point && !comma => {
                point = true;
                digit = false;
            }
            ';' if section_digit && !comma => {
                digit = false;
                section_digit = false;
                point = false;
            }
            ' ' | '$' | '€' | '£' | '¥' | '+' | '-' | '(' | ')' | '/' | ':' => {}
            _ => return false,
        }
    }
    !quoted && section_digit && !comma
}

pub(super) fn date_only(text: &str) -> bool {
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '0' | '#' | '%' | '‰' => return false,
            '\\' if chars.next().is_none() => return false,
            '"' if !chars.by_ref().any(|c| c == '"') => return false,
            _ => {}
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_closed_format_patterns() {
        #[derive(serde::Deserialize)]
        struct Answers {
            patterns: Vec<(String, bool, serde::de::IgnoredAny)>,
        }
        let answers: Answers = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/kit/src/__fixtures__/power-bi-format-answers.json"
        )))
        .unwrap();
        for (text, supported, _) in answers.patterns {
            assert_eq!(classify(&text).is_some(), supported, "{text}");
        }
    }

    #[test]
    fn refuses_incompatible_sections_and_literals() {
        for (text, rule) in [
            ("0,;0", "scaling commas must match across sections"),
            ("0;0%", "percent signs must match across sections"),
            ("0.", "a decimal point requires a zero"),
            ("0\"%", "a quote must close"),
            (r#"0\""#, "escaped quotes are unsupported"),
            (r#"0\E"x"+"#, "an exponent across quotes is unsupported"),
            ("0@", "bare @ is unsupported"),
            ("0:", "bare : is unsupported"),
        ] {
            assert!(classify(text).is_none(), "{text:?}: {rule}");
        }
    }
}
