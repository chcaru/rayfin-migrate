//! The extractor: workbook XML to the source IR ([`rfm_ir::workbook`]).
//!
//! [`extract`] parses the XML of a [`RawWorkbook`](crate::RawWorkbook) with `roxmltree` and
//! builds a [`Workbook`]. Nothing is dropped silently: after extraction a coverage pass
//! classifies every element as consumed, ignored (on [`IGNORED_ELEMENTS`], with a reason) or
//! unhandled (a `TWB0101` diagnostic), and every attribute of a consumed element as consumed,
//! ignored ([`IGNORED_ATTRIBUTES`]) or unhandled (`TWB0102`). Attributes of ignored and
//! unhandled elements are not counted. References are then checked: a field, sheet, parameter,
//! data source, set, window or packaged image that does not resolve is a `TWB04xx` diagnostic.
//! Diagnostic codes are listed in [`codes::CODES`].
//!
//! The extractor never panics on malformed input. A document that is not XML, has no
//! `<workbook>` root or exceeds the node limit is an [`ExtractError`]; anything else is read as
//! far as possible and reported. Recursion over nested elements (zones, relations, group
//! filters, folders, generic subtrees, shelf parentheses) is bounded by
//! [`ExtractOptions::max_depth`].
//!
//! Output is deterministic: lists follow document order, maps are sorted, and diagnostics are
//! sorted.

mod action;
pub mod codes;
mod coverage;
mod cx;
mod dashboard;
mod datasource;
mod fields;
mod resolve;
mod shape;
mod shelf;
mod style;
mod text;
mod window;
mod worksheet;

use rfm_ir::workbook::coverage::Coverage;
use rfm_ir::workbook::kind;
use rfm_ir::workbook::{PackagedAsset, ShapeFact, SourceIdentity, Workbook, WorkbookStyle};
use rfm_ir::{DiagnosticCode, Diagnostics, NodeId};
use roxmltree::{Document, ParsingOptions};

pub use coverage::{IGNORED_ATTRIBUTES, IGNORED_ELEMENTS};

use crate::RawWorkbook;
use cx::Cx;
use shape::shape_blank;

/// The result of extracting a workbook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extraction {
    /// The workbook.
    pub workbook: Workbook,
    /// Everything the extractor noticed, sorted.
    pub diagnostics: Diagnostics,
    /// How much of the XML the workbook represents.
    pub coverage: Coverage,
}

/// Options of [`extract_with`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractOptions {
    /// The content digest of the source file ([`crate::content_sha256`]), recorded in
    /// [`SourceIdentity::content_sha256`]. For a plain `.twb` the digest equals the file
    /// digest and is filled in when absent.
    pub content_sha256: Option<String>,
    /// Deepest nesting of recursive elements followed; deeper content is reported (`TWB0004`)
    /// and not read.
    pub max_depth: usize,
    /// Largest number of XML nodes accepted.
    pub max_nodes: u32,
}

impl Default for ExtractOptions {
    fn default() -> Self {
        Self {
            content_sha256: None,
            max_depth: 64,
            max_nodes: 50_000_000,
        }
    }
}

/// Why a workbook could not be extracted at all.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ExtractError {
    /// The document is not well-formed XML.
    #[error("the workbook is not well-formed XML (line {line}, column {column}): {message}")]
    MalformedXml {
        /// The parser's message.
        message: String,
        /// Line, from 1.
        line: u32,
        /// Column, from 1.
        column: u32,
    },
    /// The root element is not `<workbook>`.
    #[error("the document root is <{root}>, not <workbook>")]
    NotAWorkbook {
        /// The root element name.
        root: String,
    },
    /// The document has more nodes than [`ExtractOptions::max_nodes`].
    #[error("the workbook has more than {limit} XML nodes")]
    TooManyNodes {
        /// The limit.
        limit: u32,
    },
}

impl ExtractError {
    /// The diagnostic code of the error.
    #[must_use]
    pub fn code(&self) -> DiagnosticCode {
        match self {
            Self::MalformedXml { .. } => codes::MALFORMED_XML,
            Self::NotAWorkbook { .. } => codes::NOT_A_WORKBOOK,
            Self::TooManyNodes { .. } => codes::LIMIT_EXCEEDED,
        }
    }
}

/// Extracts a workbook with default options.
///
/// # Errors
///
/// See [`ExtractError`].
pub fn extract(raw: &RawWorkbook) -> Result<Extraction, ExtractError> {
    extract_with(raw, &ExtractOptions::default())
}

/// Extracts a workbook.
///
/// # Errors
///
/// See [`ExtractError`].
pub fn extract_with(
    raw: &RawWorkbook,
    options: &ExtractOptions,
) -> Result<Extraction, ExtractError> {
    let parsing = ParsingOptions {
        allow_dtd: false,
        nodes_limit: options.max_nodes,
        ..ParsingOptions::default()
    };
    let doc = Document::parse_with_options(&raw.xml, parsing).map_err(|error| match error {
        roxmltree::Error::NodesLimitReached => ExtractError::TooManyNodes {
            limit: options.max_nodes,
        },
        other => {
            let position = other.pos();
            ExtractError::MalformedXml {
                message: other.to_string(),
                line: position.row,
                column: position.col,
            }
        }
    })?;
    let root = doc.root_element();
    if cx::local(root) != "workbook" {
        return Err(ExtractError::NotAWorkbook {
            root: root.tag_name().name().to_owned(),
        });
    }

    let mut cx = Cx::new(&doc, &raw.xml, options.max_depth);
    cx.take(root);
    let content_sha256 = options
        .content_sha256
        .clone()
        .or_else(|| (!raw.source.packaged).then(|| raw.source.sha256.clone()));
    let source = SourceIdentity {
        file_name: raw.source.file_name.clone(),
        packaged: raw.source.packaged,
        twb_bytes: raw.source.twb_bytes,
        sha256: raw.source.sha256.clone(),
        content_sha256,
    };

    let mut datasources = Vec::new();
    let mut parameters = Vec::new();
    for container in cx.children(root, "datasources") {
        for node in cx.children(container, "datasource") {
            if let Some((datasource, mut params)) = datasource::datasource(&mut cx, node) {
                datasources.push(datasource);
                parameters.append(&mut params);
            }
        }
    }
    let mut worksheets = Vec::new();
    for container in cx.children(root, "worksheets") {
        for node in cx.children(container, "worksheet") {
            worksheets.extend(worksheet::worksheet(&mut cx, node));
        }
    }
    shared_view_filters(&mut cx, root, &mut worksheets);
    let mut dashboards = Vec::new();
    let mut stories = Vec::new();
    for container in cx.children(root, "dashboards") {
        for node in cx.children(container, "dashboard") {
            match dashboard::dashboard(&mut cx, node) {
                Some(dashboard::Sheet::Dashboard(sheet)) => dashboards.push(sheet),
                Some(dashboard::Sheet::Story(sheet)) => stories.push(sheet),
                None => {}
            }
        }
    }
    let mut actions = Vec::new();
    let mut action_datasources = Vec::new();
    let mut action_dependencies = Vec::new();
    let actions_owner = NodeId::root(kind::ACTION, "\u{0}actions");
    for container in cx.children(root, "actions") {
        for node in cx::elements(container).collect::<Vec<_>>() {
            actions.extend(action::action(&mut cx, node));
        }
        action_datasources.extend(fields::datasource_uses(&mut cx, container));
        action_dependencies.extend(fields::dependencies(&mut cx, container, &actions_owner));
    }
    let mut windows = Vec::new();
    for container in cx.children(root, "windows") {
        windows.extend(window::windows(&mut cx, container));
    }
    let style: WorkbookStyle = style::workbook_style(&mut cx, root);
    let mut custom_shapes = Vec::new();
    let mut shape_facts = Vec::new();
    for external in cx.children(root, "external") {
        for shapes in cx.children(external, "shapes") {
            for shape in cx.children(shapes, "shape") {
                if let Some(name) = cx.string(shape, "name") {
                    match shape_blank(&cx::text(shape)) {
                        Some(false) => {}
                        blank => shape_facts.push(ShapeFact {
                            name: name.clone(),
                            blank,
                        }),
                    }
                    custom_shapes.push(name);
                }
            }
        }
    }
    let mut map_sources = Vec::new();
    for container in cx.children(root, "mapsources") {
        for source in cx.children(container, "mapsource") {
            map_sources.extend(cx.string(source, "name"));
        }
    }
    let datagraph = cx
        .child(root, "datagraph")
        .map(|graph| cx.generic(graph, 0));
    let assets = raw
        .assets
        .iter()
        .map(|asset| PackagedAsset {
            name: asset.name.clone(),
            size: asset.size,
            kind: rfm_ir::workbook::AssetKind::classify(&asset.name),
        })
        .collect();

    let mut workbook = Workbook {
        id: NodeId::root(kind::WORKBOOK, "workbook"),
        location: cx.location(root),
        version: cx.string(root, "version"),
        source_build: cx.string(root, "source-build"),
        original_version: cx.string(root, "original-version"),
        source_platform: cx.string(root, "source-platform"),
        locale: cx.string(root, "locale"),
        source,
        datasources,
        parameters,
        worksheets,
        dashboards,
        stories,
        actions,
        windows,
        action_datasources,
        action_dependencies,
        style,
        custom_shapes,
        shape_facts,
        map_sources,
        datagraph,
        assets,
    };
    mark_filter_controls(&mut workbook);
    let coverage = coverage::coverage(&mut cx);
    let mut diagnostics = std::mem::take(&mut cx.diagnostics);
    diagnostics.extend(resolve::resolve(&mut workbook));
    Ok(Extraction {
        workbook,
        diagnostics: Diagnostics::from(diagnostics),
        coverage,
    })
}

/// Adds the filters "applied to all worksheets using this data source" to those worksheets.
/// Tableau keeps such a filter once, under `shared-views/shared-view` named for the data source,
/// and applies it as a filter of every worksheet that uses the data source; the worksheets do
/// not repeat it. The `n`th filter of the `k`th shared view is `<worksheet>/filter:shared{k}-{n}`.
fn shared_view_filters<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    root: roxmltree::Node<'a, 'input>,
    worksheets: &mut [rfm_ir::workbook::worksheet::Worksheet],
) {
    let mut views = Vec::new();
    for container in cx.children(root, "shared-views") {
        views.extend(cx.children(container, "shared-view"));
    }
    for (index, node) in views.into_iter().enumerate() {
        cx.take(node);
        let Some(datasource) = cx.string(node, "name") else {
            cx.missing(node, "name");
            continue;
        };
        fields::datasource_uses(cx, node);
        let prefix = format!("shared{}-", index + 1);
        for sheet in worksheets.iter_mut() {
            if sheet.datasources.iter().any(|use_| use_.name == datasource) {
                let mut shared = fields::filters_named(cx, node, &sheet.id, &prefix);
                // One filter, applied to every worksheet: its copies are one filter group, so
                // that a control on it, or a step on it, sets every copy.
                for (n, filter) in shared.iter_mut().enumerate() {
                    if filter.filter_group.is_none() {
                        filter.filter_group = Some(format!("{prefix}{}", n + 1));
                    }
                }
                sheet.filters.extend(shared);
            }
        }
    }
}

/// Sets [`Filter::shown_as_control`](rfm_ir::workbook::worksheet::Filter::shown_as_control)
/// for worksheet filters shown as a filter control: a `filter` card in the worksheet's window,
/// or a `filter` zone on a dashboard naming the worksheet and the field.
fn mark_filter_controls(workbook: &mut Workbook) {
    let mut controls = std::collections::BTreeSet::new();
    for window in &workbook.windows {
        for card in &window.cards {
            if card.card_type == Some(rfm_ir::workbook::CardType::Filter) {
                for field in &card.fields {
                    controls.insert((window.sheet.as_str().to_owned(), field.clone()));
                }
            }
        }
    }
    let mut stack: Vec<&rfm_ir::workbook::dashboard::Zone> = workbook
        .dashboards
        .iter()
        .flat_map(|dashboard| {
            dashboard.zones.iter().chain(
                dashboard
                    .device_layouts
                    .iter()
                    .flat_map(|layout| &layout.zones),
            )
        })
        .chain(workbook.stories.iter().flat_map(|story| &story.zones))
        .collect();
    while let Some(zone) = stack.pop() {
        if zone.zone_type == rfm_ir::workbook::ZoneType::Filter
            && let (Some(name), Some(field)) = (&zone.name, &zone.field)
        {
            controls.insert((name.clone(), field.clone()));
        }
        stack.extend(&zone.children);
    }
    for sheet in &mut workbook.worksheets {
        for filter in &mut sheet.filters {
            filter.shown_as_control =
                controls.contains(&(sheet.name.clone(), filter.field.clone()));
        }
    }
}
