//! Produce offline app input from enhanced PBIR. No Power BI results are read or compared.

#![allow(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    reason = "This is the bounded output stage, not the inventory reader; app IR uses owned collections"
)]

mod binding;
mod dax;
mod filters;
mod grammar;
pub(crate) mod number_format;
mod query;
mod record;

use std::path::Path;

use rfm_ir::app::{
    APP_INPUT_VERSION, AppIdentity, AppInput, Blocker, Construct, DashboardModule, PageSpec,
    QueryField, QueryModule, SheetModule, ZoneFrame, ZoneModule, ZoneRender,
};
use rfm_ir::layout::{PageKind, PixelSize, Rect};
use rfm_ir::{DiagnosticCode, Diagnostics, NodeId, NodeKind, SourceLocation};
use serde::Serialize;

use crate::budget::Budget;
use crate::error::Reason;
use crate::inventory::{Inventory, Page, Rectangle, Visual};
use crate::{Entry, Error, Limits};

pub use self::binding::{BindingRefusal, BindingView, ColumnBinding, VisualBinding};
use self::query::{Context, Ready};
use self::record::{
    Content, Drawn, NotProduced, PageRefusal, ProducedPage, UnpublishedRevision, Zone,
};
pub use self::record::{OUTCOME_MESSAGE, Outcome, Record, Summary};

const WORKBOOK: NodeKind = NodeKind::new("wb");
const DASHBOARD: NodeKind = NodeKind::new("dash");
const ZONE: NodeKind = NodeKind::new("zone");
const SHEET: NodeKind = NodeKind::new("ws");
const INSTANCE: NodeKind = NodeKind::new("inst");

const PAGE_NOT_READ: DiagnosticCode = DiagnosticCode::from_static("PBI0501");
const PAGE_HIDDEN: DiagnosticCode = DiagnosticCode::from_static("PBI0502");
const PAGE_TOOLTIP: DiagnosticCode = DiagnosticCode::from_static("PBI0503");
const OPENING_FALLBACK: DiagnosticCode = DiagnosticCode::from_static("PBI0504");
const VISUAL_HIDDEN: DiagnosticCode = DiagnosticCode::from_static("PBI0505");
const VISUAL_RECTANGLE_MISSING: DiagnosticCode = DiagnosticCode::from_static("PBI0506");

/// A planless assembly input and the decisions made to produce it.
#[derive(Debug)]
pub struct Production {
    /// App input with DAX query text; contains source report data and names.
    pub app_input: AppInput,
    /// The matching offline record, in report page order.
    pub record: Record,
    /// Technical PBIR identity and query projection outside the assembly input and record.
    pub bindings: BindingView,
}

/// Produce an app input for a locally saved project without executing or comparing any query.
///
/// # Errors
///
/// Returns a coded error if the project cannot be opened within the reader or output limits.
pub fn open(root: &Path, entry: Entry<'_>) -> Result<Production, Error> {
    let limits = Limits::default();
    let inventory = crate::read::inspect(root, entry, limits, true)?;
    produce(&inventory, limits)
}

fn produce(inv: &Inventory, limits: Limits) -> Result<Production, Error> {
    let b = Budget::new(limits);
    let context = Context::new(inv, &b)?;
    let title = inv
        .source
        .report
        .rsplit('/')
        .next()
        .unwrap_or(&inv.source.report);
    let title = title.strip_suffix(".Report").unwrap_or(title);
    let fingerprint = format!("{}", inv.source.content_key);
    let unpublished_revision =
        UnpublishedRevision::from_count(inv.counts.unpublished_revision_files);
    let mut out = Projection {
        bindings: BindingView::from_inventory(inv, &b)?,
        app: AppInput {
            version: APP_INPUT_VERSION,
            workbook: id(&b, WORKBOOK, &[title])?,
            app: AppIdentity {
                title: owned(title),
                package: format!("power-bi-{}", &fingerprint[..12]),
                connector: owned("model"),
                env_prefix: owned("POWER_BI"),
            },
            locale: inv.report.locale.as_deref().map(owned),
            dashboards: vec![],
            sheets: vec![],
            inputs: vec![],
            actions: vec![],
            selections: vec![],
            queries: vec![],
            domains: vec![],
            fused: vec![],
            requests: vec![],
            scales: vec![],
            assets: vec![],
            fixtures: vec![],
            diagnostics: Diagnostics::default(),
        },
        record: Record {
            format: "power-bi-record/1",
            opening_page: None,
            opening_fallback: false,
            pages: vec![],
            not_produced: vec![],
            unpublished_revision,
        },
        b: &b,
    };
    for (index, page) in b.visits(inv.pages.iter()).enumerate() {
        out.page(&context, page?, index)?;
    }

    let opening_index = inv.opening_page.as_ref().and_then(|opening| {
        out.record
            .pages
            .iter()
            .position(|page| page.page.as_str() == opening.as_str())
    });
    let opening = opening_index.or_else(|| (!out.record.pages.is_empty()).then_some(0));
    out.record.opening_fallback =
        opening_index.is_none() && (inv.opening_page.is_some() || opening.is_some());
    if out.record.opening_fallback {
        let location = inv
            .pages
            .iter()
            .find(|p| p.name == inv.opening_page)
            .map_or(&inv.report_status.position, |page| &page.status.position);
        out.note(
            OPENING_FALLBACK,
            "Opening page not produced; use the first produced page, if any.",
            location,
        )?;
    }
    if let Some(i) = opening {
        out.record.opening_page = Some(out.record.pages[i].page.clone());
        // The assembler uses its first dashboard as the default route. The record keeps report order.
        out.app.dashboards[..=i].rotate_right(1);
    }

    Ok(Production {
        app_input: out.app,
        record: out.record,
        bindings: out.bindings,
    })
}

struct Projection<'a> {
    b: &'a Budget,
    app: AppInput,
    record: Record,
    bindings: BindingView,
}

impl Projection<'_> {
    fn page(&mut self, ctx: &Context<'_>, page: &Page, index: usize) -> Result<(), Error> {
        let name = page
            .name
            .as_deref()
            .unwrap_or_else(|| part_folder(&page.status.position));
        self.b.reserve(2048 + name.len() as u64 * 8)?;
        let size = page.width.zip(page.height);
        let reason = if !page.status.read {
            Some(PageRefusal::NotRead)
        } else if page.visibility.as_deref() == Some("HiddenInViewMode") {
            Some(PageRefusal::Hidden)
        } else if page.kind.as_deref() == Some("Tooltip")
            || page
                .binding
                .as_ref()
                .is_some_and(|b| b.kind.as_str() == "Tooltip")
        {
            Some(PageRefusal::Tooltip)
        } else if size.is_none() {
            Some(PageRefusal::NotRead)
        } else {
            None
        };
        if let Some(reason) = reason {
            let (code, message) = match reason {
                PageRefusal::NotRead => {
                    (PAGE_NOT_READ, "Page was not read or has no desktop size.")
                }
                PageRefusal::Hidden => (PAGE_HIDDEN, "Hidden page not produced."),
                PageRefusal::Tooltip => (PAGE_TOOLTIP, "Tooltip page not produced."),
            };
            self.note(code, message, &page.status.position)?;
            self.record.not_produced.push(NotProduced {
                page: owned(name),
                reason,
            });
            return Ok(());
        }
        let (width, height) = size.ok_or(Reason::CoverageInvariant)?;
        let (width, height) = (pixel(width), pixel(height));
        let component = format!("PbiPage{index}");
        let mut dashboard = DashboardModule {
            id: id(self.b, DASHBOARD, &[name])?,
            name: owned(page.display_name.as_deref().unwrap_or(name)),
            file: format!("dashboards/{component}"),
            component,
            dom_id: format!("pbi-page-{index}"),
            plan: None,
            page: Some(PageSpec {
                kind: PageKind::Dashboard,
                size: PixelSize { width, height },
            }),
            zones: vec![],
            toggles: vec![],
            co_sources: vec![],
            omissions: vec![],
        };
        let mut produced = ProducedPage {
            page: owned(name),
            width,
            height,
            outcome: self.record.outcome(),
            zones: vec![],
            hidden_visuals: vec![],
        };
        for (i, visual) in self.b.visits(page.visuals.iter()).enumerate() {
            let visual = visual?;
            let visual_name = visual
                .name
                .as_deref()
                .unwrap_or_else(|| part_folder(&visual.status.position));
            if visual.hidden == Some(true) {
                self.b.reserve(1536 + visual_name.len() as u64 * 8)?;
                produced.hidden_visuals.push(owned(visual_name));
                self.note(
                    VISUAL_HIDDEN,
                    "Hidden visual not produced.",
                    &visual.status.position,
                )?;
                continue;
            }
            if visual.facts.has_root_group {
                continue;
            }
            self.b.reserve(1536 + visual_name.len() as u64 * 8)?;
            if visual.rectangle.is_none() {
                self.note(
                    VISUAL_RECTANGLE_MISSING,
                    "Visual has no readable rectangle.",
                    &visual.status.position,
                )?;
            }
            let rect = rectangle(visual.rectangle.as_ref());
            let (content, render) = self.zone(ctx, page, visual, index, i, name, visual_name)?;
            dashboard.zones.push(ZoneModule {
                zone: id(self.b, ZONE, &[name, visual_name, &format!("{i}")])?,
                zone_id: None,
                dom_id: format!("pbi-zone-{index}-{i}"),
                rect,
                frame: ZoneFrame {
                    margin: Default::default(),
                    border: None,
                    padding: Default::default(),
                    background: None,
                },
                content: render,
                shown_by: None,
            });
            produced.zones.push(Zone {
                visual: owned(visual_name),
                rect,
                content,
            });
        }
        self.app.dashboards.push(dashboard);
        self.record.pages.push(produced);
        Ok(())
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "The zone uses both source names and stable ordinal identifiers"
    )]
    fn zone<'a>(
        &mut self,
        ctx: &Context<'a>,
        page: &'a Page,
        visual: &'a Visual,
        page_index: usize,
        visual_index: usize,
        page_name: &str,
        name: &str,
    ) -> Result<(Content, ZoneRender), Error> {
        let (shape, ready) = if !visual.status.read
            && (visual.parent.is_some()
                || visual.rectangle.is_none()
                || visual.visual_type.is_none())
        {
            return Ok(placeholder(
                RefusalKind::VisualRefused.code(visual.status.refused_by.as_ref()),
            ));
        } else if visual.is_group {
            return Ok(placeholder(RefusalKind::VisualGroup.bare()));
        } else if let Some(shape) = visual
            .visual_type
            .as_deref()
            .and_then(Shape::from_visual_type)
        {
            if !visual.status.read {
                return Ok(placeholder(
                    RefusalKind::VisualRefused.code(visual.status.refused_by.as_ref()),
                ));
            }
            let ready = match query::compile(ctx, page, visual, shape)? {
                Ok(ready) => ready,
                Err(refusal) => return Ok(placeholder(refusal)),
            };
            (shape, ready)
        } else {
            return Ok(placeholder(Refusal {
                reason: RefusalKind::TypeNotMapped,
                detail: visual.visual_type.as_deref().map(owned),
            }));
        };
        let instance = format!("{visual_index}");
        let location = [page_name, name, instance.as_str()];
        let sheet = id(self.b, SHEET, &location)?;
        let main = query_module(
            ctx,
            shape,
            &ready,
            &sheet,
            location,
            (page_index, visual_index),
        )?;
        if let (Some(page), Some(visual_name), Some(visual_type)) =
            (&page.name, &visual.name, &visual.visual_type)
        {
            self.bindings.bind(
                VisualBinding {
                    page: page.clone(),
                    visual: visual_name.clone(),
                    visual_type: visual_type.clone(),
                    sheet: sheet.clone(),
                    query: main.name.clone(),
                    columns: vec![],
                },
                &ready,
                self.b,
            )?;
        }
        let component = format!("PbiSheet{page_index}V{visual_index}");
        self.app.sheets.push(SheetModule {
            id: sheet.clone(),
            name: owned(name),
            file: format!("sheets/{component}"),
            component,
            dom_id: format!("pbi-sheet-{page_index}-{visual_index}"),
            query: main.name.clone(),
            plan: None,
            chart: Some(grammar::chart(shape, &ready)),
            blockers: vec![],
            omissions: ready.omissions.iter().map(|o| o.blocker()).collect(),
            scrolls_rows: false,
            row_height: None,
            totals: vec![],
        });
        self.app.queries.push(main);
        let substituted_from =
            (visual.visual_type.as_deref() == Some("barChart")).then_some("barChart");
        Ok((
            Content::Drawn(Drawn::from_query(shape, substituted_from, ready)),
            ZoneRender::Sheet {
                sheet,
                untitled: false,
                standard: false,
            },
        ))
    }

    fn note(
        &mut self,
        code: DiagnosticCode,
        message: &str,
        at: &SourceLocation,
    ) -> Result<(), Error> {
        self.b
            .output_note(&mut self.app.diagnostics, code, message, at)?;
        Ok(())
    }
}

fn query_module(
    ctx: &Context<'_>,
    shape: Shape,
    ready: &Ready<'_>,
    sheet: &NodeId,
    [page_name, visual_name, instance]: [&str; 3],
    (p, v): (usize, usize),
) -> Result<QueryModule, Error> {
    let mut fields = vec![];
    for field in grammar::fields(ready) {
        let ident = format!("[{}]", field.key);
        ctx.b.reserve(
            512 + field.name.len() as u64 * 2 + field.format.map_or(0, |f| f.len() as u64 * 2),
        )?;
        fields.push(QueryField {
            instance: id(
                ctx.b,
                INSTANCE,
                &[page_name, visual_name, instance, &field.key],
            )?,
            key: field.key,
            tableau_id: ident.clone(),
            column: ident,
            value_type: field.kind,
            role: field.role,
            title: owned(field.name),
            tableau_format: field.format.map(owned),
            tableau_format_precision: field.format.and(field.precision),
            column_format: None,
            date_bin: None,
            real: false,
            date_time: field.kind == rfm_ir::app::QueryFieldType::Date,
            aliases: vec![],
            automatic_format: false,
        });
    }
    Ok(QueryModule {
        name: format!("pbi-p{p}-v{v}"),
        export: format!("pbiP{p}V{v}"),
        sheet: sheet.clone(),
        fields,
        dax: Some(dax::write(ctx.b, shape, ready, &ctx.prefix)?),
        module: None,
        remainder: None,
    })
}

fn part_folder(at: &SourceLocation) -> &str {
    at.document
        .as_ref()
        .and_then(|document| document.as_str().rsplit('/').nth(1))
        .unwrap_or("")
}

fn id(b: &Budget, kind: NodeKind, segments: &[&str]) -> Result<NodeId, Error> {
    b.node(kind, segments)?
        .ok_or_else(|| Reason::CoverageInvariant.into())
}

fn owned(text: &str) -> String {
    text.to_owned()
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "IR uses integer pixels; round edges before narrowing"
)]
fn pixel(value: f64) -> i64 {
    value.round() as i64
}

fn rectangle(rect: Option<&Rectangle>) -> Rect {
    rect.map_or(
        Rect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        },
        |r| {
            let (x, y) = (pixel(r.x), pixel(r.y));
            Rect {
                x,
                y,
                width: pixel(r.x + r.width).saturating_sub(x),
                height: pixel(r.y + r.height).saturating_sub(y),
            }
        },
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
enum Shape {
    Card,
    #[serde(rename = "clusteredColumn")]
    Column,
    #[serde(rename = "clusteredBar")]
    Bar,
    Line,
    Treemap,
}

impl Shape {
    fn from_visual_type(kind: &str) -> Option<Self> {
        Some(match kind {
            "card" => Self::Card,
            "clusteredColumnChart" => Self::Column,
            "clusteredBarChart" | "barChart" => Self::Bar,
            "lineChart" => Self::Line,
            "treemap" => Self::Treemap,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
enum Omission {
    FilterPane,
    ConditionalFormatting,
    AnalyticsLine,
    DrillInteraction,
    Legend,
    NumberFormat,
    #[serde(rename = "numberFormat")]
    UnappliedNumberFormat,
    LogarithmicAxis,
    DisplayUnits,
    TileLayout,
}

impl Omission {
    fn blocker(self) -> Blocker {
        let detail = match self {
            Self::FilterPane => "filterPane: saved conditions apply; no filter pane",
            Self::ConditionalFormatting => {
                "conditionalFormatting: visual formatting expression not produced"
            }
            Self::AnalyticsLine => "analyticsLine: analytics overlay not produced",
            Self::DrillInteraction => "drillInteraction: saved drill interaction not produced",
            Self::Legend => "legend: series labels not produced",
            Self::NumberFormat => {
                "numberFormat: saved format of a count, date or untyped column not applied"
            }
            Self::UnappliedNumberFormat => "numberFormat: saved format not applied",
            Self::LogarithmicAxis => "logarithmicAxis: saved log scale not applied",
            Self::DisplayUnits => {
                "displayUnits: saved or automatic display units or decimals not applied"
            }
            Self::TileLayout => {
                "tileLayout: tiles placed by size; no tile for a value of zero or below"
            }
        };
        Blocker {
            construct: Construct::Sheet,
            detail: owned(detail),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct Refusal {
    reason: RefusalKind,
    detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
enum RefusalKind {
    VisualGroup,
    TypeNotMapped,
    VisualRefused,
    QueryBlocked,
    NoQuery,
    DrillState,
    HierarchyLevel,
    CalculationGroup,
    FieldParameter,
    ReportMeasure,
    SmallMultiples,
    SecondaryAxis,
    ItemsWithNoData,
    Aggregation,
    ValueType,
    KeepUniqueRows,
    Series,
    SeveralValues,
    NoValue,
    OrderField,
    FilterOnMeasure,
    FilterForm,
    FilterLiteral,
    SlicerSelection,
    Member,
    FormatNotApplied,
}

impl RefusalKind {
    fn bare(self) -> Refusal {
        Refusal {
            reason: self,
            detail: None,
        }
    }
    fn detail(self, detail: &str) -> Refusal {
        Refusal {
            reason: self,
            detail: Some(owned(detail)),
        }
    }
    fn dax_name(self, name: impl std::fmt::Display) -> Refusal {
        Refusal {
            reason: self,
            detail: Some(format!("{name}")),
        }
    }
    fn code(self, code: Option<&DiagnosticCode>) -> Refusal {
        code.map_or_else(|| self.bare(), |code| self.detail(code.as_str()))
    }
    fn name(self) -> &'static str {
        match self {
            Self::VisualGroup => "visualGroup",
            Self::TypeNotMapped => "typeNotMapped",
            Self::VisualRefused => "visualRefused",
            Self::QueryBlocked => "queryBlocked",
            Self::NoQuery => "noQuery",
            Self::DrillState => "drillState",
            Self::HierarchyLevel => "hierarchyLevel",
            Self::CalculationGroup => "calculationGroup",
            Self::FieldParameter => "fieldParameter",
            Self::ReportMeasure => "reportMeasure",
            Self::SmallMultiples => "smallMultiples",
            Self::SecondaryAxis => "secondaryAxis",
            Self::ItemsWithNoData => "itemsWithNoData",
            Self::Aggregation => "aggregation",
            Self::ValueType => "valueType",
            Self::KeepUniqueRows => "keepUniqueRows",
            Self::Series => "series",
            Self::SeveralValues => "severalValues",
            Self::NoValue => "noValue",
            Self::OrderField => "orderField",
            Self::FilterOnMeasure => "filterOnMeasure",
            Self::FilterForm => "filterForm",
            Self::FilterLiteral => "filterLiteral",
            Self::SlicerSelection => "slicerSelection",
            Self::Member => "member",
            Self::FormatNotApplied => "formatNotApplied",
        }
    }
}

fn first(prior: &mut Option<Refusal>, next: Option<Refusal>) {
    if let Some(next) = next
        && prior
            .as_ref()
            .is_none_or(|current| next.reason < current.reason)
    {
        *prior = Some(next);
    }
}

fn placeholder(reason: Refusal) -> (Content, ZoneRender) {
    let kind = reason.reason.name();
    let blocker = Blocker {
        construct: Construct::Sheet,
        detail: reason
            .detail
            .as_deref()
            .map_or_else(|| owned(kind), |detail| format!("{kind}: {detail}")),
    };
    (
        Content::Placeholder(reason),
        ZoneRender::Placeholder {
            construct: blocker.construct,
            label: blocker.detail,
        },
    )
}

#[cfg(test)]
mod tests;
