use std::fmt::{self, Write};

pub(crate) fn qualified(out: &mut impl Write, table: &str, field: &str) -> fmt::Result {
    escaped(out, table, '\'')?;
    delimited(out, field, '[', ']')
}

pub(crate) fn escaped(out: &mut impl Write, text: &str, quote: char) -> fmt::Result {
    delimited(out, text, quote, quote)
}

fn delimited(out: &mut impl Write, text: &str, open: char, close: char) -> fmt::Result {
    out.write_char(open)?;
    for (index, part) in text.split(close).enumerate() {
        if index != 0 {
            out.write_char(close)?;
            out.write_char(close)?;
        }
        out.write_str(part)?;
    }
    out.write_char(close)
}
