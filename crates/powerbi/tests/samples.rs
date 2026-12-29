//! Offline checks for the fetched Power BI corpus.

#![allow(
    clippy::expect_used,
    reason = "a corpus setup error fails the test with no sample paths or content"
)]
#![allow(
    clippy::disallowed_types,
    reason = "the test aggregates model counts outside the reader budget"
)]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use rfm_ir::{DiagnosticCode, SourceLocation, coverage::Counts};
use rfm_powerbi::inventory::{Disposition, Inventory, ModelContextKind};
use rfm_powerbi::{Entry, ModelBinding, codes, open_inventory, produce};
use rfm_testkit::samples;
use serde::Deserialize;

const REFUSALS: &[DiagnosticCode] = &[
    codes::PART_UNAVAILABLE,
    codes::UNSUPPORTED_VERSION,
    codes::READ_LIMIT,
    codes::LEGACY_LAYOUT,
    codes::UNSUPPORTED_LAYOUT,
    codes::UNSAFE_PATH,
    codes::DUPLICATE_IDENTITY,
    codes::INVALID_VALUE,
    codes::MALFORMED_JSON,
    codes::DANGLING_REFERENCE,
    codes::CYCLIC_GROUP,
];

// Opened and read reports, pages (read, not read), visuals read, bookmarks (read, not read),
// and projects refused overall and by revision.
type SampleCounts = (usize, usize, (u64, u64), u64, (u64, u64), usize, usize);
const EXPECTED: &[(&str, SampleCounts)] = &[
    ("agentic-mcp", (3, 3, (4, 0), 7, (0, 0), 0, 0)),
    ("deneb", (15, 15, (44, 0), 59, (0, 0), 8, 7)),
    ("fabric-cli-gha", (1, 1, (2, 0), 7, (0, 0), 0, 0)),
    ("oeai", (1, 1, (7, 0), 98, (0, 5), 0, 0)),
    ("pbinextstep", (1, 1, (3, 2), 38, (0, 2), 0, 0)),
    ("ripbi", (9, 9, (27, 7), 421, (0, 19), 0, 0)),
];

// Models (read, not read, external) and read objects (tables, columns, measures,
// relationships, partitions, roles, cultures, hierarchies, levels, perspectives,
// named expressions), then distinct TMDL parts represented in the model catalog.
type ModelCounts = ((usize, usize, u64), [u64; 12]);
type RefusalPins = &'static [(&'static str, usize)];
const EXPECTED_MODELS: &[(&str, ModelCounts, RefusalPins)] = &[
    (
        "agentic-mcp",
        ((2, 0, 1), [11, 43, 5, 7, 11, 0, 2, 0, 0, 0, 2, 20]),
        &[],
    ),
    (
        "deneb",
        ((15, 0, 0), [62, 621, 151, 33, 62, 0, 9, 0, 0, 0, 10, 114]),
        &[],
    ),
    (
        "fabric-cli-gha",
        ((1, 0, 0), [6, 38, 5, 3, 6, 0, 1, 0, 0, 0, 2, 11]),
        &[],
    ),
    (
        "oeai",
        ((1, 0, 0), [17, 280, 16, 19, 17, 0, 1, 0, 0, 0, 14, 22]),
        &[],
    ),
    (
        "pbinextstep",
        ((1, 0, 0), [11, 97, 29, 5, 9, 2, 2, 2, 6, 1, 11, 20]),
        &[],
    ),
    (
        "ripbi",
        ((9, 0, 0), [93, 650, 170, 74, 93, 2, 9, 21, 79, 0, 2, 133]),
        &[("PBI0103", 1)],
    ),
];

type QueryPins = (usize, usize, RefusalPins);
const EXPECTED_QUERIES: &[(&str, QueryPins)] = &[
    ("agentic-mcp", (6, 0, &[("PBI0103", 6)])),
    ("deneb", (27, 27, &[])),
    ("fabric-cli-gha", (6, 0, &[("PBI0103", 6)])),
    ("oeai", (63, 63, &[])),
    ("pbinextstep", (28, 25, &[("PBI0103", 2), ("PBI0401", 1)])),
    ("ripbi", (94, 72, &[("PBI0103", 21), ("PBI0401", 1)])),
];

// Produced pages, zones, drawn by chart, placeholders by reason.
type ProducerPins = (usize, usize, RefusalPins, RefusalPins);
const EXPECTED_PRODUCED: &[(&str, ProducerPins)] = &[
    (
        "agentic-mcp",
        (4, 7, &[], &[("queryBlocked", 4), ("typeNotMapped", 3)]),
    ),
    (
        "deneb",
        (
            44,
            107,
            &[("clusteredBar", 2), ("clusteredColumn", 3)],
            &[("typeNotMapped", 102)],
        ),
    ),
    (
        "fabric-cli-gha",
        (2, 7, &[], &[("queryBlocked", 4), ("typeNotMapped", 3)]),
    ),
    (
        "oeai",
        (
            7,
            128,
            &[("card", 25), ("clusteredBar", 5)],
            &[("severalValues", 3), ("typeNotMapped", 95)],
        ),
    ),
    (
        "pbinextstep",
        (
            2,
            15,
            &[],
            &[
                ("calculationGroup", 6),
                ("drillState", 1),
                ("typeNotMapped", 8),
            ],
        ),
    ),
    (
        "ripbi",
        (
            17,
            113,
            &[("clusteredBar", 5), ("line", 2), ("treemap", 2)],
            &[
                ("drillState", 5),
                ("queryBlocked", 8),
                ("typeNotMapped", 88),
                ("visualGroup", 1),
                ("visualRefused", 2),
            ],
        ),
    ),
];

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Produced {
    pages: usize,
    zones: usize,
    by_chart: BTreeMap<String, usize>,
    by_reason: BTreeMap<String, usize>,
}

impl Produced {
    fn add(&mut self, project: Self) {
        self.pages += project.pages;
        self.zones += project.zones;
        for (chart, count) in project.by_chart {
            *self.by_chart.entry(chart).or_default() += count;
        }
        for (reason, count) in project.by_reason {
            *self.by_reason.entry(reason).or_default() += count;
        }
    }

    fn check(&self, id: &str, (pages, zones, charts, reasons): ProducerPins) {
        assert_eq!(
            (self.pages, self.zones),
            (pages, zones),
            "{id}: produced pages and zones"
        );
        let actual: Vec<_> = self
            .by_chart
            .iter()
            .map(|(key, n)| (key.as_str(), *n))
            .collect();
        assert_eq!(actual, charts, "{id}: drawn visuals by chart");
        let actual: Vec<_> = self
            .by_reason
            .iter()
            .map(|(key, n)| (key.as_str(), *n))
            .collect();
        assert_eq!(actual, reasons, "{id}: placeholders by reason");
    }
}

#[derive(Default)]
struct Totals {
    opened: usize,
    reports_read: usize,
    pages_read: u64,
    pages_not_read: u64,
    visuals_read: u64,
    bookmarks_read: u64,
    bookmarks_not_read: u64,
    refused: usize,
    by_version: usize,
    models: Models,
    bindings: Bindings,
    produced: Produced,
}

#[derive(Default)]
struct Models {
    read: usize,
    not_read: usize,
    external: u64,
    objects: [u64; 12],
    refused_by: BTreeMap<DiagnosticCode, usize>,
}

#[derive(Default)]
struct Bindings {
    queries: usize,
    ready: usize,
    blocked_by: BTreeMap<DiagnosticCode, usize>,
}

type Refusals<'a> = BTreeSet<(&'a SourceLocation, &'a DiagnosticCode)>;

fn note_refusal<'a>(refusals: &mut Refusals<'a>, status: &'a Disposition) {
    if let Some(code) = &status.refused_by {
        refusals.insert((&status.position, code));
    }
}

fn inspect_model(inventory: &Inventory, totals: &mut Models) {
    let ModelBinding::Local { path, .. } = &inventory.source.model else {
        totals.external += inventory.counts.external;
        return;
    };
    // Count each refused model part or declaration once at its source position.
    let mut refusals = Refusals::new();
    for part in &inventory.excluded_parts[..] {
        if let Some(code) = &part.refused_by
            && part.position.document.as_ref().is_some_and(|doc| {
                doc.as_str()
                    .strip_prefix(path.as_str())
                    .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('/'))
            })
        {
            refusals.insert((&part.position, code));
        }
    }
    if let Some(model) = &inventory.model {
        totals.read += usize::from(model.status.read);
        totals.not_read += usize::from(!model.status.read);
        if let Some(definition) = &model.definition {
            for entry in &definition.table_order[..] {
                note_refusal(&mut refusals, &entry.status);
            }
        }
        for table in &model.tables[..] {
            note_refusal(&mut refusals, &table.status);
            for column in &table.columns[..] {
                note_refusal(&mut refusals, &column.status);
            }
            for measure in &table.measures[..] {
                note_refusal(&mut refusals, &measure.status);
            }
            for hierarchy in &table.hierarchies[..] {
                note_refusal(&mut refusals, &hierarchy.status);
                for level in &hierarchy.levels[..] {
                    note_refusal(&mut refusals, &level.status);
                }
            }
            for partition in &table.partitions[..] {
                note_refusal(&mut refusals, &partition.status);
            }
        }
        for relationship in &model.relationships[..] {
            note_refusal(&mut refusals, &relationship.status);
        }
        for context in &model.context[..] {
            note_refusal(&mut refusals, &context.status);
            totals.objects[5] +=
                u64::from(context.status.read && context.kind == ModelContextKind::Role);
            totals.objects[6] +=
                u64::from(context.status.read && context.kind == ModelContextKind::Culture);
            totals.objects[9] +=
                u64::from(context.status.read && context.kind == ModelContextKind::Perspective);
            totals.objects[10] +=
                u64::from(context.status.read && context.kind == ModelContextKind::Expression);
        }
        let parts = model
            .database
            .iter()
            .map(|db| &db.status)
            .chain(model.definition.iter().map(|model| &model.status))
            .chain(model.tables.iter().map(|table| &table.status))
            .chain(model.relationships.iter().map(|relation| &relation.status))
            .chain(model.context.iter().map(|entry| &entry.status))
            .filter_map(|status| status.position.document.as_ref())
            .filter(|doc| doc.as_str().ends_with(".tmdl"))
            .collect::<BTreeSet<_>>();
        totals.objects[11] += parts.len() as u64;
    } else {
        totals.not_read += 1;
    }
    let counts = &inventory.counts;
    for (total, count) in totals.objects.iter_mut().zip([
        counts.model_tables,
        counts.model_columns,
        counts.model_measures,
        counts.model_relationships,
        counts.model_partitions,
    ]) {
        *total += count;
    }
    totals.objects[7] += counts.model_hierarchies;
    totals.objects[8] += counts.model_levels;
    for (_, code) in refusals {
        *totals.refused_by.entry(code.clone()).or_default() += 1;
    }
}

fn inspect_bindings(inventory: &Inventory, totals: &mut Bindings) {
    for query in inventory
        .pages
        .iter()
        .flat_map(|page| page.visuals.iter())
        .filter_map(|visual| visual.query.as_ref())
    {
        totals.queries += 1;
        let binding = query.binding.as_ref().expect("query has no binding status");
        match (&binding.refused_by, binding.ready) {
            (None, true) => totals.ready += 1,
            (Some(code), false) => *totals.blocked_by.entry(code.clone()).or_default() += 1,
            _ => panic!("a query must be ready or blocked by a named code"),
        }
    }
}

fn check_counts(kind: &str, counts: Counts) {
    // Generic coverage is already included in the consumed count.
    assert!(counts.generic <= counts.consumed, "{kind}: {counts:?}");
    let typed = counts.consumed - counts.generic;
    assert_eq!(
        counts.total,
        typed + counts.generic + counts.ignored + counts.unhandled,
        "{kind}: {counts:?}"
    );
}

fn check_model_counts(id: &str, totals: &Models) {
    let (expected_counts, expected_refusals) = EXPECTED_MODELS
        .iter()
        .find_map(|&(name, counts, refusals)| (id == name).then_some((counts, refusals)))
        .expect("a sample has no pinned model counts");
    let counts = (
        (totals.read, totals.not_read, totals.external),
        totals.objects,
    );
    let refusals = totals
        .refused_by
        .iter()
        .map(|(code, count)| (code.as_str(), *count))
        .collect::<Vec<_>>();
    assert_eq!(
        counts, expected_counts,
        "{id}: models (read, not read, external); read tables, columns, measures, relationships, partitions, roles, cultures, hierarchies, levels, perspectives, expressions and TMDL parts"
    );
    assert_eq!(
        refusals.as_slice(),
        expected_refusals,
        "{id}: model refusals by code"
    );
    eprintln!("Power BI sample models {id}: {counts:?}; refusals {refusals:?}");
}

fn check_query_counts(id: &str, totals: &Bindings, expected: QueryPins) {
    let codes = totals
        .blocked_by
        .iter()
        .map(|(code, count)| (code.as_str(), *count))
        .collect::<Vec<_>>();
    let counts = (totals.queries, totals.ready, codes.as_slice());
    assert_eq!(counts, expected, "{id}: queries, ready, blocked by code");
    eprintln!("Power BI sample queries {id}: {counts:?}");
}

fn inspect_projects(dir: &Path, totals: &mut Totals) {
    for item in fs::read_dir(dir).expect("cannot read a sample directory") {
        let item = item.expect("cannot read a sample directory entry");
        let kind = item.file_type().expect("cannot read a sample entry type");
        let path = item.path();
        if kind.is_dir() {
            inspect_projects(&path, totals);
        } else if kind.is_file() {
            let shortcut = item.file_name();
            if !shortcut.as_encoded_bytes().ends_with(b".pbip") {
                continue;
            }
            let shortcut = shortcut
                .to_str()
                .expect("a sample shortcut name is not UTF-8");
            let entry = Entry::Shortcut(shortcut);
            match open_inventory(dir, entry) {
                Ok(inventory) => {
                    check_counts("parts", inventory.coverage.parts);
                    check_counts("JSON", inventory.coverage.json);
                    check_counts("TMDL", inventory.coverage.tmdl);
                    inspect_model(&inventory, &mut totals.models);
                    inspect_bindings(&inventory, &mut totals.bindings);
                    totals.opened += 1;
                    totals.reports_read += usize::from(inventory.report_status.read);
                    totals.pages_read += inventory.counts.pages;
                    totals.pages_not_read += inventory.pages.len() as u64 - inventory.counts.pages;
                    totals.visuals_read += inventory.counts.visuals;
                    totals.bookmarks_read += inventory.counts.bookmarks;
                    totals.bookmarks_not_read +=
                        inventory.bookmarks.len() as u64 - inventory.counts.bookmarks;
                    let output = produce::open(dir, entry)
                        .expect("the producer refused a project the reader opened");
                    let summary = serde_json::to_value(output.record.summary())
                        .expect("the producer summary did not serialize");
                    totals.produced.add(
                        serde_json::from_value(summary).expect("the producer summary was invalid"),
                    );
                }
                Err(error) => {
                    let code = error.code();
                    assert!(REFUSALS.contains(&code), "unexpected refusal code: {code}");
                    let refused = produce::open(dir, entry)
                        .expect_err("the producer opened a project the reader refused");
                    assert_eq!(refused.code(), code, "project refusal from app input");
                    totals.refused += 1;
                    totals.by_version += usize::from(code == codes::UNSUPPORTED_VERSION);
                }
            }
        }
    }
}

#[test]
fn every_public_project_opens_or_has_a_named_refusal() {
    let samples = samples::all("power-bi");
    if samples.is_empty() {
        return;
    }
    let mut totals = Totals::default();
    for (id, dir) in &samples {
        let expected = EXPECTED
            .iter()
            .find_map(|&(name, counts)| (id == name).then_some(counts))
            .expect("a sample has no pinned inventory counts");
        let mut sample = Totals::default();
        inspect_projects(dir, &mut sample);
        check_model_counts(id, &sample.models);
        let expected_queries = EXPECTED_QUERIES
            .iter()
            .find_map(|&(name, counts)| (id == name).then_some(counts))
            .expect("a sample has no pinned query counts");
        check_query_counts(id, &sample.bindings, expected_queries);
        let expected_produced = EXPECTED_PRODUCED
            .iter()
            .find_map(|&(name, counts)| (id == name).then_some(counts))
            .expect("a sample has no pinned producer counts");
        sample.produced.check(id, expected_produced);
        assert_eq!(
            (
                sample.opened,
                sample.reports_read,
                (sample.pages_read, sample.pages_not_read),
                sample.visuals_read,
                (sample.bookmarks_read, sample.bookmarks_not_read),
                sample.refused,
                sample.by_version
            ),
            expected,
            "{id}: opened, reports read, pages (read, not read), visuals read, bookmarks (read, not read), refused, refused by revision"
        );
        totals.opened += sample.opened;
        totals.reports_read += sample.reports_read;
        totals.pages_read += sample.pages_read;
        totals.pages_not_read += sample.pages_not_read;
        totals.visuals_read += sample.visuals_read;
        totals.bookmarks_read += sample.bookmarks_read;
        totals.bookmarks_not_read += sample.bookmarks_not_read;
        totals.refused += sample.refused;
        totals.by_version += sample.by_version;
        for (total, count) in totals.models.objects.iter_mut().zip(sample.models.objects) {
            *total += count;
        }
        totals.bindings.queries += sample.bindings.queries;
        totals.bindings.ready += sample.bindings.ready;
        for (code, count) in sample.bindings.blocked_by {
            *totals.bindings.blocked_by.entry(code).or_default() += count;
        }
    }
    check_query_counts(
        "total",
        &totals.bindings,
        (224, 187, &[("PBI0103", 35), ("PBI0401", 2)]),
    );
    assert_eq!(
        totals.models.objects[7..],
        [23, 85, 1, 41, 320],
        "total hierarchies, levels, perspectives, expressions and TMDL parts"
    );
    eprintln!(
        "Power BI samples: {} projects; {} opened; {} reports read; {} of {} pages read; {} visuals read; {} of {} bookmarks read; {} refused ({} by revision)",
        totals.opened + totals.refused,
        totals.opened,
        totals.reports_read,
        totals.pages_read,
        totals.pages_read + totals.pages_not_read,
        totals.visuals_read,
        totals.bookmarks_read,
        totals.bookmarks_read + totals.bookmarks_not_read,
        totals.refused,
        totals.by_version,
    );
}
