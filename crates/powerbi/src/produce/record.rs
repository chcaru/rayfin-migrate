//! Stable, printable projection of the producer's decisions; no DAX or paths.

use std::collections::BTreeMap;

use rfm_ir::layout::Rect;
use serde::Serialize;

use super::dax::Qualified;
use super::filters::{Literal, Scope, Test};
use super::query::{Aggregate, By, Ready, Value};
use super::{Omission, Refusal, RefusalKind, Shape, owned};

/// A report's outcome applies to every produced page, including pages with placeholders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    /// Produced, not compared with Power BI.
    ProducedNotCompared,
    /// Produced without comparison, reading unpublished visual revisions as 2.13.0.
    ProducedFromUnpublishedRevision,
}

/// Human-readable explanation of [`Outcome::ProducedNotCompared`].
pub const OUTCOME_MESSAGE: &str = "produced, not compared with Power BI";

impl Outcome {
    /// Human-readable outcome for the report.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::ProducedNotCompared => OUTCOME_MESSAGE,
            Self::ProducedFromUnpublishedRevision => {
                "produced, not compared with Power BI; visual files of this report declare a schema \
                 revision Microsoft had not published and were read as 2.13.0"
            }
        }
    }
}

/// Page and query decisions made while producing the app input. As sensitive as the report.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub(super) format: &'static str,
    pub(super) opening_page: Option<String>,
    pub(super) opening_fallback: bool,
    pub(super) pages: Vec<ProducedPage>,
    pub(super) not_produced: Vec<NotProduced>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub(super) unpublished_revision: Option<UnpublishedRevision>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UnpublishedRevision {
    unpublished_revision_files: u64,
    outcome: Outcome,
}

impl UnpublishedRevision {
    pub(super) fn from_count(count: u64) -> Option<Self> {
        (count != 0).then_some(Self {
            unpublished_revision_files: count,
            outcome: Outcome::ProducedFromUnpublishedRevision,
        })
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProducedPage {
    pub(super) page: String,
    pub(super) width: i64,
    pub(super) height: i64,
    pub(super) outcome: Outcome,
    pub(super) zones: Vec<Zone>,
    pub(super) hidden_visuals: Vec<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct Zone {
    pub(super) visual: String,
    pub(super) rect: Rect,
    pub(super) content: Content,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum Content {
    Drawn(Drawn),
    Placeholder(Refusal),
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NotProduced {
    pub(super) page: String,
    pub(super) reason: PageRefusal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum PageRefusal {
    NotRead,
    Hidden,
    Tooltip,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Drawn {
    chart: Shape,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    substituted_from: Option<&'static str>,
    group_by: Vec<Group>,
    values: [ValueRecord; 1],
    filters: Vec<Filter>,
    order: Vec<Order>,
    omissions: Vec<Omission>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Group {
    column: String,
    role: String,
    sort_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum ValueRecord {
    Measure {
        measure: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        format: Option<String>,
    },
    Aggregate {
        aggregate: Aggregate,
        column: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        format: Option<String>,
    },
}

impl ValueRecord {
    fn new(value: Value<'_>, format: Option<&str>) -> Self {
        let name = format!("{}", Qualified(value.field));
        let format = format.map(owned);
        match value.aggregate {
            Some(aggregate) => Self::Aggregate {
                aggregate,
                column: name,
                format,
            },
            None => Self::Measure {
                measure: name,
                format,
            },
        }
    }
}

#[derive(Debug, Serialize)]
struct Filter {
    column: String,
    conditions: Vec<Condition>,
}

#[derive(Debug, Serialize)]
struct Condition {
    from: String,
    test: TestRecord,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
enum TestRecord {
    In(Vec<LiteralRecord>),
    Equal(LiteralRecord),
    Not(Box<Self>),
    And([Box<Self>; 2]),
    Or([Box<Self>; 2]),
}

impl From<&Test<'_>> for TestRecord {
    fn from(test: &Test<'_>) -> Self {
        match test {
            Test::In(values) => Self::In(values.iter().copied().map(LiteralRecord::from).collect()),
            Test::Equal(value) => Self::Equal((*value).into()),
            Test::Not(child) => Self::Not(Box::new(Self::from(&**child))),
            Test::And([a, b]) => {
                Self::And([Box::new(Self::from(&**a)), Box::new(Self::from(&**b))])
            }
            Test::Or([a, b]) => Self::Or([Box::new(Self::from(&**a)), Box::new(Self::from(&**b))]),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum LiteralRecord {
    Null,
    Text {
        text: String,
    },
    Integer {
        integer: String,
    },
    Decimal {
        decimal: String,
    },
    Boolean {
        boolean: bool,
    },
    DateTime {
        #[serde(rename = "dateTime")]
        date_time: String,
    },
}

impl From<Literal<'_>> for LiteralRecord {
    fn from(literal: Literal<'_>) -> Self {
        match literal {
            Literal::Null => Self::Null,
            Literal::Text(s) => Self::Text { text: owned(s) },
            Literal::Integer(n) => Self::Integer {
                integer: format!("{n}"),
            },
            Literal::Decimal(s) => Self::Decimal { decimal: owned(s) },
            Literal::Boolean(boolean) => Self::Boolean { boolean },
            Literal::DateTime(s) => Self::DateTime {
                date_time: owned(s),
            },
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum OrderBy {
    Column(String),
    Value(ValueRecord),
}

#[derive(Debug, Serialize)]
struct Order {
    by: OrderBy,
    direction: &'static str,
    source: &'static str,
}

impl Drawn {
    pub(super) fn from_query(
        chart: Shape,
        substituted_from: Option<&'static str>,
        query: Ready<'_>,
    ) -> Self {
        Self {
            chart,
            substituted_from,
            group_by: query
                .groups
                .iter()
                .map(|g| Group {
                    column: format!("{}", Qualified(g.field)),
                    role: owned(g.role),
                    sort_by: g.sort_by.map(|field| format!("{}", Qualified(field))),
                    format: g.format.map(owned),
                })
                .collect(),
            values: [ValueRecord::new(query.value, query.value.format)],
            filters: query
                .filters
                .into_iter()
                .map(|f| Filter {
                    column: format!("{}", Qualified(f.column)),
                    conditions: f
                        .conditions
                        .into_iter()
                        .map(|condition| Condition {
                            from: match condition.source {
                                Scope::Report => owned("report"),
                                Scope::Page => owned("page"),
                                Scope::Visual => owned("visual"),
                                Scope::Slicer(name) => format!("slicer:{name}"),
                            },
                            test: (&condition.test).into(),
                        })
                        .collect(),
                })
                .collect(),
            order: query
                .order
                .iter()
                .map(|order| Order {
                    by: match order.by {
                        By::Column(field) => OrderBy::Column(format!("{}", Qualified(field))),
                        By::Value => OrderBy::Value(ValueRecord::new(query.value, None)),
                    },
                    direction: if order.descending {
                        "descending"
                    } else {
                        "ascending"
                    },
                    source: if order.saved { "saved" } else { "added" },
                })
                .collect(),
            omissions: query.omissions,
        }
    }
}

/// Counts and stable codes only; no authored identities or paths.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pages: usize,
    zones: usize,
    drawn: usize,
    placeholders: usize,
    hidden_visuals: usize,
    pages_with_drawn: usize,
    non_empty_pages_without_placeholder: usize,
    opening_fallback: bool,
    outcome: Outcome,
    message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    unpublished_revision_files: Option<u64>,
    by_chart: BTreeMap<Shape, usize>,
    by_reason: BTreeMap<RefusalKind, usize>,
    by_code: BTreeMap<String, usize>,
    not_produced: BTreeMap<PageRefusal, usize>,
}

impl Record {
    /// The outcome applies to the whole report, even if no page was produced.
    #[must_use]
    pub const fn outcome(&self) -> Outcome {
        match &self.unpublished_revision {
            Some(revision) => revision.outcome,
            None => Outcome::ProducedNotCompared,
        }
    }

    /// Redact the record to the counts, outcomes and reader codes.
    #[must_use]
    pub fn summary(&self) -> Summary {
        let mut out = Summary {
            pages: self.pages.len(),
            zones: 0,
            drawn: 0,
            placeholders: 0,
            hidden_visuals: 0,
            pages_with_drawn: 0,
            non_empty_pages_without_placeholder: 0,
            opening_fallback: self.opening_fallback,
            outcome: self.outcome(),
            message: self.outcome().message(),
            unpublished_revision_files: self
                .unpublished_revision
                .as_ref()
                .map(|revision| revision.unpublished_revision_files),
            by_chart: BTreeMap::new(),
            by_reason: BTreeMap::new(),
            by_code: BTreeMap::new(),
            not_produced: BTreeMap::new(),
        };
        for page in &self.pages {
            let mut has_drawn = false;
            let mut has_placeholder = false;
            out.hidden_visuals += page.hidden_visuals.len();
            out.zones += page.zones.len();
            for zone in &page.zones {
                match &zone.content {
                    Content::Drawn(draw) => {
                        *out.by_chart.entry(draw.chart).or_default() += 1;
                        out.drawn += 1;
                        has_drawn = true;
                    }
                    Content::Placeholder(p) => {
                        *out.by_reason.entry(p.reason).or_default() += 1;
                        if matches!(
                            p.reason,
                            RefusalKind::VisualRefused | RefusalKind::QueryBlocked
                        ) && let Some(code) = &p.detail
                        {
                            *out.by_code.entry(code.clone()).or_default() += 1;
                        }
                        has_placeholder = true;
                        out.placeholders += 1;
                    }
                }
            }
            out.pages_with_drawn += usize::from(has_drawn);
            out.non_empty_pages_without_placeholder += usize::from(has_drawn && !has_placeholder);
        }
        for page in &self.not_produced {
            *out.not_produced.entry(page.reason).or_default() += 1;
        }
        out
    }
}
