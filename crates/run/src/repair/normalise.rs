//! The wording a difference is grouped by: its text with what varies from zone to zone (colours,
//! quoted text, numbers) replaced by a placeholder, so that one kind of difference on twelve zones
//! is one item.

/// `text` with every `#rrggbb` colour replaced by `<colour>`, every quoted text by `"…"` and
/// every number by `#`.
pub(crate) fn wording(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '#'
            && chars
                .get(i + 1..i + 7)
                .is_some_and(|hex| hex.iter().all(char::is_ascii_hexdigit))
            && chars.get(i + 7).is_none_or(|next| !is_word(*next))
        {
            out.push_str("<colour>");
            i += 7;
            continue;
        }
        if c == '"'
            && let Some(end) = chars[i + 1..].iter().position(|&x| x == '"')
        {
            out.push_str("\"…\"");
            i += end + 2;
            continue;
        }
        if c.is_ascii_digit() {
            i = digits(&chars, i);
            if chars.get(i) == Some(&'.') && chars.get(i + 1).is_some_and(char::is_ascii_digit) {
                i = digits(&chars, i + 1);
            }
            out.push('#');
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Where a G4c difference is, as [`wording`] gives it, without the zone it names (`legend zone
/// #: entry #` is `entry #`): the zone is the item's subject, not its cause.
pub(crate) fn place(at: &str) -> String {
    let at = wording(at);
    if let Some((head, rest)) = at.split_once(" zone #: ")
        && !head.is_empty()
        && head.chars().all(|c| c.is_ascii_alphabetic())
    {
        return rest.to_owned();
    }
    at
}

/// The first `n` characters of `text`.
pub(crate) fn first(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

fn digits(chars: &[char], mut i: usize) -> usize {
    while chars.get(i).is_some_and(char::is_ascii_digit) {
        i += 1;
    }
    i
}

const fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_quoted_text_and_numbers_are_replaced_and_the_rest_kept() {
        assert_eq!(
            wording("rendered (10, 20.5) but Tableau reports \"Sales 2\": bottom -3 px"),
            "rendered (#, #) but Tableau reports \"…\": bottom -# px"
        );
        assert_eq!(wording("#1f77b4 on #FFFFFF."), "<colour> on <colour>.");
        assert_eq!(
            wording("#1f77b4a"),
            "##f#b#a",
            "seven hex digits are no colour"
        );
        assert_eq!(wording("an \"open quote"), "an \"open quote");
        assert_eq!(place("legend zone 12: entry 3"), "entry #");
        assert_eq!(place("axis 1 of 2: tick 4"), "axis # of #: tick #");
        assert_eq!(first("ab…cd", 3), "ab…");
    }
}
