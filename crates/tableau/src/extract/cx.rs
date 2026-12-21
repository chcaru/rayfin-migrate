//! Extraction context: element and attribute tracking, locations, ids and diagnostics.

use std::collections::{BTreeMap, HashSet};

use rfm_ir::workbook::GenericElement;
use rfm_ir::{Diagnostic, DiagnosticCode, NodeId, SourceLocation, Span};
use roxmltree::{Document, Node};

use super::codes;

/// Namespace of Tableau's `user:` attributes.
pub(crate) const USER_NS: &str = "http://www.tableausoftware.com/xml/user";

/// The XML namespace (`xml:base` and the like).
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// The element name without a feature-flag prefix (`_.fcp.<Flag>.true...<name>`).
pub(crate) fn local<'a>(node: Node<'a, '_>) -> &'a str {
    strip_flag(node.tag_name().name())
}

/// Removes a feature-flag prefix from an element name.
pub(crate) fn strip_flag(name: &str) -> &str {
    name.strip_prefix("_.fcp.")
        .and_then(|rest| rest.find("...").map(|at| &rest[at + 3..]))
        .unwrap_or(name)
}

/// The child elements of a node.
pub(crate) fn elements<'a, 'input>(
    node: Node<'a, 'input>,
) -> impl Iterator<Item = Node<'a, 'input>> {
    node.children().filter(Node::is_element)
}

/// The qualified name of an attribute: `user:` for the Tableau user namespace, `xml:` for the
/// XML namespace, and `{uri}` for any other namespace.
pub(crate) fn qualified_name(attribute: &roxmltree::Attribute<'_, '_>) -> String {
    match attribute.namespace() {
        None => attribute.name().to_owned(),
        Some(USER_NS) => format!("user:{}", attribute.name()),
        Some(XML_NS) => format!("xml:{}", attribute.name()),
        Some(uri) => format!("{{{uri}}}{}", attribute.name()),
    }
}

/// The extraction context.
pub(crate) struct Cx<'a, 'input> {
    pub(crate) doc: &'a Document<'input>,
    xml: &'input str,
    line_starts: Vec<usize>,
    consumed: Vec<bool>,
    generic: Vec<bool>,
    attributes: HashSet<(usize, usize)>,
    generic_attributes: HashSet<(usize, usize)>,
    ids: HashSet<String>,
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) max_depth: usize,
}

impl<'a, 'input> Cx<'a, 'input> {
    pub(crate) fn new(doc: &'a Document<'input>, xml: &'input str, max_depth: usize) -> Self {
        let mut line_starts = vec![0];
        line_starts.extend(
            xml.bytes()
                .enumerate()
                .filter(|(_, byte)| *byte == b'\n')
                .map(|(at, _)| at + 1),
        );
        let node_count = doc.descendants().count() + 1;
        Self {
            doc,
            xml,
            line_starts,
            consumed: vec![false; node_count],
            generic: vec![false; node_count],
            attributes: HashSet::new(),
            generic_attributes: HashSet::new(),
            ids: HashSet::new(),
            diagnostics: Vec::new(),
            max_depth,
        }
    }

    /// Marks an element as represented in the IR.
    pub(crate) fn take(&mut self, node: Node<'_, '_>) {
        if let Some(slot) = self.consumed.get_mut(node.id().get_usize()) {
            *slot = true;
        }
    }

    /// Whether an element was marked consumed.
    pub(crate) fn is_consumed(&self, node: Node<'_, '_>) -> bool {
        self.consumed
            .get(node.id().get_usize())
            .copied()
            .unwrap_or(false)
    }

    /// Whether an attribute of an element was read.
    pub(crate) fn is_attribute_read(&self, node: Node<'_, '_>, index: usize) -> bool {
        self.attributes.contains(&(node.id().get_usize(), index))
    }

    /// Marks an element as kept only generically (a `GenericElement` or an attribute map).
    fn take_generic(&mut self, node: Node<'_, '_>) {
        self.take(node);
        if let Some(slot) = self.generic.get_mut(node.id().get_usize()) {
            *slot = true;
        }
    }

    /// Whether an element is kept only generically.
    pub(crate) fn is_generic(&self, node: Node<'_, '_>) -> bool {
        self.generic
            .get(node.id().get_usize())
            .copied()
            .unwrap_or(false)
    }

    /// Whether an attribute was read into a generic attribute map.
    pub(crate) fn is_attribute_generic(&self, node: Node<'_, '_>, index: usize) -> bool {
        self.generic_attributes
            .contains(&(node.id().get_usize(), index))
    }

    fn find_attr(
        &mut self,
        node: Node<'a, 'input>,
        namespace: Option<&str>,
        name: &str,
    ) -> Option<&'a str> {
        let (index, attribute) = node
            .attributes()
            .enumerate()
            .find(|(_, a)| a.namespace() == namespace && a.name() == name)?;
        self.attributes.insert((node.id().get_usize(), index));
        Some(attribute.value())
    }

    /// Reads an attribute without a namespace.
    pub(crate) fn attr(&mut self, node: Node<'a, 'input>, name: &str) -> Option<&'a str> {
        self.find_attr(node, None, name)
    }

    /// Reads an attribute as an owned string.
    pub(crate) fn string(&mut self, node: Node<'a, 'input>, name: &str) -> Option<String> {
        self.attr(node, name).map(str::to_owned)
    }

    /// Reads every `user:` attribute, by local name.
    pub(crate) fn user_attrs(&mut self, node: Node<'a, 'input>) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for (index, attribute) in node.attributes().enumerate() {
            if attribute.namespace() == Some(USER_NS) {
                self.attributes.insert((node.id().get_usize(), index));
                self.generic_attributes
                    .insert((node.id().get_usize(), index));
                out.insert(attribute.name().to_owned(), attribute.value().to_owned());
            }
        }
        out
    }

    /// Reads every attribute, by qualified name, into a generic map; the element counts as
    /// kept generically.
    pub(crate) fn all_attrs(&mut self, node: Node<'a, 'input>) -> BTreeMap<String, String> {
        self.take_generic(node);
        let mut out = BTreeMap::new();
        for (index, attribute) in node.attributes().enumerate() {
            self.attributes.insert((node.id().get_usize(), index));
            self.generic_attributes
                .insert((node.id().get_usize(), index));
            out.insert(qualified_name(&attribute), attribute.value().to_owned());
        }
        out
    }

    /// Reads the attributes other than the named unqualified one, in document order.
    pub(crate) fn ordered_attrs(
        &mut self,
        node: Node<'a, 'input>,
        except: Option<&str>,
    ) -> Vec<(String, String)> {
        node.attributes()
            .enumerate()
            .filter(|(_, a)| a.namespace().is_some() || Some(a.name()) != except)
            .map(|(i, a)| {
                self.attributes.insert((node.id().get_usize(), i));
                (qualified_name(&a), a.value().to_owned())
            })
            .collect()
    }

    /// Reads the listed attributes that are present, by name.
    pub(crate) fn attrs_named(
        &mut self,
        node: Node<'a, 'input>,
        names: &[&str],
    ) -> BTreeMap<String, String> {
        names
            .iter()
            .filter_map(|name| self.string(node, name).map(|v| ((*name).to_owned(), v)))
            .collect()
    }

    /// Reads a `true`/`false` attribute (`yes`/`no`, as in `aliases@enabled`, is accepted too).
    /// Other values are reported and read as absent.
    pub(crate) fn bool(&mut self, node: Node<'a, 'input>, name: &str) -> Option<bool> {
        match self.attr(node, name)? {
            "true" | "yes" => Some(true),
            "false" | "no" => Some(false),
            other => {
                self.invalid(node, name, other, "true, false, yes or no");
                None
            }
        }
    }

    /// Reads an integer attribute. Other values are reported and read as absent.
    pub(crate) fn int(&mut self, node: Node<'a, 'input>, name: &str) -> Option<i64> {
        let value = self.attr(node, name)?;
        match value.trim().parse() {
            Ok(number) => Some(number),
            Err(_) => {
                self.invalid(node, name, value, "an integer");
                None
            }
        }
    }

    fn invalid(&mut self, node: Node<'a, 'input>, name: &str, value: &str, expected: &str) {
        self.report(
            Diagnostic::warning(
                codes::INVALID_VALUE,
                format!("<{}> {name}={value:?} is not {expected}", local(node)),
            ),
            node,
        );
    }

    /// Reads an attribute into a vocabulary enum; values outside the vocabulary are kept and
    /// reported.
    pub(crate) fn vocab<T>(
        &mut self,
        node: Node<'a, 'input>,
        name: &str,
        parse: impl Fn(&str) -> T,
        is_unknown: impl Fn(&T) -> bool,
    ) -> Option<T> {
        let value = self.attr(node, name)?;
        let parsed = parse(value);
        if is_unknown(&parsed) {
            self.report(
                Diagnostic::warning(
                    codes::UNKNOWN_VALUE,
                    format!("<{}> {name}={value:?} is not a known value", local(node)),
                ),
                node,
            );
        }
        Some(parsed)
    }

    /// Reports a missing required attribute.
    pub(crate) fn missing(&mut self, node: Node<'a, 'input>, name: &str) {
        self.report(
            Diagnostic::warning(
                codes::MISSING_ATTRIBUTE,
                format!("<{}> has no {name} attribute and is skipped", local(node)),
            ),
            node,
        );
    }

    /// Reports that recursion stopped at the depth limit.
    pub(crate) fn too_deep(&mut self, node: Node<'a, 'input>) {
        self.report(
            Diagnostic::warning(
                codes::TOO_DEEP,
                format!(
                    "<{}> nests deeper than {} levels; the deeper part is not extracted",
                    local(node),
                    self.max_depth
                ),
            ),
            node,
        );
    }

    /// Pushes a diagnostic located at `node`.
    pub(crate) fn report(&mut self, diagnostic: Diagnostic, node: Node<'_, '_>) {
        let location = self.location(node);
        self.diagnostics.push(diagnostic.with_location(location));
    }

    /// Pushes a diagnostic.
    pub(crate) fn push(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    /// Pushes a warning located at `node`.
    pub(crate) fn warn(&mut self, code: DiagnosticCode, message: String, node: Node<'_, '_>) {
        self.report(Diagnostic::warning(code, message), node);
    }

    /// The first child element with a local name, marked consumed.
    pub(crate) fn child(&mut self, node: Node<'a, 'input>, tag: &str) -> Option<Node<'a, 'input>> {
        let child = elements(node).find(|child| local(*child) == tag)?;
        self.take(child);
        Some(child)
    }

    /// All child elements with a local name, marked consumed.
    pub(crate) fn children(&mut self, node: Node<'a, 'input>, tag: &str) -> Vec<Node<'a, 'input>> {
        let children: Vec<_> = elements(node)
            .filter(|child| local(*child) == tag)
            .collect();
        for child in &children {
            self.take(*child);
        }
        children
    }

    /// The text of the first child with a local name (consumed), if non-empty.
    pub(crate) fn child_text(&mut self, node: Node<'a, 'input>, tag: &str) -> Option<String> {
        self.child(node, tag)
            .map(text)
            .filter(|text| !text.is_empty())
    }

    /// The texts of all children with a local name (consumed).
    pub(crate) fn child_texts(&mut self, node: Node<'a, 'input>, tag: &str) -> Vec<String> {
        self.children(node, tag).into_iter().map(text).collect()
    }

    /// A unique id: `id` itself, or `id` with a `~n` suffix when it is taken (reported).
    pub(crate) fn unique(&mut self, id: NodeId, node: Node<'_, '_>) -> NodeId {
        if self.ids.insert(id.as_str().to_owned()) {
            return id;
        }
        let mut n = 2_u32;
        loop {
            let candidate = format!("{}~{n}", id.as_str());
            if let Ok(candidate_id) = NodeId::parse(&candidate) {
                if self.ids.insert(candidate.clone()) {
                    self.warn(
                        codes::DUPLICATE_ID,
                        format!("duplicate node id {id}; this node is {candidate_id}"),
                        node,
                    );
                    return candidate_id;
                }
            } else {
                return id;
            }
            n += 1;
        }
    }

    /// Captures an element and its subtree without interpretation, marking it consumed.
    pub(crate) fn generic(&mut self, node: Node<'a, 'input>, depth: usize) -> GenericElement {
        self.take_generic(node);
        let attributes = self.all_attrs(node);
        let own_text: String = node
            .children()
            .filter(Node::is_text)
            .filter_map(|child| child.text())
            .collect();
        let text = Some(own_text).filter(|text| !text.trim().is_empty());
        let mut children = Vec::new();
        if depth >= self.max_depth {
            if elements(node).next().is_some() {
                self.too_deep(node);
            }
        } else {
            for child in elements(node) {
                children.push(self.generic(child, depth + 1));
            }
        }
        GenericElement {
            tag: local(node).to_owned(),
            attributes,
            text,
            children,
        }
    }

    /// The location of an element.
    pub(crate) fn location(&self, node: Node<'_, '_>) -> SourceLocation {
        let range = node.range();
        let start = range.start.min(self.xml.len());
        let line_index = self.line_starts.partition_point(|&s| s <= start).max(1) - 1;
        let line_start = self.line_starts.get(line_index).copied().unwrap_or(0);
        let column = self
            .xml
            .get(line_start..start)
            .map_or(0, |prefix| prefix.chars().count());
        SourceLocation {
            // A workbook is one document.
            document: None,
            span: Span::new(start as u64, range.end as u64),
            line: u32::try_from(line_index + 1).unwrap_or(u32::MAX),
            column: u32::try_from(column + 1).unwrap_or(u32::MAX),
            path: element_path(node),
        }
    }
}

/// The concatenated text content of an element's direct text children.
pub(crate) fn text(node: Node<'_, '_>) -> String {
    node.children()
        .filter(Node::is_text)
        .filter_map(|child| child.text())
        .collect()
}

/// `/workbook/worksheets/worksheet[3]`: element names from the root, with the 1-based
/// position among same-named siblings where there is more than one.
fn element_path(node: Node<'_, '_>) -> String {
    let mut segments: Vec<String> = node
        .ancestors()
        .filter(Node::is_element)
        .map(|element| {
            let name = element.tag_name().name();
            let same =
                |other: &Node<'_, '_>| other.is_element() && other.tag_name() == element.tag_name();
            let before = element.prev_siblings().skip(1).filter(same).count();
            let after = element.next_siblings().skip(1).filter(same).count();
            if before + after == 0 {
                name.to_owned()
            } else {
                format!("{name}[{}]", before + 1)
            }
        })
        .collect();
    segments.reverse();
    let mut path = String::new();
    for segment in segments {
        path.push('/');
        path.push_str(&segment);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_flag_prefixes_are_removed() {
        assert_eq!(
            strip_flag("_.fcp.CustomThemes.true...style-theme"),
            "style-theme"
        );
        assert_eq!(strip_flag("_.fcp.X.false...zone"), "zone");
        assert_eq!(strip_flag("style"), "style");
        assert_eq!(strip_flag("_.fcp.broken"), "_.fcp.broken");
    }

    #[test]
    fn locations_have_lines_columns_and_paths() {
        let xml = "<a>\n  <b/><b>\n é<c/></b></a>";
        let doc = Document::parse(xml).unwrap();
        let cx = Cx::new(&doc, xml, 8);
        let c = doc.descendants().find(|n| n.has_tag_name("c")).unwrap();
        let location = cx.location(c);
        assert_eq!((location.line, location.column), (3, 3));
        assert_eq!(location.path, "/a/b[2]/c");
        assert_eq!(
            &xml[location.span.start as usize..location.span.end as usize],
            "<c/>"
        );
    }
}
