//! `cargo xtask scale collation`: how a Direct Lake model compares text, against what a Tableau
//! column's collation does ([record](../../../docs/spikes/scale.md), section "Collation").
//!
//! Writes a small table of text variants (case, trailing and leading spaces, accents, composed
//! and decomposed forms, `ß`/`ss`, a ligature, a hyphen, full-width letters), the same rows in
//! reverse order, and a dimension keyed by text with case variants among its keys. Then builds
//! a model over them with the service's default collation and one per collation given, and
//! records for each: the groups and the spelling that represents each, the distinct counts,
//! what `=`, `==`, `IN`, `TREATAS` and `EXACT` match, a relationship on the text key, whether
//! the representative spelling survives a refresh, and (with `--reframe`) a rewrite of the
//! table in another row order. Every result is written as returned; nothing is interpreted here.

use std::time::Duration;

use anyhow::Context as _;
use rfm_fabric::dax::{DaxQuery, ExecuteQueriesTransport};
use rfm_fabric::powerbi::RefreshType;
use serde_json::{Value, json};

use super::{Common, run_program, session};

const FACT: &str = "rfm_scale_variants";
const REVERSED: &str = "rfm_scale_variants_rev";
const DIMENSION: &str = "rfm_scale_variants_dim";

/// What `scale collation` is asked to do.
#[derive(Debug, clap::Args)]
pub struct CollationArgs {
    #[command(flatten)]
    common: Common,
    /// A model collation to try besides the default; repeat. Default: `Latin1_General_CS_AS`
    /// and `Latin1_General_100_CS_AS_KS_WS`.
    #[arg(long = "collation")]
    collations: Vec<String>,
    /// Do not write the tables: they were written by an earlier run.
    #[arg(long)]
    no_write: bool,
    /// Rewrite the table in reverse order and reframe each model, to see whether the
    /// representative spelling follows the data's order.
    #[arg(long)]
    reframe: bool,
    /// Keep the models (default: deleted).
    #[arg(long)]
    keep: bool,
}

/// The variants, in table order: `(seq, name)`. Each row has an amount of 1.
fn variants() -> Vec<(i64, Option<&'static str>)> {
    let names: [Option<&'static str>; 24] = [
        Some("Abc"),
        Some("ABC"),
        Some("abc"),
        Some("ABC"),
        Some("abc"),
        Some("abc"),
        Some("abc "),
        Some(" abc"),
        Some("\u{c1}bc"),
        Some("\u{e1}bc"),
        Some("A\u{301}bc"),
        Some("Stra\u{df}e"),
        Some("Strasse"),
        Some("STRASSE"),
        Some("co-op"),
        Some("coop"),
        Some("Encyclop\u{e6}dia"),
        Some("Encyclopaedia"),
        Some("\u{ff21}\u{ff22}\u{ff23}"),
        Some("x"),
        Some("x"),
        Some("X"),
        Some(""),
        None,
    ];
    (1..).zip(names).collect()
}

/// The literals every filter is probed with.
const LITERALS: &[&str] = &[
    "abc",
    "ABC",
    "Abc",
    "abc ",
    "\u{c1}bc",
    "A\u{301}bc",
    "Strasse",
    "Stra\u{df}e",
    "coop",
    "Encyclopaedia",
    "\u{ff21}\u{ff22}\u{ff23}",
    "x",
    "",
];

fn rows_job(table: &str, rows: &[(i64, Option<&str>)]) -> Value {
    json!({
        "table": table,
        "kind": "rows",
        "schema": "seq LONG, name STRING, amount LONG",
        "values": rows.iter().map(|(seq, name)| json!([seq, name, 1])).collect::<Vec<_>>(),
        "stats": false,
    })
}

fn dimension_job() -> Value {
    let keys = [
        "Abc",
        "ABC",
        "abc",
        "x",
        "Strasse",
        "Stra\u{df}e",
        "\u{c1}bc",
    ];
    json!({
        "table": DIMENSION,
        "kind": "rows",
        "schema": "name STRING, label STRING",
        "values": keys.iter().map(|k| json!([k, format!("k:{k}")])).collect::<Vec<_>>(),
        "stats": false,
    })
}

fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// The probes of a table of variants `t`, as `(name, DAX)`.
fn probes(t: &str) -> Vec<(String, String)> {
    let groups = format!(
        "EVALUATE SUMMARIZECOLUMNS('{t}'[name], \"rows\", COUNTROWS('{t}'), \
         \"seqs\", CONCATENATEX('{t}', '{t}'[seq], \",\", '{t}'[seq]), \
         \"len\", LEN(MAX('{t}'[name])), \"code\", UNICODE(MAX('{t}'[name]))) \
         ORDER BY '{t}'[name]"
    );
    let counts = format!(
        "EVALUATE ROW(\"rows\", COUNTROWS('{t}'), \"distinct\", DISTINCTCOUNT('{t}'[name]), \
         \"distinctNoBlank\", DISTINCTCOUNTNOBLANK('{t}'[name]), \
         \"values\", COUNTROWS(VALUES('{t}'[name])), \
         \"allNoBlank\", COUNTROWS(ALLNOBLANKROW('{t}'[name])))"
    );
    let rows: Vec<String> = LITERALS
        .iter()
        .map(|l| {
            let q = quote(l);
            format!(
                "ROW(\"literal\", {q}, \"eq\", CALCULATE(COUNTROWS('{t}'), '{t}'[name] = {q}), \
                 \"strictEq\", CALCULATE(COUNTROWS('{t}'), '{t}'[name] == {q}), \
                 \"in\", CALCULATE(COUNTROWS('{t}'), '{t}'[name] IN {{{q}}}), \
                 \"treatas\", CALCULATE(COUNTROWS('{t}'), TREATAS({{{q}}}, '{t}'[name])), \
                 \"eqRows\", COUNTROWS(FILTER('{t}', '{t}'[name] = {q})), \
                 \"exactRows\", COUNTROWS(FILTER('{t}', EXACT('{t}'[name], {q}))))"
            )
        })
        .collect();
    let filters = format!("EVALUATE UNION({})", rows.join(", "));
    vec![
        (format!("{t}.groups"), groups),
        (format!("{t}.counts"), counts),
        (format!("{t}.filters"), filters),
    ]
}

fn relationship_probes() -> Vec<(String, String)> {
    vec![
        (
            "D.byLabel".to_owned(),
            "EVALUATE SUMMARIZECOLUMNS('D'[label], \"rows\", COUNTROWS('F'), \
             \"seqs\", CONCATENATEX('F', 'F'[seq], \",\", 'F'[seq])) ORDER BY 'D'[label]"
                .to_owned(),
        ),
        (
            "D.byName".to_owned(),
            "EVALUATE SUMMARIZECOLUMNS('D'[name], \"rows\", COUNTROWS('F'), \
             \"labels\", CONCATENATEX(VALUES('D'[label]), 'D'[label], \",\")) ORDER BY 'D'[name]"
                .to_owned(),
        ),
        (
            "D.counts".to_owned(),
            "EVALUATE ROW(\"dimRows\", COUNTROWS('D'), \"dimNames\", DISTINCTCOUNT('D'[name]), \
             \"factRows\", COUNTROWS('F'), \
             \"unmatched\", CALCULATE(COUNTROWS('F'), ISBLANK('D'[label])))"
                .to_owned(),
        ),
    ]
}

fn storage_probe() -> (String, String) {
    (
        "storage".to_owned(),
        "EVALUATE INFO.STORAGETABLECOLUMNS()".to_owned(),
    )
}

fn spec(
    name: &str,
    collation: Option<&str>,
    relationship: bool,
    workspace_id: &str,
    lakehouse_id: &str,
) -> anyhow::Result<rfm_model::ModelSpec> {
    use rfm_model::{
        Cardinality, ColumnSpec, DirectLakeSource, ModelSpec, RelationshipSpec, TableSpec,
    };
    let column = |name: &str, delta: &str| -> anyhow::Result<ColumnSpec> {
        Ok(ColumnSpec {
            name: name.to_owned(),
            source_column: name.to_owned(),
            data_type: rfm_fabric::model::model_type(delta).map_err(anyhow::Error::msg)?,
            format_string: None,
            is_hidden: false,
            sort_by_column: None,
            display_folder: None,
            data_category: None,
        })
    };
    let fact = |table: &str, entity: &str| -> anyhow::Result<TableSpec> {
        Ok(TableSpec {
            name: table.to_owned(),
            entity_name: entity.to_owned(),
            schema_name: None,
            columns: vec![
                column("seq", "long")?,
                column("name", "string")?,
                column("amount", "long")?,
            ],
        })
    };
    let (tables, relationships) = if relationship {
        (
            vec![
                fact("F", FACT)?,
                TableSpec {
                    name: "D".to_owned(),
                    entity_name: DIMENSION.to_owned(),
                    schema_name: None,
                    columns: vec![column("name", "string")?, column("label", "string")?],
                },
            ],
            vec![RelationshipSpec {
                from_table: "F".to_owned(),
                from_column: "name".to_owned(),
                to_table: "D".to_owned(),
                to_column: "name".to_owned(),
                cardinality: Cardinality::ManyToOne,
            }],
        )
    } else {
        (vec![fact("F", FACT)?, fact("R", REVERSED)?], Vec::new())
    };
    Ok(ModelSpec {
        name: name.to_owned(),
        culture: rfm_fabric::model::DEFAULT_CULTURE.to_owned(),
        collation: collation.map(str::to_owned),
        source: DirectLakeSource {
            workspace_id: workspace_id.to_owned(),
            lakehouse_id: lakehouse_id.to_owned(),
        },
        tables,
        relationships,
    })
}

fn slug(collation: Option<&str>) -> String {
    collation.map_or_else(
        || "default".to_owned(),
        |c| {
            c.to_ascii_lowercase()
                .replace(|ch: char| !ch.is_ascii_alphanumeric(), "")
        },
    )
}

fn run(transport: &ExecuteQueriesTransport, text: &str, limit: Duration) -> Value {
    match transport.execute_within(&DaxQuery::new(text), limit) {
        Ok(result) => json!({"columns": result.columns, "rows": result.rows}),
        Err(error) => json!({"error": error.to_string(), "query": text}),
    }
}

/// `scale collation`.
pub fn collation(args: &CollationArgs) -> anyhow::Result<()> {
    let s = session(&args.common)?;
    let out = super::out_dir(&args.common).join("collation");
    std::fs::create_dir_all(&out)?;
    let forward = variants();
    let mut reversed = forward.clone();
    reversed.reverse();
    let mut report = json!({"rows": forward, "literals": LITERALS, "models": {}});
    if !args.no_write {
        let result = run_program(
            &s,
            json!({"tables": [rows_job(FACT, &forward), rows_job(REVERSED, &reversed),
                              dimension_job()]}),
            "collation",
            Duration::from_secs(30 * 60),
        )?;
        report["write"] = result;
    }
    let mut collations: Vec<Option<String>> = vec![None];
    if args.collations.is_empty() {
        collations.push(Some("Latin1_General_CS_AS".to_owned()));
        collations.push(Some("Latin1_General_100_CS_AS_KS_WS".to_owned()));
    } else {
        collations.extend(args.collations.iter().cloned().map(Some));
    }
    let limit = Duration::from_secs(60);
    let mut deployed_ids = Vec::new();
    let mut models = Vec::new();
    for collation in &collations {
        for relationship in [false, true] {
            let name = format!(
                "rfm_slice_model_scale_coll_{}{}",
                slug(collation.as_deref()),
                if relationship { "_rel" } else { "" }
            );
            let model = spec(
                &name,
                collation.as_deref(),
                relationship,
                &s.workspace_id,
                &s.lakehouse_id,
            )?;
            let files = rfm_model::write_tmdl(&model)?;
            eprintln!("collation: deploy {name}");
            let deployed = rfm_fabric::model::deploy(
                &s.clients.fabric,
                &s.clients.powerbi,
                &s.workspace_id,
                &name,
                &rfm_fabric::model::definition(&files),
                true,
            );
            let mut entry = json!({"collation": collation, "relationship": relationship});
            match deployed {
                Ok(deployed) => {
                    let transport = ExecuteQueriesTransport::new(
                        s.timing.clone(),
                        &s.workspace_id,
                        &deployed.item_id,
                    );
                    let mut list = if relationship {
                        relationship_probes()
                    } else {
                        let mut list = probes("F");
                        list.extend(probes("R"));
                        list
                    };
                    list.push(storage_probe());
                    let mut results = serde_json::Map::new();
                    for (probe, text) in &list {
                        results.insert(probe.clone(), run(&transport, text, limit));
                    }
                    if !relationship {
                        // Does the representative survive a reframe of unchanged data?
                        let refreshed = s.clients.powerbi.refresh_of(
                            &s.workspace_id,
                            &deployed.item_id,
                            RefreshType::Full,
                        );
                        entry["refresh"] =
                            json!(refreshed.map(|_| "ok").map_err(|e| e.to_string()));
                        let (_, groups) = &probes("F")[0];
                        results.insert(
                            "F.groups.afterRefresh".to_owned(),
                            run(&transport, groups, limit),
                        );
                    }
                    entry["probes"] = Value::Object(results);
                    entry["deploy"] = json!(deployed.timings);
                    deployed_ids.push(deployed.item_id.clone());
                    if !relationship {
                        models.push((name.clone(), deployed.item_id));
                    }
                }
                Err(error) => {
                    eprintln!("collation: {name}: {error}");
                    entry["error"] = json!(error.to_string());
                }
            }
            report["models"][&name] = entry;
            std::fs::write(
                out.join("results.json"),
                serde_json::to_vec_pretty(&report)?,
            )?;
        }
    }
    if args.reframe && !models.is_empty() {
        // The table rewritten in reverse order: a new Delta version with another spelling
        // first, then a reframe of every model.
        run_program(
            &s,
            json!({"tables": [rows_job(FACT, &reversed)]}),
            "collation-reframe",
            Duration::from_secs(30 * 60),
        )?;
        for (name, id) in &models {
            let refreshed = s
                .clients
                .powerbi
                .refresh_of(&s.workspace_id, id, RefreshType::Full);
            let transport = ExecuteQueriesTransport::new(s.timing.clone(), &s.workspace_id, id);
            let (_, groups) = &probes("F")[0];
            report["models"][name]["reframe"] = json!({
                "refresh": refreshed.map(|_| "ok").map_err(|e| e.to_string()),
                "F.groups": run(&transport, groups, limit),
            });
        }
        // The table back in its first order, for the next run.
        run_program(
            &s,
            json!({"tables": [rows_job(FACT, &forward)]}),
            "collation-restore",
            Duration::from_secs(30 * 60),
        )?;
    }
    std::fs::write(
        out.join("results.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    if !args.keep {
        for id in &deployed_ids {
            s.clients
                .fabric
                .delete_item(&s.workspace_id, id)
                .with_context(|| format!("deleting the model {id}"))?;
        }
    }
    println!("wrote {}", out.join("results.json").display());
    Ok(())
}
