//! `rayfin-migrate access`: Microsoft Access databases, a source in progress
//! (`docs/sources/access.md`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Context as _;
use rfm_access::bundle::{self, Finding, InexactInDouble, Inspection, Oracle};
use rfm_access::coverage::{InventoryCoverage, TextCoverage, XmlCoverage};
use rfm_access::inventory::{Inventory, InventoryCounts, InventoryRead};
use rfm_access::{DiagnosticKey, KeptMap, PartKind, SourceInfo};
use rfm_ir::coverage::Counts;
use rfm_ir::{Diagnostics, Severity};
use serde::Serialize;

/// Arguments of `access`.
#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Print the objects, coverage and diagnostics of a template package or export bundle as JSON.
    ///
    /// The shape of this output is not yet a contract: it can change between merges while this
    /// source is in progress.
    ///
    /// The complete output is as sensitive as the database. Use --summary to share counts
    /// and codes without the database's text.
    Inventory(InventoryArgs),
}

/// Arguments of `access inventory`.
#[derive(Debug, clap::Args)]
struct InventoryArgs {
    /// Template package (.accdt) or the folder produced by the Access exporter.
    path: PathBuf,
    /// Print shareable counts and diagnostic codes, without the file's name, object names,
    /// SQL or diagnostic details.
    #[arg(long)]
    summary: bool,
}

/// The complete output is as sensitive as the database. Its shape is not yet a contract.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report<'a> {
    #[serde(flatten)]
    source: ReportSource<'a>,
    read: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    template_format: Option<u8>,
    parts: Parts<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    oracle: Option<OracleReport<'a>>,
    #[serde(flatten)]
    mode: Mode<'a>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum ReportSource<'a> {
    Full(&'a SourceInfo),
    Summary {
        #[serde(skip_serializing_if = "Option::is_none")]
        sha256: Option<&'a str>,
        bytes: u64,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Parts<'a> {
    total: usize,
    by_kind: BTreeMap<PartKind, usize>,
    unrecognised: Unrecognised<'a>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Unrecognised<'a> {
    Names(Vec<&'a str>),
    Count(usize),
}

#[derive(Serialize)]
#[serde(untagged)]
enum Mode<'a> {
    Full {
        inventory: &'a Inventory,
        coverage: &'a InventoryCoverage,
        diagnostics: &'a Diagnostics,
        #[serde(rename = "diagnosticCounts")]
        diagnostic_counts: DiagnosticSummary<'a>,
    },
    Summary {
        counts: &'a InventoryCounts,
        coverage: CoverageSummary<'a>,
        diagnostics: DiagnosticSummary<'a>,
    },
}

#[derive(Serialize)]
struct CoverageSummary<'a> {
    xml: XmlSummary<'a>,
    text: TextSummary<'a>,
}

#[derive(Serialize)]
struct XmlSummary<'a> {
    parts: u64,
    elements: &'a Counts,
    attributes: &'a Counts,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TextSummary<'a> {
    parts: u64,
    blocks: u64,
    anonymous_blocks: u64,
    binary_blocks: u64,
    embedded_blocks: u64,
    hex_lines: u64,
    continuation_lines: u64,
    code_lines: u64,
    unhandled_blocks: u64,
    properties: &'a Counts,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DiagnosticSummary<'a> {
    total: usize,
    by_severity: BTreeMap<Severity, usize>,
    by_code: &'a KeptMap<DiagnosticKey, usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OracleReport<'a> {
    counts: OracleCounts,
    not_exact_in_double: InexactInDouble,
    #[serde(flatten)]
    detail: Option<OracleObjects<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OracleCounts {
    tables: usize,
    tables_with_rows: usize,
    table_rows: u64,
    linked_tables: usize,
    queries: usize,
    queries_with_results: usize,
    query_rows: u64,
    findings: usize,
}

#[derive(Serialize)]
struct OracleObjects<'a> {
    tables: Vec<ObjectRows<'a>>,
    queries: Vec<ObjectRows<'a>>,
    findings: &'a [Finding],
}

#[derive(Serialize)]
struct ObjectRows<'a> {
    name: &'a str,
    rows: Option<u64>,
}

impl<'a> OracleReport<'a> {
    fn new(inspection: &'a Inspection, summary: bool) -> Self {
        let Oracle {
            tables,
            links,
            queries,
            findings,
            ..
        } = &inspection.bundle.oracle;
        let table_counts = || {
            tables
                .iter()
                .filter_map(|t| t.rows.as_ref().map(|rows| rows.count))
        };
        let query_counts = || {
            queries
                .iter()
                .filter_map(|q| q.result.as_ref().map(|rows| rows.count))
        };
        Self {
            counts: OracleCounts {
                tables: tables.len(),
                tables_with_rows: table_counts().count(),
                table_rows: table_counts().sum(),
                linked_tables: links.len(),
                queries: queries.len(),
                queries_with_results: query_counts().count(),
                query_rows: query_counts().sum(),
                findings: findings.len(),
            },
            not_exact_in_double: inspection.not_exact_in_double,
            detail: (!summary).then(|| OracleObjects {
                tables: tables
                    .iter()
                    .map(|table| ObjectRows {
                        name: &table.name,
                        rows: table.rows.as_ref().map(|rows| rows.count),
                    })
                    .collect(),
                queries: queries
                    .iter()
                    .map(|query| ObjectRows {
                        name: &query.name,
                        rows: query.result.as_ref().map(|rows| rows.count),
                    })
                    .collect(),
                findings,
            }),
        }
    }
}

/// Runs an `access` command and prints its JSON.
pub fn run(args: &Args) -> anyhow::Result<()> {
    match &args.command {
        Command::Inventory(args) if args.path.is_dir() => {
            let inspected = bundle::inspect(&args.path)?;
            crate::print_json(&report(
                &inspected.bundle.package,
                args.summary,
                Some(&inspected),
            ))?;
            if inspected.differs {
                anyhow::bail!("ACC0806: the package and engine inventories differ");
            }
            Ok(())
        }
        Command::Inventory(args) => {
            let result = match rfm_access::open_inventory(&args.path) {
                Err(error @ rfm_access::Error::Budget(_)) => return Err(error.into()),
                result => result.with_context(|| {
                    format!("cannot read template package {}", args.path.display())
                })?,
            };
            crate::print_json(&report(&result, args.summary, None))
        }
    }
}

fn report<'a>(
    result: &'a InventoryRead,
    summary: bool,
    inspection: Option<&'a Inspection>,
) -> Report<'a> {
    let package = &result.package;
    let mut by_kind = BTreeMap::new();
    for part in &package.parts {
        *by_kind.entry(part.kind).or_default() += 1;
    }
    let unrecognised = if summary {
        Unrecognised::Count(
            by_kind
                .get(&PartKind::Unrecognised)
                .copied()
                .unwrap_or_default(),
        )
    } else {
        Unrecognised::Names(
            package
                .parts
                .iter()
                .filter(|part| part.kind == PartKind::Unrecognised)
                .map(|part| part.name.as_str())
                .collect(),
        )
    };
    let (source, mode) = if summary {
        (
            ReportSource::Summary {
                sha256: inspection.is_none().then(|| package.source.sha256.as_str()),
                bytes: package.source.bytes,
            },
            Mode::Summary {
                counts: &result.inventory.counts,
                coverage: CoverageSummary::from(&result.coverage),
                diagnostics: DiagnosticSummary::from(result),
            },
        )
    } else {
        (
            ReportSource::Full(&package.source),
            Mode::Full {
                inventory: &result.inventory,
                coverage: &result.coverage,
                diagnostics: &result.diagnostics,
                diagnostic_counts: DiagnosticSummary::from(result),
            },
        )
    };
    Report {
        source,
        read: "inventory",
        template_format: result.template_format,
        parts: Parts {
            total: package.parts.len(),
            by_kind,
            unrecognised,
        },
        oracle: inspection.map(|inspection| OracleReport::new(inspection, summary)),
        mode,
    }
}

impl<'a> From<&'a InventoryCoverage> for CoverageSummary<'a> {
    fn from(coverage: &'a InventoryCoverage) -> Self {
        let XmlCoverage {
            parts,
            coverage: xml,
        } = &coverage.xml;
        let TextCoverage {
            parts: text_parts,
            blocks,
            anonymous_blocks,
            binary_blocks,
            read_binary_blocks: _,
            unhandled_binary_blocks: _,
            embedded_blocks,
            hex_lines,
            continuation_lines,
            code_lines,
            unhandled_blocks,
            properties,
            ignored: _,
            ignored_binary: _,
            unhandled: _,
        } = &coverage.text;
        Self {
            xml: XmlSummary {
                parts: *parts,
                elements: &xml.elements,
                attributes: &xml.attributes,
            },
            text: TextSummary {
                parts: *text_parts,
                blocks: *blocks,
                anonymous_blocks: *anonymous_blocks,
                binary_blocks: *binary_blocks,
                embedded_blocks: *embedded_blocks,
                hex_lines: *hex_lines,
                continuation_lines: *continuation_lines,
                code_lines: *code_lines,
                unhandled_blocks: *unhandled_blocks,
                properties,
            },
        }
    }
}

impl<'a> From<&'a InventoryRead> for DiagnosticSummary<'a> {
    fn from(result: &'a InventoryRead) -> Self {
        let counts = result.diagnostic_counts_by_severity;
        Self {
            total: counts.total(),
            by_severity: [
                (Severity::Error, counts.error),
                (Severity::Warning, counts.warning),
                (Severity::Info, counts.info),
            ]
            .into_iter()
            .filter(|&(_, count)| count != 0)
            .collect(),
            by_code: &result.diagnostic_counts_by_code,
        }
    }
}
