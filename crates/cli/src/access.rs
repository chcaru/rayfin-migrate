//! `rayfin-migrate access`: Microsoft Access databases, a source in progress
//! (`docs/sources/access.md`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use rfm_access::bundle::{self, Finding, InexactInDouble, Inspection, Oracle};
use rfm_access::coverage::{InventoryCoverage, TextCoverage, XmlCoverage};
use rfm_access::inventory::{Inventory, InventoryCounts, InventoryEntry, InventoryRead};
use rfm_access::{DiagnosticKey, KeptMap, PartKind, SourceInfo, codes};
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
    /// Write an exported bundle's tables to a SQL database project without connecting to Fabric.
    ///
    /// The project and complete JSON output are as sensitive as the database.
    /// Use --summary to print counts and codes only, without names, values, or keys.
    Data(DataArgs),
    // The returned row hashes are private evidence, not a shareable report.
    #[command(hide = true)]
    QueryHashes {
        bundle: PathBuf,
        #[arg(required = true, value_parser = |s: &str| bundle::QueryId::try_from(s.to_owned()))]
        ids: Vec<bundle::QueryId>,
    },
    /// Assemble the forms reached from one or more named hosts and print the input as JSON.
    ///
    /// The output is as sensitive as the database it describes.
    Forms(FormsArgs),
    /// Plan a generated read-only datasheet that reads exported rows, not Fabric.
    ///
    /// The output is as sensitive as the database.
    Datasheet(DatasheetArgs),
    /// Check a built fixture app's text, bindings and geometry against a reference.
    ///
    /// The complete report can contain source values. Use --summary for counts only.
    FormGates(FormGatesArgs),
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

#[derive(Debug, clap::Args)]
struct DataArgs {
    /// Folder produced by the Access exporter.
    bundle: PathBuf,
    /// Project destination; must be absent or an empty directory.
    #[arg(long)]
    out: PathBuf,
    /// Print only counts and codes on stdout.
    #[arg(long)]
    summary: bool,
}

#[derive(Debug, clap::Args)]
struct FormsArgs {
    /// Path of the template package (.accdt).
    package: PathBuf,
    /// Engine metadata for the package.
    #[arg(long)]
    sources: PathBuf,
    /// Name of a host form. Repeat to include more than one host.
    #[arg(long = "form", required = true)]
    hosts: Vec<String>,
}

#[derive(Debug, clap::Args)]
struct DatasheetArgs {
    /// Folder produced by the Access exporter.
    bundle: PathBuf,
    /// The local table's opaque export ID.
    #[arg(long)]
    table: String,
    /// Position of the Short Text field in the full field list, counting from 1 and including the key.
    #[arg(long)]
    field: usize,
    /// Destination for the app input, export-row fixture and coverage; absent or empty.
    #[arg(long)]
    out: PathBuf,
}

#[derive(Debug, clap::Args)]
struct FormGatesArgs {
    /// Path to the data app input used to emit the app.
    input: PathBuf,
    /// Path to the independently recorded reference.
    #[arg(long)]
    reference: PathBuf,
    /// Directory written by the fixture build (contains fixture.html).
    #[arg(long)]
    dist: PathBuf,
    /// Print only counts and reason codes.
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
            if inspected.bundle.has_damaged_attachments() {
                anyhow::bail!("ACC0817: the bundle has missing or damaged attachment parts");
            }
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
        Command::Data(args) => {
            let report = match bundle::data::write_project(&args.bundle, &args.out) {
                Ok(report) => report,
                Err(error) => {
                    let code = match error {
                        bundle::data::Error::DifferentInventory => {
                            Some(codes::INVENTORY_DIFFERENCE)
                        }
                        bundle::data::Error::Script { .. } => Some(codes::SQL_ROW_PROOF),
                        _ => None,
                    };
                    if let Some(code) = code {
                        crate::print_json(&serde_json::json!({ "byCode": { code.as_str(): 1 } }))?;
                    }
                    return Err(error.into());
                }
            };
            if args.summary {
                crate::print_json(&report.counts)?;
            } else {
                crate::print_json(&report)?;
                for (table, field) in report.count_only_attachment_fields() {
                    eprintln!(
                        "ACC0702: {table} attachment field {field:?} is count-only; re-export the bundle."
                    );
                }
            }
            if !report.published {
                anyhow::bail!("no verified project was published");
            }
            if let Some(cause) = report.query_proof_failure() {
                anyhow::bail!(
                    "ACC0718: query views withheld; the table project staged for the table proof was published without re-proving it ({cause})"
                );
            }
            Ok(())
        }
        Command::QueryHashes { bundle, ids } => {
            crate::print_json(&bundle::data::query_hashes(bundle, ids)?)
        }
        Command::Forms(args) => {
            const MAX_ENGINE_METADATA_BYTES: usize = 8 * 1024 * 1024;
            let package = rfm_access::open_inventory(&args.package)?;
            let stem = args
                .package
                .file_stem()
                .and_then(|name| name.to_str())
                .context("the package needs a UTF-8 file stem")?;
            let bytes =
                read_form_bytes(&args.sources, "engine metadata", MAX_ENGINE_METADATA_BYTES)?;
            let record = args.sources.file_name().unwrap_or_default();
            let name = package.package.source.file_name.as_str();
            let code = codes::FORM_SOURCE_RECORD;
            let incomplete = || {
                anyhow::anyhow!(
                    "{code}: {record:?} is not a complete version 2 forms source record for \
                     {name:?}. Re-export with -FormsSources, using the export.ps1 that came \
                     with this version of the tool."
                )
            };
            let sources: rfm_access::forms::Sources =
                serde_json::from_slice(&bytes).map_err(|_| incomplete())?;
            let digest = sources
                .package_sha256()
                .and_then(|hex| bundle::Sha256Digest::try_from(hex.to_owned()).ok())
                .ok_or_else(incomplete)?;
            anyhow::ensure!(
                digest.to_string() == package.package.source.sha256.as_str(),
                "{code}: Forms source record {record:?} does not belong to package {name:?}. \
                 Take package.accdt and forms-sources.json from the same export; a renamed \
                 copy of package.accdt is fine."
            );
            let mut input = rfm_access::forms::assemble(
                &package.inventory,
                &sources.with_package(stem),
                &args.hosts,
            )?;
            forward_form_diagnostics(&mut input, &package);
            crate::print_json(&input)
        }
        Command::Datasheet(args) => {
            let rows = match bundle::data::datasheet::write(
                &args.bundle,
                &args.table,
                args.field,
                &args.out,
            ) {
                Ok(rows) => rows,
                Err(error) => {
                    use bundle::data::Error;
                    let code = match &error {
                        Error::Datasheet(code, _) => Some(code.clone()),
                        Error::DifferentInventory => Some(codes::INVENTORY_DIFFERENCE),
                        Error::Script { .. } => Some(codes::SQL_ROW_PROOF),
                        _ => None,
                    };
                    if let Some(code) = code {
                        crate::print_json(&serde_json::json!({ "byCode": { code.as_str(): 1 } }))?;
                    }
                    return Err(error.into());
                }
            };
            crate::print_json(&serde_json::json!({ "pages": 1, "columns": 2, "rows": rows }))
        }
        Command::FormGates(args) => {
            const MAX_DATA_APP_INPUT_BYTES: usize = 8 * 1024 * 1024;
            const MAX_FORM_REFERENCE_BYTES: usize = 8 * 1024 * 1024;
            let input = read_form_json(&args.input, "data app input", MAX_DATA_APP_INPUT_BYTES)?;
            let reference = read_form_json(
                &args.reference,
                "the form reference",
                MAX_FORM_REFERENCE_BYTES,
            )?;
            let report = rfm_validate::gates::forms::check(&input, &reference, &args.dist)?;
            if args.summary {
                use serde_json::json;
                let mut findings = BTreeMap::new();
                for finding in &report.g4a.findings {
                    *findings.entry(finding.reason).or_insert(0usize) += 1;
                }
                crate::print_json(&json!({
                    "g2": report.g2.counts,
                    "g4a": report.g4a.counts,
                    "g4b": report.g4b.counts,
                    "findings": findings,
                    "pages": report.g4a.reads.iter().map(|cost| cost.pages).sum::<u64>(),
                    "maxEdgeErrorPx": report.g4b.max_edge_error_px,
                }))?;
            } else {
                crate::print_json(&report)?;
            }
            form_gate_result(&report)
        }
    }
}

fn forward_form_diagnostics(input: &mut rfm_ir::data_app::DataAppInput, package: &InventoryRead) {
    fn part(diagnostic: &rfm_ir::Diagnostic) -> Option<&str> {
        Some(diagnostic.location.as_ref()?.document.as_ref()?.as_str())
    }

    let unmatched_types: BTreeSet<_> = package
        .inventory
        .navigation_pane
        .type_codes_not_known
        .iter()
        .filter(|object| !object.has_matching_part)
        .map(|object| object.name.as_str())
        .collect();
    let unread_module_notice = |diagnostic: &rfm_ir::Diagnostic| {
        if diagnostic.code == codes::NAVIGATION_PANE_MISSING
            || diagnostic.code == codes::NAVIGATION_PANE_UNCHECKED
        {
            return true;
        }
        if diagnostic.code == codes::OBJECT_WITHOUT_PART {
            return diagnostic
                .node
                .as_ref()
                .is_some_and(|node| node.kind() == "module");
        }
        if diagnostic.code == codes::UNKNOWN_OBJECT_TYPE {
            return diagnostic.node.as_ref().is_some_and(|node| {
                node.kind() == "object"
                    && node
                        .segments()
                        .next()
                        .is_some_and(|name| unmatched_types.contains(name.as_ref()))
            });
        }
        [
            codes::UNREADABLE_PART,
            codes::PART_TOO_LARGE,
            codes::NAME_TOO_LONG,
            codes::OBJECT_METADATA,
        ]
        .contains(&diagnostic.code)
            && part(diagnostic).is_some_and(|document| {
                let parts = &package.package.parts;
                parts
                    .binary_search_by(|part| part.name.as_str().cmp(document))
                    .is_ok_and(|index| match parts[index].kind {
                        PartKind::Module => diagnostic.code != codes::NAME_TOO_LONG,
                        PartKind::NavigationPane => diagnostic.code != codes::OBJECT_METADATA,
                        _ => false,
                    })
            })
    };
    let forms: BTreeSet<_> = input
        .forms
        .iter()
        .filter_map(|form| form.source.segments().next())
        .collect();
    let sources: BTreeSet<_> = input
        .entities
        .iter()
        .map(|entity| (entity.source.kind(), entity.source.path()))
        .collect();
    let reached = |node: &rfm_ir::NodeId| {
        if sources.contains(&(node.kind(), node.path())) {
            return true;
        }
        match node.kind() {
            "form" | "control" | "rowsource" => node
                .segments()
                .next()
                .is_some_and(|name| forms.contains(&name)),
            "field" | "index" => {
                let table = node.path().split('/').next().unwrap_or_default();
                sources.contains(&("table", table))
            }
            _ => false,
        }
    };
    let reports = package.diagnostics.as_slice();
    let documents: BTreeSet<_> = package
        .inventory
        .forms
        .iter()
        .filter_map(InventoryEntry::as_read)
        .filter(|form| forms.contains(form.name.as_str()))
        .map(|form| form.document())
        .chain(
            reports
                .iter()
                .filter(|diagnostic| diagnostic.node.as_ref().is_some_and(&reached))
                .filter_map(part),
        )
        .collect();
    input.diagnostics.extend(
        reports
            .iter()
            .filter(|diagnostic| {
                unread_module_notice(diagnostic)
                    || match &diagnostic.node {
                        Some(node) => reached(node),
                        None => {
                            part(diagnostic).is_some_and(|document| documents.contains(document))
                        }
                    }
            })
            .cloned(),
    );
}

fn read_form_json<T: serde::de::DeserializeOwned>(
    path: &Path,
    kind: &str,
    max: usize,
) -> anyhow::Result<T> {
    let bytes = read_form_bytes(path, kind, max)?;
    serde_json::from_slice(&bytes).with_context(|| format!("cannot read {kind}"))
}

fn read_form_bytes(path: &Path, kind: &str, max: usize) -> anyhow::Result<Vec<u8>> {
    let file = File::open(path).with_context(|| format!("cannot open {kind}"))?;
    let mut bytes = Vec::new();
    file.take(u64::try_from(max + 1).unwrap_or(u64::MAX))
        .read_to_end(&mut bytes)
        .with_context(|| format!("cannot read {kind}"))?;
    anyhow::ensure!(bytes.len() <= max, "{kind} is larger than {max} bytes");
    Ok(bytes)
}

fn form_gate_result(report: &rfm_ir::form_gates::FormGateReports) -> anyhow::Result<()> {
    if let Some(message) = report
        .g4b
        .checks
        .iter()
        .filter(|check| check.property == "render")
        .find_map(|check| check.observed.as_ref()?.get("probeDiagnostic")?.as_str())
    {
        anyhow::bail!("{message}");
    }
    for (gate, counts) in [
        ("G2", &report.g2.counts),
        ("G4a", &report.g4a.counts),
        ("G4b", &report.g4b.counts),
    ] {
        anyhow::ensure!(counts.fail == 0, "{gate} found form differences");
        anyhow::ensure!(counts.pass > 0, "{gate} did not compare any form evidence");
    }
    Ok(())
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
