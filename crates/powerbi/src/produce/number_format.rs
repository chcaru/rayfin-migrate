#[derive(Debug, PartialEq, Eq)]
pub(super) enum Pattern {
    Adorn,
    Scale,
    Unread,
}

pub(super) fn classify(text: &str) -> Pattern {
    let mut chars = text.chars();
    let mut quoted = false;
    let mut digit = false;
    let mut section_digit = false;
    let mut comma = false;
    let mut point = false;
    let mut scale = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if chars.next().is_none() {
                    return Pattern::Unread;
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
            '.' if !point => {
                scale |= comma;
                point = true;
                digit = false;
                comma = false;
            }
            ';' => {
                if !section_digit {
                    return Pattern::Unread;
                }
                scale |= comma;
                digit = false;
                section_digit = false;
                comma = false;
                point = false;
            }
            '%' | '‰' => scale = true,
            ' ' | '$' | '€' | '£' | '¥' | '+' | '-' | '(' | ')' | '/' | ':' => {}
            _ => return Pattern::Unread,
        }
    }
    if quoted || !section_digit {
        Pattern::Unread
    } else if scale || comma {
        Pattern::Scale
    } else {
        Pattern::Adorn
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Pattern::{Adorn, Scale, Unread};

    #[test]
    fn reads_only_the_closed_format_patterns() {
        for (text, expected) in [
            ("0.0%;-0.0%;0.0%", Scale),
            ("#,0%;-#,0%;#,0%", Scale),
            ("0", Adorn),
            ("0.0", Adorn),
            ("#,0", Adorn),
            (r"\$#,0", Adorn),
            (r"\$ #,0", Adorn),
            (r"0.0\%", Adorn),
            ("0\"%\"", Adorn),
            ("0‰", Scale),
            ("#,0,", Scale),
            ("0,,", Scale),
            ("#,0,.0", Scale),
            ("0;0%", Scale),
            ("#,0.00", Adorn),
            ("\"K,\"0", Adorn),
            ("General", Unread),
            ("0.0E+0", Unread),
            ("0\"%", Unread),
            ("\"up\";\"down\"", Unread),
            ("#,0;(#,0);\"-\"", Unread),
            ("0;;", Unread),
            ("0;$", Unread),
            ("#,0;", Unread),
        ] {
            assert_eq!(classify(text), expected, "{text}");
        }
    }
}
