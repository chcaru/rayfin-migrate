//! Whether the products of staging, the derive step and the model deployment in Fabric are
//! current, decided from content hashes recorded with them, so that any output directory on any
//! machine skips a step whose product is already there.
//!
//! | Step | Recorded with the product | Current when |
//! |---|---|---|
//! | stage | `inputKey` in `Files/rfm/staging/<staging id>/g0.json` | the key of the extracts, the staging program and its options is the same, G0 passes on the document, and the lakehouse lists every staged table |
//! | derive | `inputKey` in `Files/rfm/models/<model id>/derive.json` | the key of the derive program, the staged copy (its run id) and every table's SQL is the same, the run completed, and the lakehouse lists every model table |
//! | statistics | the program key and the staging run in `Files/rfm/staging/<staging id>/stats.json` | the document is for the current staging run, and its last run is this program's and succeeded |
//! | model | `Files/rfm/models/<model id>/model.json` | the model exists with the recorded item id and TMDL key; it is refreshed (not redeployed) when only the derive run changed |
//!
//! The decisions are pure functions of what was read, so that they can be tested without a
//! service.

use rfm_fabric::TableLayout;
use rfm_fabric::g0::{self, Outcome, StagingResult};
use rfm_fabric::notebook::{DERIVE_PY, DeriveTableSpec, STATISTICS_PROGRAM};
use rfm_fabric::stage::{self, DeriveResult};
use rfm_fabric::statistics::Statistics;
use rfm_model::DefinitionFile;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// Whether to run a step, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Decision {
    /// The product is current.
    Skip(String),
    /// The step must run.
    Run(String),
}

/// What to do with the semantic model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ModelAction {
    /// It is deployed with this definition and has been refreshed since its tables were written.
    Skip(String),
    /// It is deployed with this definition, but its tables were rewritten since its last refresh.
    Refresh(String),
    /// Deploy the definition (which refreshes).
    Deploy(String),
}

/// The schema version of [`ModelMarker`].
pub(crate) const MARKER_VERSION: u32 = 1;

/// The deployment marker of a model id, written to [`marker_path`] after every deployment or
/// refresh. It holds a hash of the TMDL, not the TMDL (which names the workspace and the
/// lakehouse).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelMarker {
    pub schema_version: u32,
    pub model_id: String,
    pub staging_id: String,
    /// The model's display name.
    pub model: String,
    /// The model's item id when the marker was written: a recreated model has another.
    pub item_id: String,
    /// [`tmdl_key`] of the deployed definition.
    pub tmdl_key: String,
    /// The derive run whose tables the model was last refreshed on.
    pub derive_run_id: String,
}

/// The lakehouse path of a model id's deployment marker.
pub(crate) fn marker_path(model_id: &str) -> String {
    format!("{}/model.json", stage::model_dir(model_id))
}

/// Whether the staged copy of a staging id is current. `logged` names the staged tables whose
/// Delta log OneLake holds (the tables API is not asked: it can follow OneLake by minutes).
pub(crate) fn staging(
    force: bool,
    result: Option<&StagingResult>,
    staging_id: &str,
    key: &str,
    assets: &[String],
    logged: &[String],
) -> Decision {
    if force {
        return Decision::Run("--force".to_owned());
    }
    let Some(result) = result else {
        return Decision::Run(
            "the lakehouse holds no staging result for this staging id".to_owned(),
        );
    };
    if result.staging_id != staging_id {
        return Decision::Run(format!(
            "the staging result is for staging id `{}`",
            result.staging_id
        ));
    }
    match result.input_key.as_deref() {
        None => {
            return Decision::Run(
                "the staging result records no input key (it was staged by an earlier version)"
                    .to_owned(),
            );
        }
        Some(recorded) if recorded != key => {
            return Decision::Run(
                "the extracts, the staging program or its options changed".to_owned(),
            );
        }
        Some(_) => {}
    }
    let verdict = g0::evaluate(result, assets, Some(g0::Presence::logged(logged)));
    if verdict.outcome != Outcome::Pass {
        let problems: Vec<&str> = verdict
            .problems
            .iter()
            .chain(verdict.tables.iter().flat_map(|t| t.problems.iter()))
            .map(String::as_str)
            .collect();
        let detail = if problems.is_empty() {
            String::new()
        } else {
            format!(": {}", problems.join("; "))
        };
        return Decision::Run(format!(
            "G0 does not pass on the recorded staging result ({:?}{detail})",
            verdict.outcome
        ));
    }
    Decision::Skip(format!(
        "the lakehouse holds this staged copy (staging run {}), and it passes G0",
        result.run_id.as_deref().unwrap_or("?")
    ))
}

/// Whether the bind result of a binding is current: it is this binding's, for `key` (the bind
/// program, the binding, the columns read and every bound table's listed Delta version), and
/// its run succeeded.
pub(crate) fn bound(
    force: bool,
    result: Option<&StagingResult>,
    binding_id: &str,
    key: &str,
    path: &str,
) -> Decision {
    if force {
        return Decision::Run("forced".to_owned());
    }
    match result {
        None => Decision::Run(format!("there is no {path}")),
        Some(r) if r.staging_id != binding_id || !r.bound => {
            Decision::Run(format!("{path} is not this binding's"))
        }
        Some(r) if r.input_key.as_deref() != Some(key) => Decision::Run(
            "the binding, the bind program, the columns read or a bound table's Delta version \
             changed"
                .to_owned(),
        ),
        Some(r) if r.status != "succeeded" => {
            Decision::Run(format!("the last bind run is {}", r.status))
        }
        Some(_) => Decision::Skip(
            "the bind result is for this binding, this program and every table's current Delta \
             version"
                .to_owned(),
        ),
    }
}

/// The staging id whose tables a model id's last derive run read, when it is not `staging_id`:
/// the model tables of a model id belong to one staging id, and a run must not take them over
/// silently.
pub(crate) fn other_owner(result: Option<&DeriveResult>, staging_id: &str) -> Option<String> {
    result
        .and_then(|r| r.staging_id.clone())
        .filter(|owner| owner != staging_id)
}

/// The model tables of `tables` whose Delta log OneLake holds. Derive writes a model table at
/// its path in `layout` (`Tables/<table>`, or `Tables/<default schema>/<table>` in a lakehouse
/// with schemas); `logged` names, of the paths under `Tables/` it is given, those whose Delta
/// log OneLake holds ([`stage::logged_tables`]).
pub(crate) fn logged_model_tables<E>(
    layout: &TableLayout,
    tables: &[DeriveTableSpec],
    logged: impl FnOnce(&[&str]) -> Result<Vec<String>, E>,
) -> Result<Vec<String>, E> {
    let paths: Vec<(String, &str)> = tables
        .iter()
        .filter_map(|t| {
            let name = t.delta_table.as_str();
            Some((layout.table_path(None, name)?, name))
        })
        .collect();
    let asked: Vec<&str> = paths.iter().map(|(path, _)| path.as_str()).collect();
    let held = logged(&asked)?;
    Ok(paths
        .iter()
        .filter(|(path, _)| held.contains(path))
        .map(|(_, name)| (*name).to_owned())
        .collect())
}

/// Whether the model tables of a model id are current. `logged` names the model tables whose
/// Delta log OneLake holds.
pub(crate) fn derive(
    force: bool,
    result: Option<&DeriveResult>,
    key: &str,
    tables: &[DeriveTableSpec],
    logged: &[String],
) -> Decision {
    if force {
        return Decision::Run("--force".to_owned());
    }
    let Some(result) = result else {
        return Decision::Run("the lakehouse holds no derive result for this model id".to_owned());
    };
    if !result.is_complete() {
        return Decision::Run(
            "the last derive run of this model id did not write every table".to_owned(),
        );
    }
    match result.input_key.as_deref() {
        None => {
            return Decision::Run(
                "the derive result records no input key (it was written by an earlier version)"
                    .to_owned(),
            );
        }
        Some(recorded) if recorded != key => {
            return Decision::Run(
                "the model tables' SQL, the staged copy or the derive program changed".to_owned(),
            );
        }
        Some(_) => {}
    }
    if let Some(missing) = tables
        .iter()
        .find(|t| !logged.iter().any(|l| l == &t.delta_table))
    {
        return Decision::Run(format!(
            "OneLake holds no Delta log for the model table `{}`",
            missing.delta_table
        ));
    }
    Decision::Skip(format!(
        "the lakehouse holds these model tables (derive run {})",
        result.run_id.as_deref().unwrap_or("?")
    ))
}

/// What to do with the semantic model, given the item found by name and its marker.
pub(crate) fn model(
    force: bool,
    item_id: Option<&str>,
    marker: Option<&ModelMarker>,
    model_name: &str,
    tmdl_key: &str,
    derive_run: &str,
) -> ModelAction {
    if force {
        return ModelAction::Deploy("--force".to_owned());
    }
    let Some(item_id) = item_id else {
        return ModelAction::Deploy("the model does not exist".to_owned());
    };
    let Some(marker) = marker else {
        return ModelAction::Deploy("there is no deployment marker for this model id".to_owned());
    };
    if marker.schema_version != MARKER_VERSION || marker.model != model_name {
        return ModelAction::Deploy("the deployment marker is for another model".to_owned());
    }
    if marker.item_id != item_id {
        return ModelAction::Deploy(
            "the model was recreated after its marker was written".to_owned(),
        );
    }
    if marker.tmdl_key != tmdl_key {
        return ModelAction::Deploy("the model definition changed".to_owned());
    }
    if marker.derive_run_id != derive_run {
        return ModelAction::Refresh(format!(
            "the definition is deployed; the model tables were rewritten by derive run \
             {derive_run}"
        ));
    }
    ModelAction::Skip(format!(
        "the definition is deployed and was refreshed after derive run {derive_run}"
    ))
}

/// Whether the statistics of a staged copy are current: computed on the staging run that wrote
/// the copy by this program, which made the document's last run ([`Statistics::ran`]), and
/// counting the keys of every relationship in `relationships` (ids,
/// [`crate::offline::counted_relationships`]), with no counts of keys another program left.
pub(crate) fn statistics(
    force: bool,
    document: Option<&Statistics>,
    staging: &StagingResult,
    program: &str,
    relationships: &[String],
) -> Decision {
    if force {
        return Decision::Run("--force".to_owned());
    }
    let Some(document) = document else {
        return Decision::Run("the lakehouse holds no statistics for this staging id".to_owned());
    };
    if !document.is_for(staging) {
        return Decision::Run(
            "the statistics are of an earlier staging run of this staging id".to_owned(),
        );
    }
    let run = staging.run_id.as_deref().unwrap_or("?");
    let uncounted = relationships
        .iter()
        .filter(|id| document.relationship(id).is_none())
        .count();
    if document.ran(program) && uncounted > 0 {
        return Decision::Run(format!(
            "the statistics do not count the keys of {uncounted} of the workbook's {} \
             relationships",
            relationships.len()
        ));
    }
    if document.ran(program) {
        if let Some(stale) = document
            .relationships
            .iter()
            .find(|r| r.program.as_deref() != Some(program))
        {
            let id: String = stale.id.chars().take(12).collect();
            return Decision::Run(format!(
                "the key counts of relationship {id} were counted by another statistics program"
            ));
        }
        return Decision::Skip(format!(
            "the lakehouse holds this program's statistics of staging run {run}"
        ));
    }
    let succeeded = document
        .runs
        .iter()
        .any(|r| r.program == program && r.status == "succeeded");
    match document.runs.last() {
        Some(last) if last.program != program && succeeded => {
            let later: String = last.program.chars().take(12).collect();
            Decision::Run(format!(
                "statistics program {later} ran on this staged copy after this version's"
            ))
        }
        _ => Decision::Run(
            "this version's statistics program has not run on this staged copy".to_owned(),
        ),
    }
}

/// The key of the statistics program: a newer program has another and adds to the document. It
/// covers every script that decides what a statistics document holds, on either path
/// ([`STATISTICS_PROGRAM`]).
pub(crate) fn statistics_key() -> String {
    statistics_key_of(&STATISTICS_PROGRAM)
}

pub(crate) fn statistics_key_of(scripts: &[&str]) -> String {
    let parts: Vec<&[u8]> = scripts.iter().map(|s| s.as_bytes()).collect();
    digest(&parts)
}

/// The input key of a derive run: the derive program, the staged copy it reads and every
/// table's statements and the other staged tables it reads.
pub(crate) fn derive_key(
    staging_id: &str,
    staging_run: &str,
    model_id: &str,
    tables: &[DeriveTableSpec],
) -> String {
    let mut parts: Vec<&[u8]> = vec![
        DERIVE_PY.as_bytes(),
        staging_id.as_bytes(),
        staging_run.as_bytes(),
        model_id.as_bytes(),
    ];
    let reads: Vec<String> = tables.iter().map(|t| t.reads.join("\n")).collect();
    for (table, reads) in tables.iter().zip(&reads) {
        parts.extend([
            table.table.as_bytes(),
            table.source_table.as_bytes(),
            table.delta_table.as_bytes(),
            table.sql.as_bytes(),
            table.kept_sql.as_deref().unwrap_or_default().as_bytes(),
            table.unheld_sql.as_deref().unwrap_or_default().as_bytes(),
            table.geocode_sql.as_deref().unwrap_or_default().as_bytes(),
            reads.as_bytes(),
        ]);
        if let Some(sql) = &table.lookup_rows_sql {
            parts.push(sql.as_bytes());
        }
    }
    digest(&parts)
}

/// The key of a model definition: every TMDL file's path and content.
pub(crate) fn tmdl_key(files: &[DefinitionFile]) -> String {
    let parts: Vec<&[u8]> = files
        .iter()
        .flat_map(|f| [f.path.as_bytes(), f.content.as_bytes()])
        .collect();
    digest(&parts)
}

/// A hasher fed with length-prefixed parts, as [`stage::stage_inputs`] feeds them.
pub(crate) struct Hasher(Sha256);

impl Hasher {
    pub(crate) fn new() -> Self {
        Self(Sha256::new())
    }

    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub(crate) fn finish(self) -> String {
        hex(&self.0.finalize())
    }
}

/// The SHA-256 of length-prefixed parts, as lowercase hex.
pub(crate) fn digest(parts: &[&[u8]]) -> String {
    let mut hasher = Hasher::new();
    for part in parts {
        hasher.feed(&u64::try_from(part.len()).unwrap_or(u64::MAX).to_le_bytes());
        hasher.feed(part);
    }
    hasher.finish()
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "tests")]

    use super::*;

    fn staging_result(key: Option<&str>) -> StagingResult {
        serde_json::from_value(serde_json::json!({
            "schemaVersion": g0::RESULT_SCHEMA_VERSION,
            "stagingId": "s1",
            "runId": "r1",
            "inputKey": key,
            "status": "succeeded",
            "extracts": [{"asset": "Data/x.hyper", "path": "p", "tables": ["Extract.Extract"]}],
            "tables": [{
                "extract": "Data/x.hyper", "schema": "Extract", "table": "Extract",
                "status": "succeeded", "deltaTable": "s1_x_extract", "columns": [],
                "extractStats": {"rowCount": 2, "rowChecksum": "c", "columns": []},
                "deltaStats": {"rowCount": 2, "rowChecksum": "c", "columns": []}
            }]
        }))
        .unwrap()
    }

    fn derive_result(key: Option<&str>, rows: u64) -> DeriveResult {
        serde_json::from_value(serde_json::json!({
            "stagingId": "s1", "modelId": "m1", "runId": "d1", "inputKey": key,
            "status": "succeeded",
            "tables": [{"table": "T", "deltaTable": "m1__s1_x_extract_model",
                        "sourceTable": "s1_x_extract", "sourceRows": 2, "rows": rows,
                        "status": "succeeded"}]
        }))
        .unwrap()
    }

    fn table() -> DeriveTableSpec {
        DeriveTableSpec::new(
            "T".to_owned(),
            "s1_x_extract".to_owned(),
            "m1__s1_x_extract_model".to_owned(),
            "SELECT 1".to_owned(),
        )
    }

    fn skips(decision: &Decision) -> bool {
        matches!(decision, Decision::Skip(_))
    }

    #[test]
    fn a_bind_result_is_current_only_for_this_binding_its_key_and_a_succeeded_run() {
        let bound_result = |id: &str, bound: bool, key: &str, status: &str| -> StagingResult {
            serde_json::from_value(serde_json::json!({
                "schemaVersion": g0::RESULT_SCHEMA_VERSION, "stagingId": id, "bound": bound,
                "inputKey": key, "status": status, "extracts": [], "tables": [],
            }))
            .unwrap()
        };
        let path = "Files/rfm/bindings/b1/bind.json";
        let current = bound_result("b1", true, "k", "succeeded");
        assert!(skips(&bound(false, Some(&current), "b1", "k", path)));
        assert!(!skips(&bound(true, Some(&current), "b1", "k", path)));
        assert!(!skips(&bound(false, None, "b1", "k", path)));
        assert!(!skips(&bound(false, Some(&current), "b1", "k2", path)));
        assert!(!skips(&bound(false, Some(&current), "b2", "k", path)));
        let copy = bound_result("b1", false, "k", "succeeded");
        assert!(!skips(&bound(false, Some(&copy), "b1", "k", path)));
        let failed = bound_result("b1", true, "k", "failed");
        assert!(!skips(&bound(false, Some(&failed), "b1", "k", path)));
    }

    #[test]
    fn staging_is_current_only_with_the_same_key_a_passing_g0_and_logged_tables() {
        let assets = ["Data/x.hyper".to_owned()];
        let listed = ["s1_x_extract".to_owned()];
        let current = staging_result(Some("k"));
        assert!(skips(&staging(
            false,
            Some(&current),
            "s1",
            "k",
            &assets,
            &listed
        )));
        assert!(!skips(&staging(
            true,
            Some(&current),
            "s1",
            "k",
            &assets,
            &listed
        )));
        assert!(!skips(&staging(false, None, "s1", "k", &assets, &listed)));
        assert!(!skips(&staging(
            false,
            Some(&current),
            "s2",
            "k",
            &assets,
            &listed
        )));
        assert!(!skips(&staging(
            false,
            Some(&current),
            "s1",
            "k2",
            &assets,
            &listed
        )));
        assert!(!skips(&staging(
            false,
            Some(&current),
            "s1",
            "k",
            &assets,
            &[]
        )));
        let Decision::Run(reason) = staging(false, Some(&current), "s1", "k", &assets, &[]) else {
            panic!("a copy whose table has no Delta log is not current");
        };
        assert!(
            reason.contains("Incomplete") && reason.contains("no Delta log for s1_x_extract"),
            "{reason}"
        );
        let unkeyed = staging_result(None);
        assert!(!skips(&staging(
            false,
            Some(&unkeyed),
            "s1",
            "k",
            &assets,
            &listed
        )));
        let other_extract = ["Data/y.hyper".to_owned()];
        assert!(!skips(&staging(
            false,
            Some(&current),
            "s1",
            "k",
            &other_extract,
            &listed
        )));
    }

    #[test]
    fn model_tables_are_current_only_when_complete_with_the_same_key_and_logged() {
        let tables = [table()];
        let listed = ["m1__s1_x_extract_model".to_owned()];
        let current = derive_result(Some("k"), 2);
        assert!(skips(&derive(false, Some(&current), "k", &tables, &listed)));
        assert!(!skips(&derive(true, Some(&current), "k", &tables, &listed)));
        assert!(!skips(&derive(false, None, "k", &tables, &listed)));
        assert!(!skips(&derive(
            false,
            Some(&current),
            "k2",
            &tables,
            &listed
        )));
        assert!(!skips(&derive(false, Some(&current), "k", &tables, &[])));
        let short = derive_result(Some("k"), 1);
        assert!(!skips(&derive(false, Some(&short), "k", &tables, &listed)));
        assert_eq!(other_owner(Some(&current), "s1"), None);
        assert_eq!(other_owner(Some(&current), "s2").as_deref(), Some("s1"));
        assert_eq!(other_owner(None, "s2"), None);
    }

    #[test]
    fn model_tables_are_found_where_derive_writes_them_in_either_layout() {
        let tables = [table()];
        let current = derive_result(Some("k"), 2);
        // OneLake, holding a committed Delta log under `Tables/<path>/_delta_log` for each path
        // of `held`: of the paths it is asked for, it names those.
        let onelake = |held: &'static [&'static str]| {
            move |paths: &[&str]| -> Result<Vec<String>, ()> {
                Ok(paths
                    .iter()
                    .filter(|p| held.contains(*p))
                    .map(|p| (*p).to_owned())
                    .collect())
            }
        };
        let schemas = TableLayout::Schemas {
            default_schema: "dbo".to_owned(),
        };
        let held = onelake(&["dbo/m1__s1_x_extract_model"]);
        let logged = logged_model_tables(&schemas, &tables, held).unwrap();
        assert_eq!(logged, ["m1__s1_x_extract_model"]);
        assert!(skips(&derive(false, Some(&current), "k", &tables, &logged)));
        // A table of that name outside the default schema is not the model table.
        let held = onelake(&["m1__s1_x_extract_model"]);
        let logged = logged_model_tables(&schemas, &tables, held).unwrap();
        assert!(!skips(&derive(
            false,
            Some(&current),
            "k",
            &tables,
            &logged
        )));

        let held = onelake(&["m1__s1_x_extract_model"]);
        let logged = logged_model_tables(&TableLayout::Flat, &tables, held).unwrap();
        assert_eq!(logged, ["m1__s1_x_extract_model"]);
        assert!(skips(&derive(false, Some(&current), "k", &tables, &logged)));
        let held = onelake(&["dbo/m1__s1_x_extract_model"]);
        let logged = logged_model_tables(&TableLayout::Flat, &tables, held).unwrap();
        assert!(!skips(&derive(
            false,
            Some(&current),
            "k",
            &tables,
            &logged
        )));
    }

    #[test]
    fn models_are_refreshed_when_only_their_tables_changed() {
        let marker = ModelMarker {
            schema_version: MARKER_VERSION,
            model_id: "m1".to_owned(),
            staging_id: "s1".to_owned(),
            model: "rfm_x_model_m1".to_owned(),
            item_id: "i1".to_owned(),
            tmdl_key: "t".to_owned(),
            derive_run_id: "d1".to_owned(),
        };
        let name = "rfm_x_model_m1";
        let decide = |force, item: Option<&str>, marker: Option<&ModelMarker>, key, run| {
            model(force, item, marker, name, key, run)
        };
        assert!(matches!(
            decide(false, Some("i1"), Some(&marker), "t", "d1"),
            ModelAction::Skip(_)
        ));
        assert!(matches!(
            decide(false, Some("i1"), Some(&marker), "t", "d2"),
            ModelAction::Refresh(_)
        ));
        for action in [
            decide(true, Some("i1"), Some(&marker), "t", "d1"),
            decide(false, None, Some(&marker), "t", "d1"),
            decide(false, Some("i1"), None, "t", "d1"),
            decide(false, Some("i2"), Some(&marker), "t", "d1"),
            decide(false, Some("i1"), Some(&marker), "t2", "d1"),
            model(
                false,
                Some("i1"),
                Some(&marker),
                "rfm_x_model_m2",
                "t",
                "d1",
            ),
        ] {
            assert!(matches!(action, ModelAction::Deploy(_)), "{action:?}");
        }
    }

    #[test]
    fn keys_separate_their_parts_and_follow_every_input() {
        assert_ne!(digest(&[b"ab", b"c"]), digest(&[b"a", b"bc"]));
        assert_eq!(digest(&[b"x"]).len(), 64);
        let base = derive_key("s1", "r1", "m1", &[table()]);
        assert_eq!(base, derive_key("s1", "r1", "m1", &[table()]));
        assert_ne!(base, derive_key("s1", "r2", "m1", &[table()]));
        assert_ne!(base, derive_key("s1", "r1", "m2", &[table()]));
        let mut changed = table();
        changed.sql.push(' ');
        assert_ne!(base, derive_key("s1", "r1", "m1", &[changed]));
        let reading = table().reading(vec!["s1_y_extract".to_owned()]);
        assert_ne!(base, derive_key("s1", "r1", "m1", &[reading]));
        let keeping = table().keeping(Some("SELECT COUNT(*)".to_owned()));
        assert_ne!(base, derive_key("s1", "r1", "m1", &[keeping]));
    }

    #[test]
    fn the_statistics_key_changes_with_either_script_that_computes_them() {
        use rfm_fabric::notebook::{STATS_INLINE_PY, STATS_PY};
        assert_eq!(STATISTICS_PROGRAM, [STATS_PY, STATS_INLINE_PY]);
        let key = statistics_key();
        let inline = format!("{STATS_INLINE_PY}# changed\n");
        assert_ne!(statistics_key_of(&[STATS_PY, &inline]), key);
        let program = format!("{STATS_PY}# changed\n");
        assert_ne!(statistics_key_of(&[&program, STATS_INLINE_PY]), key);
    }

    #[test]
    fn statistics_are_current_for_one_staging_run_and_one_program() {
        let staged = staging_result(Some("k"));
        let document = |run: &str, program: &str, status: &str| -> Statistics {
            serde_json::from_value(serde_json::json!({
                "schemaVersion": 1, "stagingId": "s1", "stagingRunId": run,
                "stagingInputKey": "k",
                "runs": [{"program": program, "status": status}], "tables": []
            }))
            .unwrap()
        };
        let key = statistics_key();
        let current = document("r1", &key, "succeeded");
        assert!(skips(&statistics(
            false,
            Some(&current),
            &staged,
            &key,
            &[]
        )));
        assert!(!skips(&statistics(
            true,
            Some(&current),
            &staged,
            &key,
            &[]
        )));
        assert!(!skips(&statistics(false, None, &staged, &key, &[])));
        let restaged = document("r0", &key, "succeeded");
        assert!(!skips(&statistics(
            false,
            Some(&restaged),
            &staged,
            &key,
            &[]
        )));
        let older = document("r1", "an older program", "succeeded");
        assert!(!skips(&statistics(false, Some(&older), &staged, &key, &[])));
        let failed = document("r1", &key, "failed");
        assert!(!skips(&statistics(
            false,
            Some(&failed),
            &staged,
            &key,
            &[]
        )));

        // The keys of a relationship the workbook relates on are counted once per staging run.
        let needed = ["a".to_owned()];
        assert!(!skips(&statistics(
            false,
            Some(&current),
            &staged,
            &key,
            &needed
        )));
        let mut counted = current.clone();
        counted.relationships = serde_json::from_value(serde_json::json!([{"id": "a",
            "program": key,
            "first": {"distinct": 1, "nullKeys": 0, "unmatched": 0},
            "second": {"distinct": 1, "nullKeys": 0, "unmatched": 0}}]))
        .unwrap();
        assert!(skips(&statistics(
            false,
            Some(&counted),
            &staged,
            &key,
            &needed
        )));
    }

    #[test]
    fn a_table_that_filters_rows_must_have_exactly_the_rows_its_statement_keeps() {
        let filtered = |kept: u64, rows: u64| -> DeriveResult {
            serde_json::from_value(serde_json::json!({
                "stagingId": "s1", "modelId": "m1", "runId": "d1", "inputKey": "k",
                "status": "succeeded",
                "tables": [{"table": "T", "deltaTable": "m1__s1_x_extract_model",
                            "sourceTable": "s1_x_extract", "sourceRows": 2,
                            "keptRows": kept, "rows": rows, "status": "succeeded"}]
            }))
            .unwrap()
        };
        assert!(filtered(1, 1).is_complete());
        assert!(!filtered(1, 2).is_complete());
        assert!(!filtered(2, 1).is_complete());
        assert!(derive_result(Some("k"), 2).is_complete());
        assert!(!derive_result(Some("k"), 1).is_complete());
    }
}
