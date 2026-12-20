use std::cell::OnceCell;
use std::collections::btree_map::Entry;
use std::ops::Range;

use rfm_ir::Span;
use roxmltree::{Document, Node};

use crate::diagnose::Position;
use crate::number::{Integer, parse_integer, saturating_u32};
use crate::working::{BTreeMap, String, Vec};
use rfm_bounded::budget::{Budget, Spent};
use rfm_bounded::xml::{self as bounded_xml, XmlLimits, XmlRefusal as Refusal};

pub(crate) const XSD: &str = "http://www.w3.org/2001/XMLSchema";
pub(crate) const OD: &str = "urn:schemas-microsoft-com:officedata";
pub(crate) const PACKAGE_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
pub(crate) const TEMPLATE: &str =
    "http://schemas.microsoft.com/office/access/2005/04/template/start";
pub(crate) const APPLICATION: &str =
    "http://schemas.microsoft.com/office/accessservices/2009/11/application";
pub(crate) const DATA_MACROS: &str =
    "http://schemas.microsoft.com/office/accessservices/2010/12/application";

// Largest measured XML part: 186,268 elements × about 10; the limit counts all nodes.
const MAX_XML_NODES: u32 = 2_000_000;
// Measured 372,537 raw `<` bytes: use the parser's two-million node cap for the reservation too.
const MAX_START_MARKERS: usize = 2_000_000;
// Measured 1,030 raw `=` bytes; allow up to the node cap since text values can contain them.
const MAX_EQUALS_SIGNS: usize = 2_000_000;
// Measured 7 assignments in one tag; the parser's duplicate check is quadratic in the width.
const MAX_TAG_ATTRIBUTES: usize = 256;
// Measured at most 5 raw occurrences per part on the public sample and the five fixtures.
// Count them independent of lexical state, to bound namespace copying.
const MAX_NAMESPACES: usize = 64;
// The longest measured was 75 bytes, in object properties.
// Bound the bytes per expanded-name comparison in the parser's duplicate-attribute check.
const MAX_NAMESPACE_URI_BYTES: usize = 256;
// Measured 7,877 line feeds; allow room for large rows parts while bounding line indexing.
const MAX_LINE_FEEDS: usize = 4_000_000;

pub(crate) const XML_LIMITS: XmlLimits = XmlLimits {
    start_markers: MAX_START_MARKERS,
    equals_signs: MAX_EQUALS_SIGNS,
    tag_attributes: MAX_TAG_ATTRIBUTES,
    xmlns_occurrences: MAX_NAMESPACES,
    namespace_uri_bytes: MAX_NAMESPACE_URI_BYTES,
    line_feeds: MAX_LINE_FEEDS,
    // The public sample reaches 29 scalars; the five fixtures reach at most 34.
    name_scalars: crate::names::MAX_NAME_SCALARS,
    nodes: MAX_XML_NODES,
};

#[derive(Debug)]
pub(crate) enum ParseError {
    Preflight(Refusal),
    Budget(Spent),
    NodeLimit,
    Malformed(Position),
}

pub(crate) fn parse<'a>(text: &'a str, budget: &Budget) -> Result<Document<'a>, ParseError> {
    parse_with_limit(text, MAX_XML_NODES, budget)
}

fn parse_with_limit<'a>(
    text: &'a str,
    nodes_limit: u32,
    budget: &Budget,
) -> Result<Document<'a>, ParseError> {
    bounded_xml::parse(
        text,
        &XmlLimits {
            nodes: nodes_limit,
            ..XML_LIMITS
        },
        budget,
    )
    .map_err(|error| match error {
        bounded_xml::XmlError::Preflight(r) => ParseError::Preflight(r),
        bounded_xml::XmlError::Budget(s) => ParseError::Budget(s),
        bounded_xml::XmlError::NodeLimit => ParseError::NodeLimit,
        bounded_xml::XmlError::Malformed { offset, row, col } => {
            ParseError::Malformed((Span::new(offset, offset), row, col, String::new()))
        }
    })
}

pub(crate) fn is(node: Node<'_, '_>, namespace: Option<&str>, local: &str) -> bool {
    node.is_element() && node.tag_name().namespace() == namespace && node.tag_name().name() == local
}

pub(crate) fn children<'b, 'a, 'input>(
    budget: &'b Budget,
    node: Option<Node<'a, 'input>>,
) -> impl Iterator<Item = Result<Node<'a, 'input>, Spent>> + use<'b, 'a, 'input> {
    budget
        .visits(node.into_iter().flat_map(|node| node.children()))
        .filter(|node| match node {
            Ok(node) => node.is_element(),
            Err(_) => true,
        })
}

pub(crate) fn named_children<'b, 'a, 'input>(
    budget: &'b Budget,
    node: Option<Node<'a, 'input>>,
    namespace: Option<&'static str>,
    local: &'b str,
) -> impl Iterator<Item = Result<Node<'a, 'input>, Spent>> + use<'b, 'a, 'input> {
    children(budget, node).filter(move |node| match node {
        Ok(node) => is(*node, namespace, local),
        Err(_) => true,
    })
}

pub(crate) fn child<'a, 'input>(
    budget: &Budget,
    node: Node<'a, 'input>,
    local: &str,
) -> Result<Option<Node<'a, 'input>>, Spent> {
    let namespace = node.tag_name().namespace();
    for element in children(budget, Some(node)) {
        let element = element?;
        if element.tag_name().name() == local {
            budget.work(namespace.map_or(0, str::len))?;
            if element.tag_name().namespace() == namespace {
                return Ok(Some(element));
            }
        }
    }
    Ok(None)
}

pub(crate) fn xsd_child<'a, 'input>(
    budget: &Budget,
    node: Node<'a, 'input>,
    local: &str,
) -> Result<Option<Node<'a, 'input>>, Spent> {
    named_children(budget, Some(node), Some(XSD), local)
        .next()
        .transpose()
}

pub(crate) fn attr<'a>(
    budget: &Budget,
    node: Node<'a, '_>,
    name: &str,
) -> Result<Option<&'a str>, Spent> {
    attr_in(budget, node, None, name)
}

pub(crate) fn attr_in<'a>(
    budget: &Budget,
    node: Node<'a, '_>,
    namespace: Option<&str>,
    name: &str,
) -> Result<Option<&'a str>, Spent> {
    for attribute in budget.visits(node.attributes()) {
        let attribute = attribute?;
        if attribute.name() == name && attribute.namespace() == namespace {
            return Ok(Some(attribute.value()));
        }
    }
    Ok(None)
}

pub(crate) fn text(budget: &Budget, node: Node<'_, '_>) -> Result<String, Spent> {
    let mut value = String::new();
    for child in budget.visits(node.children()) {
        let child = child?;
        if child.is_text()
            && let Some(text) = child.text()
        {
            budget.work(text.len())?;
            value.push_str(text);
        }
    }
    Ok(value)
}

pub(crate) fn child_text(
    budget: &Budget,
    node: Node<'_, '_>,
    local: &str,
) -> Result<Option<String>, Spent> {
    let value = child(budget, node, local)?
        .map(|node| text(budget, node))
        .transpose()?;
    Ok(value.filter(|s| !s.is_empty()))
}

pub(crate) fn number_in_child<T: Integer>(
    budget: &Budget,
    node: Node<'_, '_>,
    local: &str,
) -> Result<Option<T>, Spent> {
    let Some(value) = child_text(budget, node, local)? else {
        return Ok(None);
    };
    budget.work(value.len())?;
    Ok(parse_integer(&value))
}

pub(crate) fn long_name_in_child(
    budget: &Budget,
    node: Node<'_, '_>,
    local: &str,
) -> Result<bool, Spent> {
    let Some(name) = child(budget, node, local)? else {
        return Ok(false);
    };
    let mut remaining = crate::names::MAX_NAME_SCALARS + 1;
    for child in budget.visits(name.children()) {
        let child = child?;
        if child.is_text()
            && let Some(text) = child.text()
        {
            budget.work(text.len())?;
            remaining -= text.chars().take(remaining).count();
            if remaining == 0 {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(crate) fn has_text(budget: &Budget, node: Node<'_, '_>) -> Result<bool, Spent> {
    for child in budget.visits(node.children()) {
        let child = child?;
        if child.is_text() && child.text().is_some_and(|s| !s.is_empty()) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) struct Positions<'doc, 'input> {
    document: &'doc Document<'input>,
    rows: bool,
    index: OnceCell<Result<PositionIndex<'input>, Spent>>,
}

struct PositionIndex<'input> {
    text: &'input str,
    lines: Vec<usize>,
    continuations: Vec<usize>,
    siblings: Vec<Sibling>,
}

#[derive(Clone, Copy, Default)]
struct Sibling {
    ordinal: u32,
    masked: bool,
}

// A sparse index also bounds the cost of Unicode columns on very long single-line parts.
const COLUMN_STRIDE: usize = 256;

impl<'doc, 'input> Positions<'doc, 'input> {
    pub(crate) fn new(document: &'doc Document<'input>, rows: bool) -> Self {
        Self {
            document,
            rows,
            index: OnceCell::new(),
        }
    }

    pub(crate) fn element(&self, budget: &Budget, node: Node<'_, '_>) -> Result<Position, Spent> {
        self.at(budget, node, node.range())
    }

    pub(crate) fn at(
        &self,
        budget: &Budget,
        node: Node<'_, '_>,
        range: Range<usize>,
    ) -> Result<Position, Spent> {
        self.index
            .get_or_init(|| PositionIndex::new(budget, self.document, self.rows))
            .as_ref()
            .map_err(|error| *error)?
            .at(budget, node, range)
    }
}

impl<'input> PositionIndex<'input> {
    fn new(budget: &Budget, document: &Document<'input>, rows: bool) -> Result<Self, Spent> {
        let text = document.input_text();
        budget.work(text.len())?;
        let mut lines = Vec::from([0]);
        let mut continuations = Vec::from([0]);
        let mut count = 0;
        for (at, byte) in text.bytes().enumerate() {
            count += usize::from(is_continuation(byte));
            let next = at + 1;
            if byte == b'\n' {
                lines.push(next);
            }
            if next.is_multiple_of(COLUMN_STRIDE) {
                continuations.push(count);
            }
        }
        Ok(Self {
            text,
            lines,
            continuations,
            siblings: sibling_ordinals(budget, document, rows)?,
        })
    }

    fn at(
        &self,
        budget: &Budget,
        node: Node<'_, '_>,
        range: Range<usize>,
    ) -> Result<Position, Spent> {
        let range = if self.text.get(range.clone()).is_some() {
            range
        } else {
            0..0
        };
        let (line, column) = self.line_and_column(budget, range.start)?;
        Ok((
            Span::new(range.start as u64, range.end as u64),
            line,
            column,
            self.element_path(budget, node)?,
        ))
    }

    fn line_and_column(&self, budget: &Budget, offset: usize) -> Result<(u32, u32), Spent> {
        // Checked offsets lie within the indexed text, and every index starts at zero.
        budget.step(u64::from(self.lines.len().ilog2()) + 2)?;
        let line = self.lines.partition_point(|&start| start <= offset);
        let start = self.lines[line - 1];
        let extra = self.continuations_before(budget, offset)?
            - self.continuations_before(budget, start)?;
        let column = offset - start - extra + 1;
        Ok((saturating_u32(line), saturating_u32(column)))
    }

    fn continuations_before(&self, budget: &Budget, offset: usize) -> Result<usize, Spent> {
        let stride = offset / COLUMN_STRIDE;
        let tail = self
            .text
            .as_bytes()
            .get(stride * COLUMN_STRIDE..offset)
            .unwrap_or_default();
        budget.work(tail.len())?;
        Ok(self.continuations[stride] + tail.iter().filter(|&&byte| is_continuation(byte)).count())
    }

    fn element_path(&self, budget: &Budget, node: Node<'_, '_>) -> Result<String, Spent> {
        let mut ancestors = Vec::new();
        for ancestor in budget.visits(node.ancestors()) {
            let ancestor = ancestor?;
            if ancestor.is_element() {
                ancestors.push(ancestor);
            }
        }
        let mut path = String::new();
        for element in ancestors.into_iter().rev() {
            budget.step(1)?;
            let sibling = self
                .siblings
                .get(element.id().get_usize())
                .copied()
                .unwrap_or_default();
            path.push('/');
            if sibling.masked {
                path.push('*');
            } else {
                budget.work(element.tag_name().name().len())?;
                path.push_str(qualified_prefix(element.tag_name().namespace()));
                path.push_str(element.tag_name().name());
            }
            if sibling.ordinal != 0 {
                use std::fmt::Write as _;
                let _ = write!(path, "[{}]", sibling.ordinal);
            }
        }
        Ok(path)
    }
}

fn is_continuation(byte: u8) -> bool {
    byte & 0b1100_0000 == 0b1000_0000
}

fn sibling_ordinals(
    budget: &Budget,
    document: &Document<'_>,
    rows: bool,
) -> Result<Vec<Sibling>, Spent> {
    // Node ids are dense within this document, and ancestors precede their children.
    let count = budget
        .visits(document.descendants())
        .try_fold(0, |count, node| node.map(|_| count + 1))?;
    budget.step(count as u64)?;
    let mut siblings = vec![Sibling::default(); count];
    for parent in budget.visits(document.descendants()) {
        let parent = parent?;
        if !parent.has_children() {
            continue;
        }
        let mut seen = BTreeMap::new();
        let masked = rows
            && (siblings[parent.id().get_usize()].masked
                || (is(parent, None, "dataroot")
                    && parent
                        .parent_element()
                        .is_some_and(|node| is(node, None, "root"))));
        for child in children(budget, Some(parent)) {
            let child = child?;
            let index = child.id().get_usize();
            siblings[index].masked = masked;
            let tag = child.tag_name();
            let key = if masked {
                (None, "")
            } else {
                budget.ordered_probe(
                    seen.len(),
                    tag.namespace().map_or(0, str::len) + tag.name().len() + 63,
                )?;
                (tag.namespace(), tag.name())
            };
            match seen.entry(key) {
                Entry::Vacant(slot) => {
                    slot.insert((index, 1));
                }
                Entry::Occupied(mut slot) => {
                    let (first, count) = slot.get_mut();
                    if *count == 1 {
                        siblings[*first].ordinal = 1;
                    }
                    *count += 1;
                    siblings[index].ordinal = *count;
                }
            }
        }
    }
    Ok(siblings)
}

pub(crate) fn qualified_prefix(namespace: Option<&str>) -> &'static str {
    match namespace {
        Some(XSD) => "xsd:",
        Some(OD) => "od:",
        Some("http://schemas.openxmlformats.org/package/2006/metadata/core-properties") => "cp:",
        Some("http://purl.org/dc/elements/1.1/") => "dc:",
        Some("http://www.w3.org/XML/1998/namespace") => "xml:",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::io::Cursor;

    use rfm_testkit::TwbxBuilder;
    use rfm_testkit::access::{TEMPLATE_XML, fixture};

    use super::*;
    use crate::{Error, Limits, PartKind, read_inventory};

    fn assert_guard_covers_tree(source: &str, label: &str) {
        let document = bounded_xml::parse(source, &XML_LIMITS, &Budget::new(u64::MAX, u64::MAX))
            .unwrap_or_else(|error| panic!("{label}: failed to parse: {error:?}"));
        let counts = bounded_xml::check(source, &XML_LIMITS)
            .unwrap_or_else(|error| panic!("{label}: preflight refused: {error:?}"));
        let name_len = |start| {
            source[start..]
                .split([' ', '\t', '\r', '\n', '/', '>', '='])
                .next()
                .unwrap()
                .chars()
                .count()
        };
        let mut starts = 0;
        let mut equals = 0;
        let mut declarations = 0;
        let mut widest = 0;
        let mut pairs = 0;
        let mut longest_attribute = 0;
        let mut longest = 0;
        let mut longest_uri = 0;
        for node in document.descendants() {
            if node.is_element() || node.is_comment() || node.is_pi() {
                starts += 1;
            }
            if !node.is_element() {
                continue;
            }
            let parent = node.parent_element();
            let own = node.namespaces().filter(|namespace| {
                !parent.is_some_and(|parent| {
                    parent.namespaces().any(|binding| {
                        binding.name() == namespace.name() && binding.uri() == namespace.uri()
                    })
                })
            });
            let mut introduced = 0;
            for namespace in own {
                introduced += 1;
                let prefix = namespace.name().map_or(0, |name| 1 + name.chars().count());
                longest = longest.max("xmlns".len() + prefix);
                longest_uri = longest_uri.max(namespace.uri().len());
            }
            let width = node.attributes().len() + introduced;
            let attributes = node.attributes().len() as u64;
            pairs += attributes * attributes.saturating_sub(1) / 2;
            declarations += introduced;
            equals += width;
            widest = widest.max(width);
            longest = longest.max(name_len(node.range().start + 1));
            for attribute in node.attributes() {
                longest = longest.max(name_len(attribute.range().start));
                longest_attribute = longest_attribute.max(attribute.name().len());
            }
        }
        assert!(counts.attribute_pairs >= pairs, "{label}: attribute pairs");
        for (kind, guard, tree) in [
            ("start markers", counts.start_markers, starts),
            ("equals signs", counts.equals_signs, equals),
            ("tag width", counts.tag_attributes, widest),
            (
                "attribute name bytes",
                counts.attribute_name_bytes,
                longest_attribute,
            ),
            (
                "namespace declarations",
                counts.xmlns_occurrences,
                declarations,
            ),
            ("qualified name length", counts.name_scalars, longest),
            (
                "namespace URI length",
                counts.namespace_uri_bytes,
                longest_uri,
            ),
        ] {
            assert!(guard >= tree, "{label}: {kind}: guard {guard}, tree {tree}");
        }
    }

    #[test]
    fn the_xml_guard_bounds_every_fixture_tree() {
        let limits = Limits::default();
        for fixture_name in [
            "synthetic1",
            "synthetic2",
            "synthetic3",
            "synthetic4",
            "synthetic6",
        ] {
            let (mut archive, package, indices) = crate::open_archive(
                Cursor::new(fixture(fixture_name).build()),
                "fixture.accdt",
                &limits,
                &limits.budget(),
            )
            .unwrap();
            for (part, index) in package.parts.iter().zip(indices) {
                if part.kind.is_block_text()
                    || matches!(
                        part.kind,
                        PartKind::Resource | PartKind::Module | PartKind::Unrecognised
                    )
                {
                    continue;
                }
                let label = format!("{fixture_name}: {}", part.name);
                let content = archive
                    .read_text(index, limits.part_bytes(part.kind))
                    .unwrap_or_else(|error| panic!("{label}: {error}"));
                assert_guard_covers_tree(content.as_str(), &label);
            }
        }
    }

    #[test]
    fn the_xml_guard_bounds_generated_trees_around_comments_pis_and_cdata() {
        const START: &str = r#"<root xmlns:p="urn:one" key='>'>"#;
        const CHILD: &str = r#"<p:字 xmlns:p="urn:two" p:測量  ="value" x="y"/>"#;
        let mut cases = Vec::from([format!("<!--><?-->{START}{CHILD}</root>")]);
        for content in [
            "",
            ">",
            "- < = > \" ' ? ]",
            "]] ? - '<='",
            "> <? next [ xmlns =",
        ] {
            let comment = format!("<!--{content}-->");
            let pi = if content.is_empty() {
                "<?probe?>".to_owned()
            } else {
                format!("<?probe {content}?>")
            };
            let cdata = format!("<![CDATA[{content}]]>");
            for snippet in [comment, pi] {
                cases.push(format!("{snippet}{START}{CHILD}</root>"));
                cases.push(format!("{START}<first/>{snippet}{CHILD}</root>"));
                cases.push(format!("{START}text{snippet}more{CHILD}</root>"));
                cases.push(format!("{START}{CHILD}</root>{snippet}"));
            }
            cases.push(format!("{START}<first/>{cdata}{CHILD}</root>"));
            cases.push(format!("{START}text{cdata}more{CHILD}</root>"));
        }
        for (index, source) in cases.iter().enumerate() {
            assert_guard_covers_tree(source, &format!("generated case {index}"));
        }
    }

    #[test]
    fn the_xml_guard_covers_tree_namespace_uris_at_the_limit() {
        let uri = "u".repeat(XML_LIMITS.namespace_uri_bytes);
        let part = |suffix| format!("<root xmlns:p='{uri}{suffix}'><p:item/></root>");
        assert_guard_covers_tree(&part(""), "namespace at the limit");
        let budget = Limits::default().budget();
        assert!(matches!(
            parse(&part("a"), &budget),
            Err(ParseError::Preflight(Refusal::NamespaceUriLength))
        ));
    }

    #[test]
    fn node_budget_rejects_well_formed_xml_separately_from_syntax_errors() {
        let source = "<root><child>value</child></root>";
        let budget = Limits::default().budget();
        assert!(parse_with_limit(source, 4, &budget).is_ok());
        assert!(matches!(
            parse_with_limit(source, 3, &budget),
            Err(ParseError::NodeLimit)
        ));
        assert!(matches!(
            parse_with_limit("<root>", 3, &budget),
            Err(ParseError::Malformed(_))
        ));
    }

    #[test]
    fn parses_a_utf16_declaration_in_already_decoded_text() {
        let source = "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\r\n<root/>";
        let budget = Budget::new(u64::MAX, u64::MAX);
        let xml = parse(source, &budget).unwrap();
        let (span, line, column, _) = Positions::new(&xml, false)
            .element(&budget, xml.root_element())
            .unwrap();
        assert_eq!(&source[span.start as usize..span.end as usize], "<root/>");
        assert_eq!((line, column), (2, 1));
    }

    fn wide_part() -> String {
        let mut tag = String::from("<row");
        for index in 0..256 {
            write!(tag, " a{index:04}='v'").unwrap();
        }
        tag.push_str("/>");
        let uri = "u".repeat(256);
        format!("<root xmlns='{uri}'>{}</root>", tag.repeat(256))
    }

    // 258 start markers, 65,537 equals signs, 8,355,840 pairs, U=256, N=5,
    // one declaration and 657,174 UTF-8 bytes.
    const WIDE_PART_STEPS: u64 = 42_573_859;

    #[test]
    fn prefix_lookup_charges_the_decoded_byte_length() {
        let source = "<root xmlns:p='one' xmlns:q='two'><p:item>ééééé</p:item></root>";
        let budget = Limits::default().budget();
        assert!(parse(source, &budget).is_ok());
        // 20 steps before the prefix bytes; two declarations over 68 bytes add 3 steps, not 2.
        assert_eq!(budget.used().steps, 23);
    }

    #[test]
    fn the_prefix_byte_charge_can_refuse_a_part_before_parsing() {
        const LIMIT: u64 = 6;
        let source = format!(
            "<root xmlns:p='urn:plain'><p:item/>{}",
            "an ordinary note ".repeat(24)
        );
        assert!((source.len() as u64).div_ceil(64) > LIMIT);
        assert!(matches!(
            parse(&source, &Budget::new(u64::MAX, LIMIT)),
            Err(ParseError::Budget(Spent::Steps { limit: LIMIT }))
        ));
        assert!(matches!(
            parse(&source, &Budget::new(u64::MAX, u64::MAX)),
            Err(ParseError::Malformed(_))
        ));
    }

    #[test]
    fn a_wide_xml_part_charges_the_full_parser_estimate() {
        let budget = Limits::default().budget();
        let part = wide_part();
        assert!(parse(&part, &budget).is_ok());
        assert_eq!(budget.used().steps, WIDE_PART_STEPS);
    }

    #[test]
    fn a_package_step_limit_allows_two_wide_xml_parts_but_not_three() {
        const LIMIT: u64 = 100_000_000;
        let limits = Limits {
            max_steps: LIMIT,
            ..Limits::default()
        };
        let part = wide_part();
        let template = TwbxBuilder::new().file("template/template.xml", TEMPLATE_XML);
        let two = template
            .file(
                "template/database/objects/properties/alpha.xml",
                part.as_str(),
            )
            .file(
                "template/database/objects/properties/beta.xml",
                part.as_str(),
            );
        let read = |builder: TwbxBuilder| {
            read_inventory(Cursor::new(builder.build()), "synthetic.accdt", &limits)
        };
        let accepted = read(two.clone()).unwrap();
        assert_eq!(accepted.coverage.xml.parts, 3);
        assert!(accepted.inventory.budget_used.steps >= 2 * WIDE_PART_STEPS);
        assert!(matches!(
            read(two.file(
                "template/database/objects/properties/gamma.xml",
                part.as_str()
            )),
            Err(Error::Budget(Spent::Steps { limit: LIMIT }))
        ));
    }

    #[test]
    fn malformed_xml_keeps_the_parser_charge() {
        let source = "<root a='x' b='y'>";
        let budget = Budget::new(u64::MAX, 5);
        assert!(matches!(
            parse(source, &budget),
            Err(ParseError::Malformed(_))
        ));
        assert_eq!(budget.used().steps, 5);
        let budget = Budget::new(u64::MAX, 4);
        assert!(matches!(
            parse(source, &budget),
            Err(ParseError::Budget(Spent::Steps { limit: 4 }))
        ));
    }

    #[test]
    fn positional_paths_are_namespace_aware_and_hide_row_names() {
        let budget = Budget::new(u64::MAX, u64::MAX);
        let doc = parse(
            "<root><dataroot><A><B/><C/></A><D/></dataroot></root>",
            &budget,
        )
        .unwrap();
        let cell = doc.descendants().find(|&node| is(node, None, "C")).unwrap();
        assert_eq!(
            Positions::new(&doc, true).element(&budget, cell).unwrap().3,
            "/root/dataroot/*[1]/*[2]"
        );
        let source = format!("<s:schema xmlns:s=\"{XSD}\"><s:element/><s:element/></s:schema>");
        let doc = parse(&source, &budget).unwrap();
        let second = children(&budget, Some(doc.root_element()))
            .nth(1)
            .unwrap()
            .unwrap();
        assert_eq!(
            Positions::new(&doc, false)
                .element(&budget, second)
                .unwrap()
                .3,
            "/xsd:schema/xsd:element[2]"
        );
    }

    #[test]
    fn indexed_columns_count_unicode_scalars_across_checkpoints() {
        let source = format!("<root>\r\nx{}<child id=\"1\"/></root>", "é".repeat(150));
        let budget = Budget::new(u64::MAX, u64::MAX);
        let doc = parse(&source, &budget).unwrap();
        let node = children(&budget, Some(doc.root_element()))
            .next()
            .unwrap()
            .unwrap();
        let attribute = node.attributes().next().unwrap();
        let positions = Positions::new(&doc, false);
        assert!(positions.index.get().is_none());
        let (span, line, column, path) = positions.at(&budget, node, attribute.range()).unwrap();
        assert!(positions.index.get().is_some());
        assert_eq!((line, column), (2, 159));
        assert_eq!(
            source.get(span.start as usize..span.end as usize),
            Some("id=\"1\"")
        );
        assert_eq!(path, "/root/child");
    }
}
