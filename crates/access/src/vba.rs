use rfm_bounded::budget::{Budget, Spent};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Header {
    Start,
    Declare,
    PtrSafeDeclare,
    Property,
    Name,
    Body,
}

pub(crate) fn functions(
    budget: &Budget,
    mut text: &str,
    mut record: impl FnMut(&str) -> Result<(), Spent>,
) -> Result<(), Spent> {
    budget.work(text.len())?;
    let mut header = Header::Start;
    loop {
        text = text.trim_start_matches(|c: char| c.is_whitespace() && !matches!(c, '\r' | '\n'));
        let Some(first) = text.chars().next() else {
            return Ok(());
        };
        budget.step(1)?;
        match first {
            '\r' | '\n' | ':' => {
                text = &text[1..];
                header = Header::Start;
            }
            '\'' => text = end_of_line(text),
            '"' => {
                text = after_string(&text[1..]);
                header = Header::Body;
            }
            c if c.is_alphabetic() || c == '_' => {
                let end = text
                    .find(|c: char| !c.is_alphanumeric() && c != '_')
                    .unwrap_or(text.len());
                let (word, tail) = text.split_at(end);
                text = tail;
                if word == "_"
                    && let Some(after) = tail
                        .trim_start_matches([' ', '\t'])
                        .strip_prefix("\r\n")
                        .or_else(|| {
                            tail.trim_start_matches([' ', '\t'])
                                .strip_prefix(['\r', '\n'])
                        })
                {
                    text = after;
                    continue;
                }
                header = match header {
                    Header::Start if word.eq_ignore_ascii_case("Rem") => {
                        text = end_of_line(tail);
                        Header::Body
                    }
                    Header::Start
                        if ["Public", "Private", "Friend", "Static"]
                            .iter()
                            .any(|modifier| word.eq_ignore_ascii_case(modifier)) =>
                    {
                        Header::Start
                    }
                    Header::Start if word.eq_ignore_ascii_case("Function") => Header::Name,
                    // Whether an Access query can call an external Declare Function is unverified.
                    Header::Start if word.eq_ignore_ascii_case("Declare") => Header::Declare,
                    Header::Declare if word.eq_ignore_ascii_case("PtrSafe") => {
                        Header::PtrSafeDeclare
                    }
                    Header::Declare | Header::PtrSafeDeclare
                        if word.eq_ignore_ascii_case("Function") =>
                    {
                        Header::Name
                    }
                    Header::Start if word.eq_ignore_ascii_case("Property") => Header::Property,
                    Header::Property if word.eq_ignore_ascii_case("Get") => Header::Name,
                    Header::Name => {
                        record(word)?;
                        Header::Body
                    }
                    _ => Header::Body,
                };
            }
            _ => {
                text = &text[first.len_utf8()..];
                header = Header::Body;
            }
        }
    }
}

fn end_of_line(text: &str) -> &str {
    &text[text.find(['\r', '\n']).unwrap_or(text.len())..]
}

fn after_string(mut text: &str) -> &str {
    loop {
        let Some(end) = text.find(['"', '\r', '\n']) else {
            return "";
        };
        text = &text[end..];
        let Some(after_quote) = text.strip_prefix('"') else {
            return text;
        };
        if let Some(after_escape) = after_quote.strip_prefix('"') {
            text = after_escape;
        } else {
            return after_quote;
        }
    }
}
