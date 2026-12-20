//! A bounded lexical pass before an XML parser allocates from untrusted input.

/// Upper bounds on reservation, per-tag work, namespace copying, line indexing and names.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// Raw `<` bytes, including text and comments.
    pub(crate) start_markers: usize,
    /// Raw `=` bytes, including text and attribute values.
    pub(crate) equals_signs: usize,
    /// Attribute assignments in a single tag.
    pub(crate) tag_attributes: usize,
    /// Raw occurrences of `xmlns`, including text, comments and attribute values.
    pub(crate) xmlns_occurrences: usize,
    /// Bytes in a namespace URI as spelled before XML decoding.
    pub(crate) namespace_uri_bytes: usize,
    /// Raw line feeds.
    pub(crate) line_feeds: usize,
    /// Unicode scalars in one qualified name, including its prefix and colon.
    pub(crate) name_scalars: usize,
}

// Measured 372,537 raw `<` bytes: use the parser's two-million node cap for the reservation too.
const MAX_START_MARKERS: usize = 2_000_000;
// Measured 1,030 raw `=` bytes; allow up to the node cap since text values can contain them.
const MAX_EQUALS_SIGNS: usize = 2_000_000;
// Measured 7 assignments in one tag; the parser's duplicate check is quadratic in the width.
const MAX_TAG_ATTRIBUTES: usize = 256;
// Measured at most 5 raw occurrences per part on the public sample and the five fixtures.
// Count them independent of lexical state, to bound namespace copying.
const MAX_NAMESPACES: usize = 64;
// The longest in both samples and all six fixtures was 75 bytes, in object properties.
// Bound the bytes per expanded-name comparison in the parser's duplicate-attribute check.
const MAX_NAMESPACE_URI_BYTES: usize = 256;
const MAX_NAMESPACE_WHITESPACE_BYTES: usize = 64;
// Measured 7,877 line feeds; allow room for large rows parts while bounding line indexing.
const MAX_LINE_FEEDS: usize = 4_000_000;

/// Default limits, measured with Access template XML.
pub(crate) const DEFAULT_LIMITS: Limits = Limits {
    start_markers: MAX_START_MARKERS,
    equals_signs: MAX_EQUALS_SIGNS,
    tag_attributes: MAX_TAG_ATTRIBUTES,
    xmlns_occurrences: MAX_NAMESPACES,
    namespace_uri_bytes: MAX_NAMESPACE_URI_BYTES,
    line_feeds: MAX_LINE_FEEDS,
    // The public sample reaches 29 scalars; the five fixtures reach at most 34.
    name_scalars: crate::names::MAX_NAME_SCALARS,
};

/// Counts collected in preflight. Tag width and string lengths are maxima.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    /// Bytes in the decoded UTF-8 part.
    pub(crate) part_bytes: usize,
    /// Raw `<` bytes.
    pub(crate) start_markers: usize,
    /// Raw `=` bytes.
    pub(crate) equals_signs: usize,
    /// Maximum attribute assignments in one tag.
    pub(crate) tag_attributes: usize,
    /// Sum of the unordered attribute pairs over all tags.
    pub(crate) attribute_pairs: u64,
    /// Bytes in the longest qualified attribute name, bounding its local name.
    pub(crate) attribute_name_bytes: usize,
    /// Raw occurrences of `xmlns`.
    pub(crate) xmlns_occurrences: usize,
    /// Bytes in the longest measured namespace URI.
    pub(crate) namespace_uri_bytes: usize,
    /// Raw line feeds.
    pub(crate) line_feeds: usize,
    /// Unicode scalars in the longest qualified name, including its prefix and colon.
    pub(crate) name_scalars: usize,
}

impl Counts {
    /// Estimate parser work before it reserves nodes or compares expanded names.
    ///
    /// Prefix lookups charge declaration visits per marker and
    /// `ceil(xmlns_occurrences * part_bytes / 64)` for the bytes compared.
    pub(crate) fn parser_steps(&self) -> u64 {
        let markers = (self.start_markers as u64).saturating_add(self.equals_signs as u64);
        let declarations = self.xmlns_occurrences as u64;
        // The base unit also covers the fixed, implicit XML namespace URI.
        let pair_bytes = 64_u64
            .saturating_add(self.namespace_uri_bytes as u64)
            .saturating_add(self.attribute_name_bytes as u64);
        markers
            .saturating_add(self.attribute_pairs.saturating_mul(pair_bytes).div_ceil(64))
            .saturating_add(declarations.saturating_mul(markers))
            .saturating_add(
                declarations
                    .saturating_mul(self.part_bytes as u64)
                    .div_ceil(64),
            )
    }
}

/// The first exceeded limit. The refusal carries no input text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The parser's node reservation would exceed the limit.
    StartMarkers,
    /// The parser's attribute reservation would exceed the limit.
    EqualsSigns,
    /// One tag has too many attributes.
    TagAttributes,
    /// A part has too many raw occurrences of `xmlns`.
    XmlnsOccurrences,
    /// A namespace URI exceeds the length limit or cannot be measured within the skip bounds.
    NamespaceUriLength,
    /// The line index would exceed the limit.
    LineFeeds,
    /// One qualified name exceeds the length limit.
    NameLength,
}

enum State {
    Text,
    Tag,
    Quoted(u8),
    Skip { end: &'static [u8], content: usize },
}

fn xml_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n')
}

fn skip_namespace_bytes(
    bytes: &[u8],
    bound: usize,
    skip: impl Fn(u8) -> bool,
) -> Result<&[u8], Refusal> {
    for (index, &byte) in bytes.iter().enumerate() {
        if !skip(byte) {
            return Ok(&bytes[index..]);
        }
        if index == bound {
            return Err(Refusal::NamespaceUriLength);
        }
    }
    Ok(&[])
}

fn namespace_uri_length(bytes: &[u8], limits: &Limits) -> Result<Option<usize>, Refusal> {
    let bytes = if let Some(prefix) = bytes.strip_prefix(b":") {
        skip_namespace_bytes(prefix, limits.name_scalars.saturating_mul(4), |byte| {
            !xml_whitespace(byte) && !matches!(byte, b'=' | b'\'' | b'"' | b'<' | b'>' | b'/')
        })?
    } else {
        bytes
    };
    let Some(after_equals) =
        skip_namespace_bytes(bytes, MAX_NAMESPACE_WHITESPACE_BYTES, xml_whitespace)?
            .strip_prefix(b"=")
    else {
        return Ok(None);
    };
    let [quote @ (b'\'' | b'"'), value @ ..] =
        skip_namespace_bytes(after_equals, MAX_NAMESPACE_WHITESPACE_BYTES, xml_whitespace)?
    else {
        return Ok(None);
    };
    value
        .iter()
        .take(limits.namespace_uri_bytes.saturating_add(1))
        .position(|byte| byte == quote)
        .map(Some)
        .ok_or(Refusal::NamespaceUriLength)
}

/// Checks decoded XML with one non-recursive, allocation-free pass.
///
/// Raw reservation counts include all bytes. Tag and name counts ignore quoted values, comments,
/// CDATA and processing instructions. Namespace URI measurement starts at every raw `xmlns`.
/// Beyond fixed delimiter checks it examines at most
/// `xmlns_occurrences * (4 * name_scalars + 129 + namespace_uri_bytes)` bytes. This does not
/// validate XML or process DTDs: the downstream parser must check syntax and keep DTDs disabled
/// so references in a measured URI can only shrink it.
///
/// # Errors
///
/// Returns the first resource limit exceeded, without retaining any text from the part.
pub(crate) fn check(text: &str, limits: &Limits) -> Result<Counts, Refusal> {
    let bytes = text.as_bytes();
    let mut counts = Counts {
        part_bytes: bytes.len(),
        ..Counts::default()
    };
    let mut state = State::Text;
    let mut name_scalars = 0;
    let mut last_name_bytes = 0;
    let mut attributes = 0;
    for (at, &byte) in bytes.iter().enumerate() {
        let next = at + 1;
        match byte {
            b'<' => {
                counts.start_markers += 1;
                if counts.start_markers > limits.start_markers {
                    return Err(Refusal::StartMarkers);
                }
            }
            b'=' => {
                counts.equals_signs += 1;
                if counts.equals_signs > limits.equals_signs {
                    return Err(Refusal::EqualsSigns);
                }
            }
            b'x' if bytes[at..].starts_with(b"xmlns") => {
                counts.xmlns_occurrences += 1;
                if counts.xmlns_occurrences > limits.xmlns_occurrences {
                    return Err(Refusal::XmlnsOccurrences);
                }
                if let Some(length) = namespace_uri_length(&bytes[at + b"xmlns".len()..], limits)? {
                    counts.namespace_uri_bytes = counts.namespace_uri_bytes.max(length);
                }
            }
            b'\n' => {
                counts.line_feeds += 1;
                if counts.line_feeds > limits.line_feeds {
                    return Err(Refusal::LineFeeds);
                }
            }
            _ => {}
        }
        match state {
            State::Text if byte == b'<' => {
                let tail = &bytes[next..];
                state = if tail.starts_with(b"!--") {
                    State::Skip {
                        end: b"-->",
                        content: next + 3,
                    }
                } else if tail.starts_with(b"![CDATA[") {
                    State::Skip {
                        end: b"]]>",
                        content: next + 8,
                    }
                } else if tail.starts_with(b"?") {
                    State::Skip {
                        end: b"?>",
                        content: next + 1,
                    }
                } else {
                    attributes = 0;
                    name_scalars = 0;
                    last_name_bytes = 0;
                    State::Tag
                };
            }
            State::Skip { end, content }
                if byte == b'>' && next >= content + end.len() && bytes[..next].ends_with(end) =>
            {
                state = State::Text;
            }
            State::Quoted(quote) if byte == quote => {
                state = State::Tag;
            }
            State::Tag => match byte {
                b'>' => state = State::Text,
                b'\'' | b'"' => {
                    name_scalars = 0;
                    last_name_bytes = 0;
                    state = State::Quoted(byte);
                }
                b'=' => {
                    counts.attribute_pairs =
                        counts.attribute_pairs.saturating_add(attributes as u64);
                    attributes += 1;
                    if attributes > limits.tag_attributes {
                        return Err(Refusal::TagAttributes);
                    }
                    counts.tag_attributes = counts.tag_attributes.max(attributes);
                    counts.attribute_name_bytes = counts.attribute_name_bytes.max(last_name_bytes);
                    name_scalars = 0;
                    last_name_bytes = 0;
                }
                b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'<' => name_scalars = 0,
                _ => {
                    if name_scalars == 0 {
                        last_name_bytes = 0;
                    }
                    last_name_bytes += 1;
                    if !(0x80..=0xbf).contains(&byte) {
                        name_scalars += 1;
                        if name_scalars > limits.name_scalars {
                            return Err(Refusal::NameLength);
                        }
                        counts.name_scalars = counts.name_scalars.max(name_scalars);
                    }
                }
            },
            _ => {}
        }
    }
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use crate::working::String;

    use std::fmt::Write as _;

    use super::*;

    const SWITCH_PREFIXES: [&str; 6] = [
        "<!--><?x-->",
        "<!---><?x-->",
        "<?><!--x?>",
        "<![CDATA[]]>",
        "<!---->",
        "<?x?>",
    ];

    fn tag(count: usize) -> String {
        let mut text = String::from("<r");
        for index in 0..count {
            write!(text, " a{index}='>'").unwrap();
        }
        text.push_str("/>");
        text
    }

    #[test]
    fn raw_and_lexical_counts_do_not_confuse_markup_with_text_or_quotes() {
        let text = concat!(
            "<?xml version='1.0'?>\n",
            "<!-- <item fake='='> \" -->\n",
            "<r xmlns='urn:root' xmlns:x \t= \"urn:x\" value='> xmlns:n=\"=\"'>",
            "<![CDATA[ <item fake='='> \" ]]>",
            "text = text<?note <item fake='='> \" ?>",
            "<x:item value=\"=\"/><x:item xmlns:x='urn:another'/>",
            "</r>",
        );
        assert_eq!(
            check(text, &DEFAULT_LIMITS),
            Ok(Counts {
                part_bytes: text.len(),
                start_markers: 11,
                equals_signs: 16,
                tag_attributes: 3,
                attribute_pairs: 3,
                attribute_name_bytes: 7,
                xmlns_occurrences: 4,
                namespace_uri_bytes: 11,
                line_feeds: 2,
                name_scalars: 7,
            })
        );
    }

    #[test]
    fn terminators_cannot_overlap_their_opening_markers() {
        let wide = tag(DEFAULT_LIMITS.tag_attributes + 1);
        for prefix in SWITCH_PREFIXES {
            assert_eq!(
                check(&format!("{prefix}{wide}"), &DEFAULT_LIMITS),
                Err(Refusal::TagAttributes),
                "{prefix}"
            );
        }
    }

    #[test]
    fn raw_reservations_and_line_index_accept_the_limit_but_not_one_more() {
        for (marker, max, refusal) in [
            ("<", DEFAULT_LIMITS.start_markers, Refusal::StartMarkers),
            ("=", DEFAULT_LIMITS.equals_signs, Refusal::EqualsSigns),
            ("\n", DEFAULT_LIMITS.line_feeds, Refusal::LineFeeds),
        ] {
            let mut text = marker.repeat(max);
            assert!(check(&text, &DEFAULT_LIMITS).is_ok());
            text.push_str(marker);
            assert_eq!(check(&text, &DEFAULT_LIMITS), Err(refusal));
        }
    }

    #[test]
    fn the_attribute_limit_applies_to_each_tag() {
        let count = DEFAULT_LIMITS.tag_attributes;
        let text = format!("<root>{}{}</root>", tag(count), tag(count));
        let counts = check(&text, &DEFAULT_LIMITS).unwrap();
        assert_eq!(
            (counts.tag_attributes, counts.equals_signs),
            (count, count * 2)
        );
        assert_eq!(
            check(&tag(count + 1), &DEFAULT_LIMITS),
            Err(Refusal::TagAttributes)
        );
    }

    #[test]
    fn the_xmlns_limit_is_independent_of_markup_state() {
        let count = DEFAULT_LIMITS.xmlns_occurrences;
        let namespace = "<r xmlns:x='urn:x'/>";
        let children = namespace.repeat(count);
        let text = format!("<root>{children}</root>");
        assert_eq!(
            check(&text, &DEFAULT_LIMITS).unwrap().xmlns_occurrences,
            count
        );
        for over in [
            format!("<root>{children}<!-- xmlns --></root>"),
            format!("<root>{children}<final a='xmlns'/></root>"),
            format!("<!--><?--><root>{children}{namespace}</root>"),
        ] {
            assert_eq!(
                check(&over, &DEFAULT_LIMITS),
                Err(Refusal::XmlnsOccurrences)
            );
        }
    }

    #[test]
    fn namespace_uri_lengths_count_bytes_with_both_quotes_and_qualified_names() {
        let limit = DEFAULT_LIMITS.namespace_uri_bytes;
        let uri = "ü".repeat(limit / 2);
        for (name, space, quote) in [
            ("xmlns", "", '\''),
            ("xmlns", " \t\r\n", '"'),
            ("xmlns:p", "", '"'),
            ("xmlns:p", " \t\r\n", '\''),
        ] {
            let xml = |suffix| format!("<r {name}{space}={space}{quote}{uri}{suffix}{quote}/>");
            assert_eq!(
                check(&xml(""), &DEFAULT_LIMITS)
                    .unwrap()
                    .namespace_uri_bytes,
                limit
            );
            assert_eq!(
                check(&xml("a"), &DEFAULT_LIMITS),
                Err(Refusal::NamespaceUriLength)
            );
        }
    }

    #[test]
    fn namespace_uri_limits_apply_even_outside_tags() {
        let declaration = format!(
            "xmlns:p='{}'",
            "u".repeat(DEFAULT_LIMITS.namespace_uri_bytes + 1)
        );
        for snippet in [
            format!("<!--{declaration}-->"),
            format!("<r><![CDATA[{declaration}]]></r>"),
            format!("<?p {declaration}?>"),
            format!("<r a=\"{declaration}\"/>"),
        ] {
            for prefix in SWITCH_PREFIXES {
                assert_eq!(
                    check(&format!("{prefix}{snippet}"), &DEFAULT_LIMITS),
                    Err(Refusal::NamespaceUriLength)
                );
            }
        }
    }

    #[test]
    fn namespace_uri_limits_ignore_other_names_but_refuse_incomplete_measurements() {
        let uri = "u".repeat(DEFAULT_LIMITS.namespace_uri_bytes + 1);
        let counts = check(
            &format!("<r xmlnsx='{uri}'>xmlnsLetter</r>"),
            &DEFAULT_LIMITS,
        )
        .unwrap();
        assert_eq!(
            (counts.xmlns_occurrences, counts.namespace_uri_bytes),
            (2, 0)
        );
        assert_eq!(
            check("<r xmlns:p='not closed", &DEFAULT_LIMITS),
            Err(Refusal::NamespaceUriLength)
        );

        let limits = Limits {
            name_scalars: 2,
            ..DEFAULT_LIMITS
        };
        let measured = |declaration: String| {
            check(&format!("<!--{declaration}-->"), &limits)
                .map(|counts| counts.namespace_uri_bytes)
        };
        let space = " ".repeat(MAX_NAMESPACE_WHITESPACE_BYTES);
        let prefix = "p".repeat(limits.name_scalars * 4);
        assert_eq!(measured(format!("xmlns:{prefix}{space}={space}'a'")), Ok(1));
        for over in [
            format!("xmlns:{prefix}p='a'"),
            format!("xmlns{space} ='a'"),
            format!("xmlns={space} 'a'"),
        ] {
            assert_eq!(measured(over), Err(Refusal::NamespaceUriLength));
        }
    }

    #[test]
    fn qualified_names_count_scalars_in_each_tag_and_attribute() {
        let max = DEFAULT_LIMITS.name_scalars;
        let stem = format!("p:{}字", "n".repeat(max - 3));
        let names = |name: &str| {
            [
                format!("<{name}/>"),
                format!("<r></{name}>"),
                format!("<r {name} = 'value'/>"),
            ]
        };
        for source in names(&stem) {
            assert_eq!(check(&source, &DEFAULT_LIMITS).unwrap().name_scalars, max);
        }
        for source in names(&(stem + "字")) {
            assert_eq!(check(&source, &DEFAULT_LIMITS), Err(Refusal::NameLength));
        }
    }
}
