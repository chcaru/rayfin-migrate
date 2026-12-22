//! Structural fingerprints (architecture section 11), at every level the pattern index reads:
//! worksheets (structural and coarse), calculations, data sources, zone groups, dashboards, and
//! assets and style. Names, captions and literal values are abstracted away; two sheets that
//! differ only in which fields they show get the same fingerprint.
//!
//! Scheme 2 reads a worksheet from what the app draws (the builder's [`ChartSpec`] and the
//! sheet's query module), not from the visual plan alone, so a sheet's title, label and tooltip
//! text, axes, headers and reference lines are part of its shape:
//!
//! - a field is `<d|c>:<dim|mea>:<str|num|date>` (discrete or continuous, its role, its value
//!   type), or `mv`, `mn` and `geo` for Measure Values, Measure Names and generated coordinates;
//! - a worksheet's *structural* text is `key=value` features joined by `; `: the title (`none`,
//!   `plain` or `styled`), the shelves, and per marks card `L<i>.<feature>`, then the axis and
//!   header options and the reference lines. Two sheets with the same structural text are drawn
//!   by the same code with different fields;
//! - its *coarse* text keeps the shelves' shape (`d` discrete, `m` continuous measure, `t`
//!   continuous date, `c` other continuous, `mv`, `mn`, `dual`), the marks and the channels
//!   that change a chart's kind (color by a field, size, shape, path, angle); a text mark is
//!   `text(m)` when it shows a measure and `text(d)` when it shows only dimensions, since a number
//!   card and a caption are different things. Within a coarse
//!   cluster, the structural features that differ are a component's props;
//! - a sheet the app cannot draw is `blocked=<constructs>` and its visual plan's shape, and its
//!   coarse text is `blocked=<constructs>` alone, so that it never clusters with drawn sheets;
//! - a calculation's *template* is its formula with comments removed, references renamed to
//!   positional `F1`, `F2` (`P1`… for parameters), string literals to `S`, numbers to `N`,
//!   whitespace collapsed and upper-cased.
//!
//! Each fingerprint is stored with the first 16 hex digits of its SHA-256.

use std::collections::{BTreeMap, BTreeSet};

use rfm_assemble::stages::Prepared;
use rfm_ir::NodeId;
use rfm_ir::app::{
    AppInput, ChartSpec, ColorSpec, FieldUseSpec, LayerSpec, Paragraph, QueryFieldRole,
    QueryFieldType, QueryModule, ReferenceSpec, ReferenceValueSpec, SheetModule, ShelfItem,
    StackSpec,
};
use rfm_ir::catalog::PatternKind;
use rfm_ir::layout::{ZoneContent, ZoneKind, ZonePlan};
use rfm_ir::semantic::{FieldKind, SemanticModel};
use rfm_ir::visual::{FieldUse, VisualPlans, WorksheetPlan};
use rfm_ir::workbook::Workbook;
use rfm_ir::workbook::datasource::{Connection, DataSource, Relation};

use crate::util::sha256;

/// Version of the fingerprint scheme: what a fingerprint text is made of and how it is hashed.
pub const SCHEME: u32 = 2;

/// Version of the fingerprint texts' vocabulary: what the tool plans and draws, which a text
/// describes. It moves with the tool even when the scheme does not (a default tooltip drawn, a
/// layer bound differently), and entries written under different vocabularies are not comparable.
/// Bump it, and append to [`VOCABULARIES`], whenever the fixtures' fingerprint texts change: a
/// test fails until then. 0 is an entry written before vocabularies were versioned.
pub const VOCABULARY: u32 = 9;

/// Every vocabulary, with the digest of the synthetic fixtures' fingerprint texts under it (the
/// conformance workbooks and the golden workbook, profiled offline): the record the vocabulary
/// test compares against. The last is [`VOCABULARY`].
pub const VOCABULARIES: &[(u32, &str)] = &[
    (
        1,
        "be1c6a7ebe43532e5492330bdad2780639d88743f90b7252bf886b3dc1c45554",
    ),
    // Measure Values drawn: worksheets the `channel` construct blocked now plan.
    (
        2,
        "f187a2301494c97a21428ffded7d2152fd34c577b48a343927032618a9272de9",
    ),
    // The golden workbook reads the clock (a `TODAY()` filter): a fixture changed, not the tool.
    (
        3,
        "e2702aa8a2662342c65be86af4544d97626f79a947984d510ac203fb56240984",
    ),
    // A conformance probe added (a FIXED distinct count of text): a fixture changed, not the tool.
    (
        4,
        "b1ffd8b473154599df4cf3c2d630263ad6519d65927eeb409ebd22999fc979cc",
    ),
    // Two conformance probes added (DATEPARSE of a year, and of a quarter and year).
    (
        5,
        "d690df2f8928f6d02d973f70249ee369523331aa82b854f161808693da68929e",
    ),
    // Worksheet tabs: a worksheet published as a tab of its own is shown, and so profiled; the
    // golden workbook gains a titled and an untitled parameter control, a dual-axis tab beside
    // Measure Values and an empty tab of crossed facets.
    (
        6,
        "4386244ea1f3962ea161f8ec831d7a1da1ff6eabacf6c52bfa11d0c8453d0ae4",
    ),
    // Tooltips drawn where the app drew none: Measure Values' default tooltip, and a
    // single-value sheet drawn as a value card (with its tooltip) instead of a KPI card.
    (
        7,
        "3240c913eaef392c435a5cef96caf36eae80462283be538de610ccfd54626460",
    ),
    // Fixtures changed: the golden workbook gains a tab with a size, a shape and an automatic
    // color legend, and conformance probes are added (FIXED MIN and MAX of text, guarded by
    // their flag; DATEPARSE with names and the 12-hour clock). The tool changed too: a filter
    // control lists what its zone or card says, else the database.
    (
        8,
        "69af819e324c705fc70f9b69771296cbbbf674793c3bceda9ccd875ae4099256",
    ),
    // A fixture changed, not the tool: the golden workbook gains a worksheet with a multi-style label.
    (
        9,
        "7e82d120a4e12032b546447df4c621bc663aa14e88434f7dbee6f96c731d9d1c",
    ),
];

/// The fingerprints of one worksheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetPrint {
    /// The worksheet name.
    pub worksheet: String,
    /// The structural fingerprint.
    pub structural: String,
    /// Its hash.
    pub structural_hash: String,
    /// The coarse fingerprint.
    pub coarse: String,
    /// Its hash.
    pub coarse_hash: String,
}

/// The fingerprint of one calculation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalcPrint {
    /// The calculation's caption or name.
    pub calc: String,
    /// The template.
    pub template: String,
    /// Its hash.
    pub hash: String,
}

/// The fingerprint of an item at another level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelPrint {
    /// The level.
    pub kind: PatternKind,
    /// The item.
    pub item: String,
    /// The canonical text.
    pub text: String,
    /// Its hash.
    pub hash: String,
}

/// The fingerprints of an app.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Prints {
    /// One per worksheet of the app, in the app's order.
    pub sheets: Vec<SheetPrint>,
    /// One per calculation the worksheets reach.
    pub calcs: Vec<CalcPrint>,
    /// Data sources, zone groups, dashboards, assets and style.
    pub patterns: Vec<LevelPrint>,
}

/// The fingerprints of the app the builder input describes, read from the prepared workbook it
/// was built from.
#[must_use]
pub fn app(prepared: &Prepared, input: &AppInput) -> Prints {
    let wanted: BTreeSet<NodeId> = input.sheets.iter().map(|s| s.id.clone()).collect();
    let sheets: Vec<SheetPrint> = input
        .sheets
        .iter()
        .map(|sheet| self::sheet(&prepared.model, input, sheet))
        .collect();
    let coarse: BTreeMap<&NodeId, &str> = input
        .sheets
        .iter()
        .zip(&sheets)
        .map(|(module, print)| (&module.id, print.coarse.as_str()))
        .collect();
    let mut patterns = data_sources(&prepared.workbook, &prepared.model, input);
    patterns.extend(layouts(input, &coarse));
    patterns.extend(style(input));
    Prints {
        sheets,
        calcs: calcs(&prepared.model, &prepared.visual, &wanted),
        patterns,
    }
}

fn level(kind: PatternKind, item: impl Into<String>, text: String) -> LevelPrint {
    LevelPrint {
        kind,
        item: item.into(),
        hash: short(&text),
        text,
    }
}

fn sheet(model: &SemanticModel, input: &AppInput, module: &SheetModule) -> SheetPrint {
    let query = input.queries.iter().find(|q| q.name == module.query);
    let (structural, coarse) = match (&module.chart, query) {
        (Some(chart), Some(query)) if module.blockers.is_empty() => {
            let fields = Fields { model, query };
            let mut structural = fields.structural(chart);
            if module.plan.is_none() {
                structural.push_str("; plan=none");
            }
            (structural, fields.coarse(chart))
        }
        _ => {
            let constructs: BTreeSet<String> = if module.blockers.is_empty() {
                BTreeSet::from(["sheet".to_owned()])
            } else {
                module
                    .blockers
                    .iter()
                    .map(|b| enum_name(&b.construct))
                    .collect()
            };
            let blocked = format!(
                "blocked={}",
                constructs.into_iter().collect::<Vec<_>>().join(",")
            );
            (
                format!(
                    "{blocked}; plan={}",
                    module
                        .plan
                        .as_ref()
                        .map_or_else(|| "none".to_owned(), |plan| plan_shape(model, plan))
                ),
                blocked,
            )
        }
    };
    SheetPrint {
        worksheet: module.name.clone(),
        structural_hash: short(&structural),
        structural,
        coarse_hash: short(&coarse),
        coarse,
    }
}

/// The query fields of one sheet, read for their kinds.
struct Fields<'a> {
    model: &'a SemanticModel,
    query: &'a QueryModule,
}

impl Fields<'_> {
    /// The semantic kind of a query field, for the special fields.
    fn special(&self, key: &str) -> Option<&'static str> {
        let field = self.query.fields.iter().find(|f| f.key == key)?;
        let base = self.model.instance(&field.instance)?.field.as_ref()?;
        match self.model.field(base)?.kind {
            FieldKind::MeasureValues => Some("mv"),
            FieldKind::MeasureNames => Some("mn"),
            k if k.is_generated() => Some("geo"),
            _ => None,
        }
    }

    /// A field as `<d|c>:<role>:<type>`, or `mv`, `mn`, `geo`; `?` when the query does not have it.
    fn token(&self, key: &str, continuous: bool) -> String {
        if let Some(special) = self.special(key) {
            return special.to_owned();
        }
        let Some(field) = self.query.fields.iter().find(|f| f.key == key) else {
            return "?".to_owned();
        };
        let role = match field.role {
            QueryFieldRole::Dimension => "dim",
            QueryFieldRole::Measure => "mea",
        };
        let value = match field.value_type {
            QueryFieldType::String => "str",
            QueryFieldType::Number => "num",
            QueryFieldType::Date => "date",
        };
        format!("{}:{role}:{value}", if continuous { "c" } else { "d" })
    }

    fn use_token(&self, use_: &FieldUseSpec) -> String {
        self.token(&use_.field, use_.continuous)
    }

    /// The coarse token of a field: `d`, `m`, `t`, `c`, or a special field's.
    fn coarse_token(&self, key: &str, continuous: bool) -> String {
        if let Some(special) = self.special(key) {
            return special.to_owned();
        }
        let field = self.query.fields.iter().find(|f| f.key == key);
        match field {
            _ if !continuous => "d",
            Some(f) if f.role == QueryFieldRole::Measure => "m",
            Some(f) if f.value_type == QueryFieldType::Date => "t",
            Some(_) => "c",
            None => "?",
        }
        .to_owned()
    }

    fn shelf(&self, items: &[ShelfItem]) -> String {
        let tokens: Vec<String> = items
            .iter()
            .map(|item| match item {
                ShelfItem::Discrete { field } => self.token(field, false),
                ShelfItem::Continuous { field } => self.token(field, true),
                ShelfItem::DualAxis {
                    primary,
                    secondary,
                    synchronized,
                } => format!(
                    "dual({},{}{})",
                    self.token(primary, true),
                    self.token(secondary, true),
                    if *synchronized { ",sync" } else { "" }
                ),
            })
            .collect();
        format!("[{}]", tokens.join(","))
    }

    fn coarse_shelf(&self, items: &[ShelfItem]) -> String {
        let tokens: Vec<String> = items
            .iter()
            .map(|item| match item {
                ShelfItem::Discrete { field } => self.coarse_token(field, false),
                ShelfItem::Continuous { field } => self.coarse_token(field, true),
                ShelfItem::DualAxis { .. } => "dual".to_owned(),
            })
            .collect();
        format!("[{}]", tokens.join(","))
    }

    fn structural(&self, chart: &ChartSpec) -> String {
        let mut features: Vec<(String, String)> = vec![
            ("title".to_owned(), title(chart.title.as_deref()).to_owned()),
            ("rows".to_owned(), self.shelf(&chart.rows)),
            ("cols".to_owned(), self.shelf(&chart.columns)),
            ("layers".to_owned(), chart.layers.len().to_string()),
        ];
        for (i, layer) in chart.layers.iter().enumerate() {
            for (key, value) in self.layer(layer) {
                features.push((format!("L{i}.{key}"), value));
            }
        }
        let mut axes: BTreeSet<&str> = BTreeSet::new();
        for axis in &chart.axes {
            let flags = [
                (axis.title.is_some(), "title"),
                (axis.untitled, "untitled"),
                (axis.hidden, "hidden"),
                (axis.min.is_some(), "min"),
                (axis.max.is_some(), "max"),
                (axis.exclude_zero, "excludeZero"),
                (axis.independent, "independent"),
                (axis.reversed, "reversed"),
                (axis.log, "log"),
            ];
            axes.extend(flags.iter().filter(|(on, _)| *on).map(|(_, name)| *name));
        }
        if !axes.is_empty() {
            features.push(("axes".to_owned(), join(axes, ",")));
        }
        let mut headers: BTreeSet<&str> = BTreeSet::new();
        for header in &chart.headers {
            if header.hidden {
                headers.insert("hidden");
            }
            if header.order.is_some() {
                headers.insert("order");
            }
        }
        if !headers.is_empty() {
            features.push(("headers".to_owned(), join(headers, ",")));
        }
        let mut references: Vec<String> = chart.references.iter().map(reference).collect();
        references.sort();
        if !references.is_empty() {
            features.push(("refs".to_owned(), references.join(",")));
        }
        features
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn layer(&self, layer: &LayerSpec) -> Vec<(&'static str, String)> {
        let mut out = vec![("mark", layer.mark.clone())];
        if layer.measure.is_some() {
            out.push(("measure", "yes".to_owned()));
        }
        if let Some(color) = &layer.color {
            out.push((
                "color",
                match color {
                    ColorSpec::Fixed { .. } => "fixed".to_owned(),
                    ColorSpec::Field { field, continuous } => {
                        format!("field:{}", self.token(field, *continuous))
                    }
                    ColorSpec::Categorical { .. } => "categorical".to_owned(),
                    ColorSpec::Ramp { .. } => "ramp".to_owned(),
                },
            ));
        }
        for (key, use_) in [
            ("size", &layer.size),
            ("shape", &layer.shape),
            ("path", &layer.path),
            ("angle", &layer.angle),
        ] {
            if let Some(use_) = use_ {
                out.push((key, self.use_token(use_)));
            }
        }
        if !layer.label.is_empty() {
            let labels: Vec<String> = layer.label.iter().map(|u| self.use_token(u)).collect();
            out.push(("label", labels.join("+")));
        }
        if layer.labels_hidden {
            out.push(("labelsHidden", "yes".to_owned()));
        }
        if layer.label_text.is_some() {
            out.push(("labelText", "yes".to_owned()));
        }
        if !layer.tooltip.is_empty() {
            out.push(("tooltip", "yes".to_owned()));
        }
        if layer.tooltip_text.is_some() {
            out.push(("tooltipText", "yes".to_owned()));
        }
        if !layer.detail.is_empty() {
            out.push(("detail", "yes".to_owned()));
        }
        if let Some(stack) = layer.stack {
            out.push((
                "stack",
                match stack {
                    StackSpec::On => "on",
                    StackSpec::Off => "off",
                }
                .to_owned(),
            ));
        }
        if layer.opacity.is_some() {
            out.push(("opacity", "yes".to_owned()));
        }
        out
    }

    /// A text mark's content decides what it is: `text(m)` shows a measure (a number card, a
    /// text table), `text(d)` only dimensions (a caption).
    fn coarse_mark<'a>(&self, layer: &'a LayerSpec) -> &'a str {
        if layer.mark.as_str() != "text" {
            return layer.mark.as_str();
        }
        let measure = layer.label.iter().any(|use_| {
            self.query
                .fields
                .iter()
                .any(|f| f.key == use_.field && f.role == QueryFieldRole::Measure)
        });
        if measure { "text(m)" } else { "text(d)" }
    }

    fn coarse(&self, chart: &ChartSpec) -> String {
        let mut marks: Vec<&str> = chart.layers.iter().map(|l| self.coarse_mark(l)).collect();
        marks.sort_unstable();
        let mut channels: BTreeSet<&str> = BTreeSet::new();
        for layer in &chart.layers {
            if matches!(
                layer.color,
                Some(
                    ColorSpec::Field { .. }
                        | ColorSpec::Categorical { .. }
                        | ColorSpec::Ramp { .. }
                )
            ) {
                channels.insert("color");
            }
            for (key, use_) in [
                ("size", &layer.size),
                ("shape", &layer.shape),
                ("path", &layer.path),
                ("angle", &layer.angle),
            ] {
                if use_.is_some() {
                    channels.insert(key);
                }
            }
        }
        format!(
            "rows={}; cols={}; marks={}; channels={}",
            self.coarse_shelf(&chart.rows),
            self.coarse_shelf(&chart.columns),
            marks.join("+"),
            if channels.is_empty() {
                "-".to_owned()
            } else {
                join(channels, ",")
            }
        )
    }
}

fn join<'a>(items: impl IntoIterator<Item = &'a str>, separator: &str) -> String {
    items.into_iter().collect::<Vec<_>>().join(separator)
}

/// `none`, `plain` (one left-aligned paragraph of runs in the library's text style: what the
/// assembler writes as a string) or `styled`.
fn title(paragraphs: Option<&[Paragraph]>) -> &'static str {
    let Some(paragraphs) = paragraphs else {
        return "none";
    };
    let [only] = paragraphs else {
        return if paragraphs.is_empty() {
            "none"
        } else {
            "styled"
        };
    };
    let left = only.align.as_ref().is_none_or(|a| enum_name(a) == "left");
    let plain = only.runs.iter().all(|r| {
        !r.bold
            && !r.italic
            && !r.underline
            && r.font_family.is_none()
            && r.font_size.is_none_or(|s| (s - 10.0).abs() < f64::EPSILON)
            && r.color.as_deref().is_none_or(|c| c == "#333333")
    });
    if left && plain { "plain" } else { "styled" }
}

fn reference(spec: &ReferenceSpec) -> String {
    let value = |v: &ReferenceValueSpec| match v {
        ReferenceValueSpec::Constant { .. } => "constant".to_owned(),
        ReferenceValueSpec::Aggregate { function, .. } => enum_name(function),
        ReferenceValueSpec::Parameter { .. } => "parameter".to_owned(),
    };
    match spec {
        ReferenceSpec::Line {
            scope, value: v, ..
        } => {
            format!("line:{}:{}", value(v), enum_name(scope))
        }
        ReferenceSpec::Band {
            scope, from, to, ..
        } => format!("band:{}-{}:{}", value(from), value(to), enum_name(scope)),
    }
}

/// The shape of a visual plan, for a sheet the app cannot draw: its shelves' field kinds and its
/// layers' marks and channels.
fn plan_shape(model: &SemanticModel, plan: &WorksheetPlan) -> String {
    let shelf = |uses: Vec<&FieldUse>| {
        uses.iter()
            .map(|u| plan_kind(model, u))
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut layers: Vec<String> = plan
        .layers
        .iter()
        .map(|layer| {
            let mut channels: Vec<String> = layer
                .channels
                .iter()
                .map(|c| format!("{}={}", c.channel.as_str(), plan_kind(model, &c.field)))
                .collect();
            channels.sort();
            format!("{}({})", enum_name(&layer.mark), channels.join(","))
        })
        .collect();
    layers.sort();
    format!(
        "rows[{}] cols[{}] {}",
        shelf(shelf_uses(&plan.table.rows)),
        shelf(shelf_uses(&plan.table.columns)),
        layers.join(" + ")
    )
}

/// The field uses of a shelf: its headers, then its axes, in order.
fn shelf_uses(shelf: &rfm_ir::visual::ShelfPlan) -> Vec<&FieldUse> {
    shelf
        .headers
        .iter()
        .map(|h| &h.field)
        .chain(
            shelf
                .slots
                .iter()
                .flat_map(|s| s.axes.iter().map(|a| &a.field)),
        )
        .collect()
}

fn plan_kind(model: &SemanticModel, field_use: &FieldUse) -> String {
    let field = model.field(&field_use.field);
    match field.map(|f| f.kind) {
        Some(FieldKind::MeasureNames) => return "mn".to_owned(),
        Some(FieldKind::MeasureValues) => return "mv".to_owned(),
        Some(k) if k.is_generated() => return "geo".to_owned(),
        _ => {}
    }
    let role: String = enum_name(&field_use.role).chars().take(3).collect();
    let continuity = if field_use.continuous { "c" } else { "d" };
    format!("{continuity}:{role}")
}

/// The serialized name of a unit enum variant, or `?`.
pub(crate) fn enum_name(value: &impl serde::Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(s)) => s,
        Ok(serde_json::Value::Object(map)) => map.keys().next().cloned().unwrap_or_default(),
        _ => "?".to_owned(),
    }
}

/// The data sources the app's worksheets read: connection class, the shape of the relations
/// (tables, joins, unions, custom SQL), the logical objects and relationships, and the column
/// schema as a digest of the sorted `name:type` pairs, so that the same data under two
/// workbooks matches without a name in the text.
fn data_sources(workbook: &Workbook, model: &SemanticModel, input: &AppInput) -> Vec<LevelPrint> {
    let used: BTreeSet<&str> = input
        .queries
        .iter()
        .flat_map(|q| &q.fields)
        .filter_map(|f| model.instance(&f.instance))
        .map(|i| i.datasource.as_str())
        .collect();
    workbook
        .datasources
        .iter()
        .filter(|d| !d.is_parameters && used.contains(d.name.as_str()))
        .map(|d| {
            level(
                PatternKind::DataSource,
                d.caption.clone().unwrap_or_else(|| d.name.clone()),
                data_source(d),
            )
        })
        .collect()
}

fn data_source(source: &DataSource) -> String {
    let mut classes: BTreeSet<String> = BTreeSet::new();
    let mut relations: BTreeMap<String, usize> = BTreeMap::new();
    let mut columns: BTreeSet<String> = BTreeSet::new();
    let mut outer = "none".to_owned();
    if let Some(connection) = &source.connection {
        outer = enum_name(&connection.class);
        let mut add = |c: &Connection| {
            for relation in &c.relations {
                count_relations(relation, &mut relations);
            }
            for record in c.metadata_records.iter().filter(|r| r.class == "column") {
                let name = record.values.get("remote-name").map_or("", String::as_str);
                let kind = record.values.get("local-type").map_or("", String::as_str);
                columns.insert(format!("{name}:{kind}"));
            }
        };
        add(connection);
        for named in &connection.named_connections {
            classes.insert(enum_name(&named.connection.class));
            add(&named.connection);
        }
    }
    let (mut objects, mut relationships) = (0, 0);
    if let Some(graph) = &source.object_graph {
        objects = graph.objects.len();
        relationships = graph.relationships.len();
        for object in &graph.objects {
            for relation in object.properties.iter().filter_map(|p| p.relation.as_ref()) {
                count_relations(relation, &mut relations);
            }
        }
    }
    if columns.is_empty() {
        columns = source
            .columns
            .iter()
            .filter(|c| c.calculation.is_none())
            .map(|c| {
                format!(
                    "{}:{}",
                    c.name,
                    c.datatype
                        .as_ref()
                        .map_or_else(|| "?".to_owned(), enum_name)
                )
            })
            .collect();
    }
    let schema = short(&columns.iter().cloned().collect::<Vec<_>>().join("\n"));
    format!(
        "class={outer}; inner={}; relations={}; objects={objects}; relationships={relationships}; columns={}; schema={schema}",
        if classes.is_empty() {
            "-".to_owned()
        } else {
            join(classes.iter().map(String::as_str), ",")
        },
        if relations.is_empty() {
            "-".to_owned()
        } else {
            relations
                .iter()
                .map(|(k, n)| format!("{k}:{n}"))
                .collect::<Vec<_>>()
                .join(",")
        },
        columns.len()
    )
}

fn count_relations(relation: &Relation, counts: &mut BTreeMap<String, usize>) {
    *counts.entry(enum_name(&relation.kind)).or_default() += 1;
    for child in &relation.children {
        count_relations(child, counts);
    }
}

/// A node of a dashboard's tiled layout, blanks dropped and single-child containers collapsed.
enum Node {
    Leaf {
        full: String,
        kind: String,
    },
    Container {
        axis: char,
        zone: String,
        children: Vec<Node>,
    },
}

impl Node {
    fn leaves(&self) -> usize {
        match self {
            Self::Leaf { .. } => 1,
            Self::Container { children, .. } => children.iter().map(Self::leaves).sum(),
        }
    }

    /// The text with sheets by their coarse fingerprint (`full`) or by kind only.
    fn text(&self, full: bool) -> String {
        match self {
            Self::Leaf { full: f, kind } => {
                if full {
                    f.clone()
                } else {
                    kind.clone()
                }
            }
            Self::Container { axis, children, .. } => format!(
                "{axis}[{}]",
                children
                    .iter()
                    .map(|c| c.text(full))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        }
    }

    fn groups<'a>(&'a self, out: &mut Vec<&'a Self>) {
        if let Self::Container { children, .. } = self {
            out.push(self);
            for child in children {
                child.groups(out);
            }
        }
    }
}

fn tree(
    zone: &ZonePlan,
    children: &BTreeMap<&NodeId, Vec<&ZonePlan>>,
    coarse: &BTreeMap<&NodeId, &str>,
) -> Option<Node> {
    let axis = match zone.kind {
        ZoneKind::HorizontalContainer => Some('H'),
        ZoneKind::VerticalContainer => Some('V'),
        ZoneKind::TiledContainer => Some('T'),
        _ => None,
    };
    if let Some(axis) = axis {
        let mut kids: Vec<Node> = children
            .get(&zone.id)
            .into_iter()
            .flatten()
            .filter_map(|z| tree(z, children, coarse))
            .collect();
        return match kids.len() {
            0 => None,
            1 => kids.pop(),
            _ => Some(Node::Container {
                axis,
                zone: zone
                    .zone_id
                    .map_or_else(|| zone.id.to_string(), |id| id.to_string()),
                children: kids,
            }),
        };
    }
    if zone.kind == ZoneKind::Blank {
        return None;
    }
    let kind = enum_name(&zone.kind);
    let full = match &zone.content {
        Some(ZoneContent::Worksheet { worksheet }) => coarse
            .get(worksheet)
            .map_or_else(|| kind.clone(), |c| format!("ws{{{c}}}")),
        _ => kind.clone(),
    };
    Some(Node::Leaf { full, kind })
}

/// Zone groups (each container of a dashboard's tiled layout with two or more leaves, other than
/// the whole dashboard) and dashboard skeletons (the tiled tree with leaf kinds only, and the
/// kinds of the floating zones).
fn layouts(input: &AppInput, coarse: &BTreeMap<&NodeId, &str>) -> Vec<LevelPrint> {
    let mut out = Vec::new();
    for dashboard in &input.dashboards {
        let Some(plan) = &dashboard.plan else {
            out.push(level(
                PatternKind::Dashboard,
                dashboard.name.clone(),
                "plan=none".to_owned(),
            ));
            continue;
        };
        let zones = &plan.zones;
        let mut children: BTreeMap<&NodeId, Vec<&ZonePlan>> = BTreeMap::new();
        for zone in zones.iter().filter(|z| !z.floating) {
            if let Some(parent) = &zone.parent {
                children.entry(parent).or_default().push(zone);
            }
        }
        let roots: Vec<Node> = zones
            .iter()
            .filter(|z| z.parent.is_none() && !z.floating)
            .filter_map(|z| tree(z, &children, coarse))
            .collect();
        let mut floating: Vec<String> = zones
            .iter()
            .filter(|z| z.floating && z.kind != ZoneKind::Blank)
            .map(|z| enum_name(&z.kind))
            .collect();
        floating.sort();
        let tiled: Vec<String> = roots.iter().map(|r| r.text(false)).collect();
        out.push(level(
            PatternKind::Dashboard,
            dashboard.name.clone(),
            format!(
                "tiled={}; floating=[{}]",
                tiled.join(","),
                floating.join(",")
            ),
        ));
        for root in &roots {
            let total = root.leaves();
            let mut groups = Vec::new();
            root.groups(&mut groups);
            for group in groups {
                let Node::Container { zone, .. } = group else {
                    continue;
                };
                let leaves = group.leaves();
                if leaves >= 2 && leaves < total {
                    out.push(level(
                        PatternKind::ZoneGroup,
                        format!("{}/{zone}", dashboard.name),
                        group.text(true),
                    ));
                }
            }
        }
    }
    out
}

/// Images by content; the app's palettes and ramps, one per scale; its font families.
fn style(input: &AppInput) -> Vec<LevelPrint> {
    let mut out: Vec<LevelPrint> = input
        .assets
        .iter()
        .map(|asset| {
            level(
                PatternKind::Style,
                asset.file.clone(),
                format!("image={}", short(&asset.base64)),
            )
        })
        .collect();
    for scale in &input.scales {
        let text = if let Some(ramp) = &scale.ramp {
            format!(
                "{}={}",
                if ramp.diverging { "diverging" } else { "ramp" },
                ramp.colors.join(",")
            )
        } else if !scale.palette.is_empty() {
            format!("palette={}", scale.palette.join(","))
        } else if !scale.assign.is_empty() {
            let colors: BTreeSet<&str> = scale.assign.values().map(String::as_str).collect();
            format!("colors={}", join(colors, ","))
        } else {
            continue;
        };
        out.push(level(PatternKind::Style, scale.name.clone(), text));
    }
    let mut fonts: BTreeSet<String> = BTreeSet::new();
    let mut add = |paragraphs: &[Paragraph]| {
        for run in paragraphs.iter().flat_map(|p| &p.runs) {
            if let Some(font) = &run.font_family {
                fonts.insert(font.clone());
            }
        }
    };
    for sheet in &input.sheets {
        if let Some(title) = sheet.chart.as_ref().and_then(|c| c.title.as_ref()) {
            add(title);
        }
    }
    for zone in input.dashboards.iter().flat_map(|d| &d.zones) {
        if let rfm_ir::app::ZoneRender::Text { paragraphs } = &zone.content {
            add(paragraphs);
        }
    }
    if !fonts.is_empty() {
        out.push(level(
            PatternKind::Style,
            "fonts",
            format!("fonts={}", join(fonts.iter().map(String::as_str), ",")),
        ));
    }
    out
}

/// The templates of the calculations the given worksheets reach, sorted by template then name.
pub fn calcs(
    model: &SemanticModel,
    visual: &VisualPlans,
    wanted: &BTreeSet<NodeId>,
) -> Vec<CalcPrint> {
    let mut reached: BTreeSet<NodeId> = BTreeSet::new();
    let mut add = |id: &NodeId| {
        if let Some(field) = model.field(id)
            && let Some(calc) = &field.calc
        {
            reached.insert(id.clone());
            reached.extend(calc.dependencies.transitive.calcs.iter().cloned());
        }
    };
    for plan in visual.worksheets.iter().filter(|w| wanted.contains(&w.id)) {
        for field_use in shelf_uses(&plan.table.rows)
            .into_iter()
            .chain(shelf_uses(&plan.table.columns))
            .chain(
                plan.layers
                    .iter()
                    .flat_map(|l| l.channels.iter().map(|c| &c.field)),
            )
        {
            add(&field_use.field);
        }
        if let Some(semantics) = model.worksheet(&plan.id) {
            for stage in &semantics.calcs {
                add(&stage.calc);
            }
        }
    }
    let mut out: Vec<CalcPrint> = reached
        .iter()
        .filter_map(|id| {
            let field = model.field(id)?;
            let calc = field.calc.as_ref()?;
            let parameters: BTreeMap<u64, bool> = calc
                .references
                .iter()
                .map(|r| {
                    let is_parameter = r
                        .target
                        .as_ref()
                        .and_then(|t| model.field(t))
                        .is_some_and(|f| f.kind == FieldKind::Parameter);
                    (r.span.start, is_parameter)
                })
                .collect();
            let spans: Vec<(usize, usize, bool)> = calc
                .references
                .iter()
                .filter_map(|r| {
                    let start = usize::try_from(r.span.start).ok()?;
                    let end = usize::try_from(r.span.end).ok()?;
                    Some((start, end, parameters.get(&r.span.start).copied()?))
                })
                .collect();
            let template = template(&calc.formula, &spans);
            Some(CalcPrint {
                calc: field.caption.clone().unwrap_or_else(|| field.name.clone()),
                hash: short(&template),
                template,
            })
        })
        .collect();
    out.sort_by(|a, b| (&a.template, &a.calc).cmp(&(&b.template, &b.calc)));
    out
}

/// A formula's template. `references` are the byte spans of field and parameter references
/// (`true` for a parameter); without spans, bracketed names are taken as field references.
pub fn template(formula: &str, references: &[(usize, usize, bool)]) -> String {
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let (mut fields, mut parameters) = (0, 0);
    let mut rename = |raw: &str, parameter: bool| -> String {
        names
            .entry(raw.to_owned())
            .or_insert_with(|| {
                if parameter {
                    parameters += 1;
                    format!("P{parameters}")
                } else {
                    fields += 1;
                    format!("F{fields}")
                }
            })
            .clone()
    };
    let chars: Vec<(usize, char)> = formula.char_indices().collect();
    let mut out = String::new();
    let mut i = 0;
    while let Some(&(at, c)) = chars.get(i) {
        if let Some(&(_, end, parameter)) = references.iter().find(|(start, _, _)| *start == at) {
            let raw = formula.get(at..end).unwrap_or_default();
            out.push_str(&rename(raw, parameter));
            while chars.get(i).is_some_and(|(p, _)| *p < end) {
                i += 1;
            }
            continue;
        }
        let next = chars.get(i + 1).map(|(_, c)| *c);
        match c {
            '/' if next == Some('/') => {
                while chars.get(i).is_some_and(|(_, c)| *c != '\n') {
                    i += 1;
                }
                out.push(' ');
            }
            '"' | '\'' => {
                i += 1;
                while let Some(&(_, d)) = chars.get(i) {
                    i += 1;
                    if d == '\\' {
                        i += 1;
                    } else if d == c {
                        break;
                    }
                }
                out.push('S');
            }
            '[' if references.is_empty() => {
                let start = i;
                while chars.get(i).is_some_and(|(_, d)| *d != ']') {
                    i += 1;
                }
                i += 1;
                let raw: String = chars[start..i.min(chars.len())]
                    .iter()
                    .map(|(_, c)| c)
                    .collect();
                out.push_str(&rename(&raw, false));
            }
            d if d.is_ascii_digit()
                && !out.ends_with(|p: char| p.is_alphanumeric() || p == '_') =>
            {
                while chars
                    .get(i)
                    .is_some_and(|(_, d)| d.is_ascii_digit() || *d == '.')
                {
                    i += 1;
                }
                out.push('N');
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

fn short(text: &str) -> String {
    sha256(text.as_bytes()).chars().take(16).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_abstract_references_literals_and_layout() {
        let a = template(
            "IF [Sales] > 100 THEN \"big\" // note\nELSE [Region] END",
            &[(3, 10, false), (41, 49, false)],
        );
        assert_eq!(a, "IF F1 > N THEN S ELSE F2 END");
        let b = template(
            "if [Profit]>2.5 then 'x' else [Segment] end",
            &[(3, 11, false), (30, 39, false)],
        );
        assert_eq!(b, "IF F1>N THEN S ELSE F2 END");
        // The same field twice keeps its placeholder; parameters are numbered apart.
        assert_eq!(
            template(
                "[A] + [P] + [A]",
                &[(0, 3, false), (6, 9, true), (12, 15, false)]
            ),
            "F1 + P1 + F1"
        );
        // Without spans, bracketed names are references.
        assert_eq!(template("SUM([x1]) * 2", &[]), "SUM(F1) * N");
    }

    /// The fixtures' fingerprint texts, profiled offline as `fleet profile` and `organize` do,
    /// one line per text.
    fn fixture_texts() -> String {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(root.join("corpus/conformance"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "twb"))
            .collect();
        files.sort();
        files.push(root.join("crates/assemble/tests/golden/golden-orders.twb"));
        let tool = rfm_ir::gates::ToolIdentity {
            version: "0".to_owned(),
            commit: "0".to_owned(),
        };
        let mut lines = Vec::new();
        for file in &files {
            let entry = crate::index::profile(file, tool.clone()).unwrap();
            let name = crate::util::file_name(file);
            let prints = &entry.fingerprints;
            for s in &prints.worksheets {
                lines.push(format!("{name} structural {}", s.structural_text));
                lines.push(format!("{name} coarse {}", s.coarse_text));
            }
            for c in &prints.calcs {
                lines.push(format!("{name} calc {}", c.template_text));
            }
            for p in &prints.patterns {
                lines.push(format!("{name} {} {}", p.kind.as_str(), p.text));
            }
        }
        lines.join("\n")
    }

    #[test]
    fn planless_sheet_and_dashboard_fingerprints_name_the_missing_plan() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../assemble/tests/golden/golden-orders.twb");
        let prepared = rfm_assemble::stages::prepare(&path, None).unwrap();
        let mut input = rfm_assemble::build(&prepared.inputs(None));
        input.sheets.truncate(1);
        input.sheets[0].plan = None;
        input.dashboards.truncate(1);
        let dashboard = &mut input.dashboards[0];
        dashboard.page = Some(dashboard.page_spec().unwrap());
        dashboard.plan = None;
        let sheet = sheet(&prepared.model, &input, &input.sheets[0]);
        assert!(
            sheet.structural.contains("plan=none"),
            "{}",
            sheet.structural
        );
        let layouts = layouts(&input, &BTreeMap::new());
        assert_eq!(layouts.len(), 1);
        assert_eq!(layouts[0].text, "plan=none");
    }

    #[test]
    fn the_vocabulary_is_bumped_when_the_fixtures_fingerprint_texts_change() {
        let versions: Vec<u32> = VOCABULARIES.iter().map(|(v, _)| *v).collect();
        assert!(versions.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(versions.last(), Some(&VOCABULARY));
        let digest = sha256(fixture_texts().as_bytes());
        let recorded = VOCABULARIES.last().map_or("", |(_, d)| *d);
        assert_eq!(
            digest,
            recorded,
            "the fixtures' fingerprint texts changed: entries profiled before and after are not \
             comparable. Bump fingerprint::VOCABULARY to {} and append ({}, \"{digest}\") to \
             VOCABULARIES (`cargo test -p rfm-run print_fixture_texts -- --ignored --nocapture` \
             prints the texts)",
            VOCABULARY + 1,
            VOCABULARY + 1,
        );
    }

    #[test]
    #[ignore = "prints the fixtures' fingerprint texts, to compare two vocabularies"]
    fn print_fixture_texts() {
        println!("{}", fixture_texts());
    }
}
