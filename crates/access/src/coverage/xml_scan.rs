mod finish;

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::hash_map::Entry;

use rfm_ir::Severity;
use roxmltree::{Attribute, Node};

use super::XmlCoverage;
use super::rules::{self, Attr, Element, Shape};
use crate::diagnose::{Reports, try_report};
use crate::working::{BTreeMap, HashMap, String, Vec};
use crate::{Part, PartKind, codes, xml};
use rfm_bounded::budget::{Budget, Kept, Spent};

#[derive(Default)]
pub(crate) struct XmlScan {
    result: XmlCoverage,
    paths: Paths,
    ignored: BTreeMap<(PathId, &'static str), ElementCount>,
    generic: BTreeMap<PathId, ElementCount>,
    unhandled: BTreeMap<PathId, ElementCount>,
    unhandled_attributes: BTreeMap<(PathId, NameId), u64>,
    ignored_attributes: BTreeMap<(PathId, NameId), (&'static str, u64)>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct PathId(usize);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct NameId(usize);

#[derive(Default)]
struct ElementCount {
    occurrences: u64,
    elements: u64,
}

impl ElementCount {
    fn add(&mut self, elements: u64) {
        self.occurrences += 1;
        self.elements += elements;
    }
}

#[derive(Default)]
struct Paths {
    names: BTreeMap<Kept, NameId>,
    spelling: Vec<Kept>,
    ids: HashMap<(Option<PathId>, NameId), PathId>,
    segments: Vec<Segment>,
    #[cfg(test)]
    rendered: std::rc::Rc<std::cell::Cell<usize>>,
}

struct Segment {
    name: NameId,
    parent: Option<PathId>,
    depth: usize,
    len: usize,
}

impl Paths {
    fn intern_name(&mut self, budget: &Budget, name: &str) -> Result<NameId, Spent> {
        budget.ordered_probe(self.names.len(), name.len())?;
        if let Some(&id) = self.names.get(name) {
            return Ok(id);
        }
        let id = NameId(self.spelling.len());
        budget.record::<Kept>()?;
        budget.record::<(Kept, NameId)>()?;
        let name = budget.keep(name)?;
        self.spelling.push(name.clone());
        budget.ordered_probe(self.names.len(), name.len())?;
        self.names.insert(name, id);
        Ok(id)
    }

    fn name(&self, id: NameId) -> &str {
        &self.spelling[id.0]
    }

    fn intern(
        &mut self,
        budget: &Budget,
        parent: Option<PathId>,
        name: &str,
    ) -> Result<PathId, Spent> {
        let len = name.len();
        let name = self.intern_name(budget, name)?;
        Ok(match self.ids.entry((parent, name)) {
            Entry::Occupied(entry) => *entry.get(),
            Entry::Vacant(entry) => {
                budget.record::<((Option<PathId>, NameId), PathId)>()?;
                budget.record::<Segment>()?;
                let id = PathId(self.segments.len());
                self.segments.push(Segment {
                    parent,
                    name,
                    depth: parent.map_or(0, |id| 1 + self.segments[id.0].depth),
                    len: len + parent.map_or(0, |id| 1 + self.segments[id.0].len),
                });
                entry.insert(id);
                id
            }
        })
    }

    fn render(&self, mut id: PathId) -> String {
        #[cfg(test)]
        self.rendered.set(self.rendered.get() + 1);

        let mut names = Vec::new();
        loop {
            let segment = &self.segments[id.0];
            names.push(self.name(segment.name));
            let Some(parent) = segment.parent else { break };
            id = parent;
        }
        names.reverse();
        names.join("/")
    }

    fn cmp(&self, mut a: PathId, mut b: PathId) -> Ordering {
        let a_depth = self.segments[a.0].depth;
        let b_depth = self.segments[b.0].depth;
        for _ in b_depth..a_depth {
            a = self.segments[a.0].parent.unwrap_or(a);
        }
        for _ in a_depth..b_depth {
            b = self.segments[b.0].parent.unwrap_or(b);
        }
        if a == b {
            return a_depth.cmp(&b_depth);
        }
        let mut depth = a_depth.min(b_depth);
        while let (Some(a_parent), Some(b_parent)) =
            (self.segments[a.0].parent, self.segments[b.0].parent)
        {
            if a_parent == b_parent {
                break;
            }
            a = a_parent;
            b = b_parent;
            depth -= 1;
        }
        let a_name = self.name(self.segments[a.0].name).as_bytes();
        let b_name = self.name(self.segments[b.0].name).as_bytes();
        // A slash can sort after a name byte, e.g. `a-b` sorts before `a/b`.
        if let Some(&next) = b_name.strip_prefix(a_name).and_then(|rest| rest.first())
            && depth < a_depth
        {
            return b'/'.cmp(&next);
        }
        if let Some(&next) = a_name.strip_prefix(b_name).and_then(|rest| rest.first())
            && depth < b_depth
        {
            return next.cmp(&b'/');
        }
        a_name.cmp(b_name)
    }

    fn comparison_width(&self, id: PathId) -> usize {
        let segment = &self.segments[id.0];
        // Comparing two paths can also walk both chains of parents.
        3 * segment.len + 2 * 64 * (1 + segment.depth)
    }
}

#[derive(Default)]
struct Findings<'a, 'input> {
    elements: BTreeMap<PathId, (u64, Node<'a, 'input>)>,
    attributes: BTreeMap<(PathId, NameId), (u64, Node<'a, 'input>, Attribute<'a, 'input>)>,
}

impl XmlScan {
    pub(crate) fn read(
        &mut self,
        part: &Part,
        root: Node<'_, '_>,
        row_name: Option<&str>,
        omitted: bool,
        positions: &xml::Positions<'_, '_>,
        diagnostics: &mut Reports<'_>,
    ) -> Result<(), Spent> {
        let budget = diagnostics.budget();
        self.result.parts += 1;
        let mut findings = Findings::default();
        let prefix = self.paths.intern(budget, None, prefix(part.kind))?;
        let mut pending = Vec::from([(
            root,
            if omitted {
                Element::Unhandled
            } else {
                rules::root(budget, part, root)?
            },
            self.paths
                .intern(budget, Some(prefix), element_name(budget, root)?)?,
        )]);
        while let Some((node, class, path)) = pending.pop() {
            budget.step(1)?;
            let shape = match class {
                Element::Typed(shape) => {
                    self.result.coverage.elements.total += 1;
                    self.result.coverage.elements.consumed += 1;
                    Some(shape)
                }
                Element::Generic => {
                    let counts = &mut self.result.coverage.elements;
                    counts.total += 1;
                    counts.consumed += 1;
                    counts.generic += 1;
                    budget.entry(&mut self.generic, path)?.add(1);
                    None
                }
                Element::Ignore(reason) => {
                    self.ignore(budget, node, path, reason)?;
                    continue;
                }
                Element::Unhandled => {
                    self.unhandled(budget, node, path, &mut findings)?;
                    continue;
                }
            };
            self.attributes(budget, node, shape, path, &mut findings)?;
            let mask = matches!(shape, Some(Shape::RowsData | Shape::Row));
            for child in budget.visits(node.children().rev()) {
                let child = child?;
                if !child.is_element() {
                    continue;
                }
                let name = if mask {
                    "*"
                } else {
                    element_name(budget, child)?
                };
                pending.push((
                    child,
                    match shape {
                        Some(shape) => rules::child(budget, shape, child, row_name)?,
                        None => Element::Unhandled,
                    },
                    self.paths.intern(budget, Some(path), name)?,
                ));
            }
        }
        findings.report(part, &self.paths, positions, diagnostics)
    }

    fn ignore(
        &mut self,
        budget: &Budget,
        node: Node<'_, '_>,
        path: PathId,
        reason: &'static str,
    ) -> Result<(), Spent> {
        let elements = subtree_elements(budget, node)?;
        self.result.coverage.elements.total += elements;
        self.result.coverage.elements.ignored += elements;
        budget
            .entry(&mut self.ignored, (path, reason))?
            .add(elements);
        Ok(())
    }

    fn unhandled<'a, 'input>(
        &mut self,
        budget: &Budget,
        node: Node<'a, 'input>,
        path: PathId,
        findings: &mut Findings<'a, 'input>,
    ) -> Result<(), Spent> {
        let elements = subtree_elements(budget, node)?;
        self.result.coverage.elements.total += elements;
        self.result.coverage.elements.unhandled += elements;
        budget.entry(&mut self.unhandled, path)?.add(elements);
        findings.elements.entry(path).or_insert((0, node)).0 += 1;
        Ok(())
    }

    fn attributes<'a, 'input>(
        &mut self,
        budget: &Budget,
        node: Node<'a, 'input>,
        shape: Option<Shape>,
        path: PathId,
        findings: &mut Findings<'a, 'input>,
    ) -> Result<(), Spent> {
        for attribute in node.attributes() {
            budget.step(1)?;
            let counts = &mut self.result.coverage.attributes;
            counts.total += 1;
            match rules::attribute(shape, attribute) {
                Attr::Typed => counts.consumed += 1,
                Attr::Generic => {
                    counts.consumed += 1;
                    counts.generic += 1;
                }
                Attr::Ignore(reason) => {
                    counts.ignored += 1;
                    let name = self
                        .paths
                        .intern_name(budget, &attribute_name(budget, node, attribute)?)?;
                    let row = budget.entry(&mut self.ignored_attributes, (path, name))?;
                    *row = (reason, row.1 + 1);
                }
                Attr::Unhandled => {
                    counts.unhandled += 1;
                    let name = self
                        .paths
                        .intern_name(budget, &attribute_name(budget, node, attribute)?)?;
                    let key = (path, name);
                    *budget.entry(&mut self.unhandled_attributes, key)? += 1;
                    findings
                        .attributes
                        .entry(key)
                        .or_insert((0, node, attribute))
                        .0 += 1;
                }
            }
        }
        Ok(())
    }
}

impl Findings<'_, '_> {
    fn report(
        self,
        part: &Part,
        paths: &Paths,
        positions: &xml::Positions<'_, '_>,
        diagnostics: &mut Reports<'_>,
    ) -> Result<(), Spent> {
        let budget = diagnostics.budget();
        budget.step(self.elements.len() as u64)?;
        let mut elements: Vec<_> = self.elements.into_iter().collect();
        budget.sorting(
            elements
                .iter()
                .map(|(path, _)| paths.comparison_width(*path)),
        )?;
        elements.sort_unstable_by(|(a, _), (b, _)| paths.cmp(*a, *b));
        for (_, (occurrences, node)) in elements {
            budget.step(1)?;
            try_report(
                diagnostics,
                &part.name,
                codes::UNHANDLED_ELEMENT,
                Severity::Warning,
                || {
                    Ok((
                        Some(positions.element(budget, node)?),
                        None,
                        format!(
                            "The reader does not handle this element ({occurrences} occurrences in the part). Its subtree was not read."
                        ),
                    ))
                },
            )?;
        }
        budget.step(self.attributes.len() as u64)?;
        let mut attributes: Vec<_> = self.attributes.into_iter().collect();
        budget.sorting(
            attributes
                .iter()
                .map(|((path, name), _)| paths.comparison_width(*path) + paths.name(*name).len()),
        )?;
        attributes.sort_unstable_by(|((a_path, a_attr), _), ((b_path, b_attr), _)| {
            paths
                .cmp(*a_path, *b_path)
                .then_with(|| paths.name(*a_attr).cmp(paths.name(*b_attr)))
        });
        for (_, (occurrences, node, attribute)) in attributes {
            budget.step(1)?;
            try_report(
                diagnostics,
                &part.name,
                codes::UNHANDLED_ATTRIBUTE,
                Severity::Warning,
                || {
                    Ok((
                        Some(positions.at(budget, node, attribute.range())?),
                        None,
                        format!(
                            "The reader does not handle this attribute ({occurrences} occurrences in the part)."
                        ),
                    ))
                },
            )?;
        }
        Ok(())
    }
}

fn subtree_elements(budget: &Budget, node: Node<'_, '_>) -> Result<u64, Spent> {
    let mut count = u64::from(node.is_element());
    for child in node.descendants().skip(1) {
        budget.step(1)?;
        count += u64::from(child.is_element());
    }
    Ok(count)
}

fn element_name<'a>(budget: &Budget, node: Node<'a, '_>) -> Result<&'a str, Spent> {
    let name = node
        .document()
        .input_text()
        .get(node.range().start..)
        .and_then(|text| text.strip_prefix('<'))
        .and_then(lexical_name)
        .unwrap_or_else(|| node.tag_name().name());
    budget.work(name.len())?;
    Ok(name)
}

fn attribute_name<'a>(
    budget: &Budget,
    node: Node<'a, '_>,
    attribute: Attribute<'a, '_>,
) -> Result<Cow<'a, str>, Spent> {
    let local = attribute.name();
    let Some(namespace) = attribute.namespace() else {
        return Ok(Cow::Borrowed(local));
    };
    // Keep the prefix that the input used, even if it declares another alias for the URI.
    if let Some(name) = node
        .document()
        .input_text()
        .get(attribute.range().start..)
        .and_then(lexical_name)
    {
        budget.work(name.len())?;
        budget.work(local.len())?;
        if name
            .strip_suffix(local)
            .is_some_and(|prefix| prefix.ends_with(':'))
        {
            return Ok(Cow::Borrowed(name));
        }
    }
    for binding in budget.visits(node.namespaces()) {
        binding?;
        budget.work(namespace.len())?;
    }
    let prefix = node.lookup_prefix(namespace);
    budget.work(local.len() + prefix.map_or(0, str::len))?;
    Ok(prefix.map_or(Cow::Borrowed(local), |prefix| {
        Cow::Owned(format!("{prefix}:{local}"))
    }))
}

fn lexical_name(text: &str) -> Option<&str> {
    text.split([' ', '\t', '\r', '\n', '/', '>', '='])
        .next()
        .filter(|name| !name.is_empty())
}

fn prefix(kind: PartKind) -> &'static str {
    match kind {
        PartKind::Table => "table",
        PartKind::TableRows => "tableRows",
        PartKind::LinkedTable => "linkedTable",
        PartKind::DataMacro => "dataMacro",
        PartKind::ObjectProperties => "objectProperties",
        PartKind::Relationships => "relationships",
        PartKind::NavigationPane => "navigationPane",
        PartKind::DatabaseProperties => "databaseProperties",
        PartKind::CodeReferences => "codeReferences",
        PartKind::Template => "template",
        PartKind::Packaging => "packaging",
        _ => "",
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods, reason = "synthetic test paths")]
mod tests {
    use rfm_ir::DocumentPath;

    use super::*;

    // A scanner that renders each path eagerly builds, for every one of the 100,000 siblings,
    // a path containing the long parent name before the first sibling is processed.
    #[test]
    fn repeated_elements_and_attributes_render_only_distinct_coverage_paths() {
        let prefix = "字".repeat(crate::names::MAX_NAME_SCALARS - ":Template".len());
        let repeated = "<a/>".repeat(100_000);
        let with_attributes =
            r#"<t:TemplateFormat other="1" second="2">2</t:TemplateFormat>"#.repeat(10);
        let source = format!(
            "<{prefix}:Template xmlns:{prefix}='{ns}' xmlns:t='{ns}'>\
            {repeated}{with_attributes}</{prefix}:Template>",
            ns = xml::TEMPLATE
        );
        let budget = Budget::new(u64::MAX, u64::MAX);
        let document = xml::parse(&source, &budget).unwrap();
        let part = Part::new(
            DocumentPath::new("template/template.xml").unwrap(),
            source.len() as u64,
        );
        let positions = xml::Positions::new(&document, false);
        let mut reports = Reports::new(&budget);
        let mut scan = XmlScan::default();
        scan.read(
            &part,
            document.root_element(),
            None,
            false,
            &positions,
            &mut reports,
        )
        .unwrap();
        let rendered = std::rc::Rc::clone(&scan.paths.rendered);
        assert_eq!(rendered.get(), 0);
        let coverage = scan.finish(&budget).unwrap().coverage;
        assert_eq!(coverage.ignored[0].occurrences, 100_000);
        assert_eq!(coverage.unhandled_attributes.len(), 2);
        let paths: crate::working::BTreeSet<_> = coverage
            .ignored
            .iter()
            .map(|record| record.rule.as_str())
            .chain(
                coverage
                    .unhandled_attributes
                    .iter()
                    .map(|record| record.path.as_str()),
            )
            .collect();
        assert_eq!(rendered.get(), paths.len());
    }

    #[test]
    fn interned_paths_sort_like_their_original_strings() {
        let mut paths = Paths::default();
        let budget = Budget::new(u64::MAX, u64::MAX);
        let root = paths.intern(&budget, None, "template").unwrap();
        let first = paths.intern(&budget, Some(root), "a").unwrap();
        let nested = paths.intern(&budget, Some(first), "deep").unwrap();
        let deeper = paths.intern(&budget, Some(nested), "z").unwrap();
        let dash = paths.intern(&budget, Some(root), "a-b").unwrap();
        let dot = paths.intern(&budget, Some(root), "a.b").unwrap();
        let long = paths.intern(&budget, Some(root), "ab").unwrap();
        let unicode = paths.intern(&budget, Some(root), "字").unwrap();
        let ids = [root, first, nested, deeper, dash, dot, long, unicode];
        for a in ids {
            for b in ids {
                assert_eq!(paths.cmp(a, b), paths.render(a).cmp(&paths.render(b)));
            }
        }
    }
}
