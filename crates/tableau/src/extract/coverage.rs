//! The coverage pass: classifies every element and attribute after extraction.

use std::collections::BTreeMap;

use rfm_ir::Diagnostic;
use rfm_ir::workbook::coverage::{
    Counts, Coverage, GenericPath, IgnoredAttribute, IgnoredPath, UnhandledAttribute,
    UnhandledElement,
};
use roxmltree::Node;

use super::codes;
use super::cx::{self, Cx};

/// Element subtrees skipped on purpose: `(rule, reason)`. A rule is a full path or `*/` and a
/// path suffix.
pub const IGNORED_ELEMENTS: &[(&str, &str)] = &[
    (
        "workbook/windows/window/viewpoint",
        "view state of the authoring window: highlight toolbar fields, mark selection, map tools \
         (its zoom is read: see the window extractor)",
    ),
    (
        "workbook/windows/window/viewpoints",
        "view state of each sheet in a dashboard window: highlight toolbar fields, map tools (its \
         zoom is read: see the window extractor)",
    ),
    (
        "workbook/windows/window/zones",
        "view state of each sheet in a dashboard window, in the older form: highlight toolbar \
         fields, map tools (each zone's zoom is read: see the window extractor)",
    ),
    (
        "workbook/windows/window/active",
        "the zone that had focus when the workbook was saved",
    ),
    (
        "workbook/windows/window/device-preview",
        "the device the author last previewed",
    ),
    (
        "workbook/windows/window/grid",
        "dashboard grid overlay setting of the editor",
    ),
    ("workbook/thumbnails", "rendered thumbnail images of sheets"),
    (
        "workbook/document-format-change-manifest",
        "list of document features the file uses, for version compatibility checks",
    ),
    (
        "*/repository-location",
        "server publishing location (site, path, revision)",
    ),
    (
        "*/layout-cache",
        "cached layout measurements that Tableau recomputes",
    ),
    (
        "*/datasource/layout",
        "data pane display options (sorting and grouping of the field list)",
    ),
    ("*/connection/refresh", "extract refresh schedule events"),
];

/// Attributes skipped on purpose: `(element, attribute, reason)`, with `*` for any element.
pub const IGNORED_ATTRIBUTES: &[(&str, &str, &str)] = &[
    ("*", "password", "credential; never extracted"),
    ("*", "username", "credential; never extracted"),
    (
        "connection",
        "authentication",
        "authentication method of a live connection",
    ),
    ("connection", "access_mode", "extract file access mode"),
    (
        "connection",
        "author-locale",
        "locale of the author's machine",
    ),
    ("connection", "cleaning", "Data Interpreter state"),
    ("connection", "compat", "driver compatibility flag"),
    (
        "connection",
        "dataRefreshTime",
        "timestamp of the last refresh",
    ),
    (
        "connection",
        "default-settings",
        "driver default settings flag",
    ),
    ("connection", "interpretationMode", "Data Interpreter mode"),
    ("connection", "odbc-native-protocol", "driver protocol flag"),
    (
        "connection",
        "one-time-sql",
        "session initial SQL for the driver",
    ),
    (
        "connection",
        "saved-credentials-viewerid",
        "credential reference; never extracted",
    ),
    ("connection", "sslmode", "transport security setting"),
    (
        "connection",
        "update-time",
        "timestamp of the last extract update",
    ),
    ("connection", "validate", "driver validation flag"),
    ("connection", "workgroup-auth-mode", "authentication mode"),
    ("windows", "source-height", "height of the authoring window"),
    (
        "workbook",
        "xml:base",
        "server URL the workbook was opened from",
    ),
];

/// The coverage path of an element: local names from the root, with consecutive repetitions
/// collapsed to one.
pub(crate) fn path(node: Node<'_, '_>) -> String {
    let mut names: Vec<&str> = node
        .ancestors()
        .filter(Node::is_element)
        .map(cx::local)
        .collect();
    names.reverse();
    names.dedup();
    names.join("/")
}

fn rule_matches(rule: &str, path: &str) -> bool {
    match rule.strip_prefix("*/") {
        Some(suffix) => path == suffix || path.ends_with(&format!("/{suffix}")),
        None => path == rule,
    }
}

fn ignored_attribute(element: &str, attribute: &str) -> Option<&'static str> {
    IGNORED_ATTRIBUTES
        .iter()
        .find(|(e, a, _)| (*e == "*" || *e == element) && *a == attribute)
        .map(|(_, _, reason)| *reason)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Consumed,
    Ignored(usize),
    Unhandled,
}

/// Classifies the document and reports unhandled elements and attributes.
pub(crate) fn coverage(cx: &mut Cx<'_, '_>) -> Coverage {
    let doc = cx.doc;
    let mut classes: Vec<Option<Class>> = vec![None; doc.descendants().count() + 1];
    // Index of the unhandled subtree root of each unhandled element.
    let mut roots: Vec<usize> = vec![0; classes.len()];
    let mut elements = Counts::default();
    let mut attributes = Counts::default();
    let mut ignored: Vec<IgnoredPath> = IGNORED_ELEMENTS
        .iter()
        .map(|(rule, reason)| IgnoredPath {
            rule: (*rule).to_owned(),
            reason: (*reason).to_owned(),
            occurrences: 0,
            elements: 0,
        })
        .collect();
    let mut unhandled: BTreeMap<String, (u64, u64, Node<'_, '_>)> = BTreeMap::new();
    let mut root_paths: BTreeMap<usize, String> = BTreeMap::new();
    let mut generic_roots: Vec<usize> = vec![0; classes.len()];
    let mut generic: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut generic_root_paths: BTreeMap<usize, String> = BTreeMap::new();
    let mut unhandled_attributes: BTreeMap<(String, String), (u64, Node<'_, '_>)> = BTreeMap::new();
    let mut ignored_attributes: BTreeMap<(String, String), (&'static str, u64)> = BTreeMap::new();

    for node in doc.descendants().filter(Node::is_element) {
        let index = node.id().get_usize();
        let parent = node
            .parent_element()
            .and_then(|parent| classes.get(parent.id().get_usize()).copied().flatten());
        elements.total += 1;
        let class = match parent {
            Some(Class::Ignored(rule)) => Class::Ignored(rule),
            _ => {
                let path = path(node);
                if let Some(rule) = IGNORED_ELEMENTS
                    .iter()
                    .position(|(rule, _)| rule_matches(rule, &path))
                {
                    if let Some(entry) = ignored.get_mut(rule) {
                        entry.occurrences += 1;
                    }
                    Class::Ignored(rule)
                } else if cx.is_consumed(node) {
                    Class::Consumed
                } else {
                    Class::Unhandled
                }
            }
        };
        if let Some(slot) = classes.get_mut(index) {
            *slot = Some(class);
        }
        match class {
            Class::Consumed => {
                elements.consumed += 1;
                let element_path = path(node);
                if cx.is_generic(node) {
                    elements.generic += 1;
                    let parent_generic = node
                        .parent_element()
                        .is_some_and(|parent| cx.is_generic(parent));
                    let root = if parent_generic {
                        node.parent_element()
                            .and_then(|parent| generic_roots.get(parent.id().get_usize()).copied())
                            .unwrap_or(index)
                    } else {
                        index
                    };
                    if let Some(slot) = generic_roots.get_mut(index) {
                        *slot = root;
                    }
                    if root == index {
                        generic.entry(element_path.clone()).or_insert((0, 0)).0 += 1;
                        generic_root_paths.insert(index, element_path.clone());
                    }
                    if let Some(entry) = generic_root_paths
                        .get(&root)
                        .and_then(|path| generic.get_mut(path))
                    {
                        entry.1 += 1;
                    }
                }
                for (position, attribute) in node.attributes().enumerate() {
                    attributes.total += 1;
                    let name = cx::qualified_name(&attribute);
                    if cx.is_attribute_read(node, position) {
                        attributes.consumed += 1;
                        if cx.is_attribute_generic(node, position) {
                            attributes.generic += 1;
                        }
                    } else if let Some(reason) = ignored_attribute(cx::local(node), &name) {
                        attributes.ignored += 1;
                        ignored_attributes
                            .entry((element_path.clone(), name))
                            .or_insert((reason, 0))
                            .1 += 1;
                    } else {
                        attributes.unhandled += 1;
                        unhandled_attributes
                            .entry((element_path.clone(), name))
                            .or_insert((0, node))
                            .0 += 1;
                    }
                }
            }
            Class::Ignored(rule) => {
                elements.ignored += 1;
                if let Some(entry) = ignored.get_mut(rule) {
                    entry.elements += 1;
                }
            }
            Class::Unhandled => {
                elements.unhandled += 1;
                let root = match parent {
                    Some(Class::Unhandled) => node
                        .parent_element()
                        .and_then(|parent| roots.get(parent.id().get_usize()).copied())
                        .unwrap_or(index),
                    _ => index,
                };
                if let Some(slot) = roots.get_mut(index) {
                    *slot = root;
                }
                if root == index {
                    let path = path(node);
                    let entry = unhandled.entry(path.clone()).or_insert((0, 0, node));
                    entry.0 += 1;
                    root_paths.insert(index, path);
                }
                if let Some(entry) = root_paths
                    .get(&root)
                    .and_then(|path| unhandled.get_mut(path))
                {
                    entry.1 += 1;
                }
            }
        }
    }

    for (path, (occurrences, _, node)) in &unhandled {
        cx.report(
            Diagnostic::warning(
                codes::UNHANDLED_ELEMENT,
                format!("element {path} is not modelled ({occurrences} occurrences)"),
            ),
            *node,
        );
    }
    for ((path, attribute), (occurrences, node)) in &unhandled_attributes {
        cx.report(
            Diagnostic::warning(
                codes::UNHANDLED_ATTRIBUTE,
                format!(
                    "attribute {attribute} of {path} is not modelled ({occurrences} occurrences)"
                ),
            ),
            *node,
        );
    }

    Coverage {
        elements,
        attributes,
        ignored: ignored
            .into_iter()
            .filter(|entry| entry.occurrences > 0)
            .collect(),
        generic_elements: generic
            .into_iter()
            .map(|(path, (occurrences, elements))| GenericPath {
                path,
                occurrences,
                elements,
            })
            .collect(),
        unhandled_elements: unhandled
            .into_iter()
            .map(|(path, (occurrences, elements, _))| UnhandledElement {
                path,
                occurrences,
                elements,
            })
            .collect(),
        unhandled_attributes: unhandled_attributes
            .into_iter()
            .map(|((path, attribute), (occurrences, _))| UnhandledAttribute {
                path,
                attribute,
                occurrences,
            })
            .collect(),
        ignored_attributes: ignored_attributes
            .into_iter()
            .map(
                |((path, attribute), (reason, occurrences))| IgnoredAttribute {
                    path,
                    attribute,
                    reason: reason.to_owned(),
                    occurrences,
                },
            )
            .collect(),
    }
}
