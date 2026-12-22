//! `rayfin-migrate migrate`: the data path, live (`data`) or offline (`plan`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use rfm_fabric::stage;
use rfm_fabric::{FabricClient, HttpClient, OneLakeClient, PowerBiClient};
use rfm_pipeline::{Clients, MigrateOptions, PlanReport, Templates};
use rfm_plan::{Clock, Deviation, FinishingColumns, GroupingLimits, NameMap, PlanOptions, Zone};
use serde::Serialize;

/// Arguments of `migrate`.
#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Migrate the data of a packaged workbook and check it against Tableau: capture the
    /// oracle, stage the extracts, plan, derive the model tables, deploy the semantic model,
    /// run one DAX query per worksheet and gate each result (G1) against what Tableau shows.
    ///
    /// Writes every artifact to --out and prints a scorecard; exits with 1 unless every chosen
    /// worksheet is planned and passes G1 in every chosen scenario. Staging, the derive step and
    /// the deployment are skipped when what they would produce is already in Fabric, as decided
    /// from content hashes recorded with it (whatever --out is); --force runs them all.
    Data(Box<DataArgs>),
    /// Plan workbooks without any service (extract, resolve, plan against the staged names the
    /// extracts would get) and print, per worksheet, whether it is planned or what blocks it.
    Plan(PlanArgs),
}

#[derive(Debug, clap::Args)]
struct DataArgs {
    /// The packaged workbook (.twbx).
    workbook: PathBuf,
    /// The published view the oracle captures.
    #[arg(long)]
    view_url: String,
    /// The staging id: which copy of the extracts (lowercase letters, digits, `_`); default from
    /// the workbook file name. Runs on the same extracts can share it.
    #[arg(long)]
    staging_id: Option<String>,
    /// A binding (`docs/user/binding.md`): read the workbook's data sources from the lakehouse
    /// tables it names instead of a copy of their extracts. The staging id is the binding's id.
    #[arg(long, conflicts_with = "staging_id")]
    binding: Option<PathBuf>,
    /// The model id: names the model tables, the derive notebook and the semantic model built on
    /// the staged copy; default the staging id. Give each line of work its own model id to share
    /// one staged copy without overwriting each other's model.
    #[arg(long)]
    model_id: Option<String>,
    /// An oracle capture of the view to use instead of capturing.
    #[arg(long)]
    capture: Option<PathBuf>,
    /// Evidence of the rendered view (`oracle evidence --total-cells N`) taken with the same
    /// scenarios as the capture: each total of a worksheet is gated against the tooltips of its
    /// total cells. Recorded in the scorecard per total; never part of G1.
    #[arg(long)]
    evidence: Option<PathBuf>,
    /// Where to write the artifacts; default `target/rfm-migrate/<model id>`.
    #[arg(long)]
    out: Option<PathBuf>,
    /// The lakehouse, `rfm_<scope>_<name>`; created when absent.
    #[arg(long, default_value = stage::RUN_LAKEHOUSE)]
    lakehouse: String,
    /// The semantic model, `rfm_<scope>_model_<name>`; default from the lakehouse scope and the
    /// model id.
    #[arg(long)]
    model: Option<String>,
    /// The workspace id; default from RFM_FABRIC_WORKSPACE_ID or the dev environment file.
    #[arg(long)]
    workspace: Option<String>,
    /// Warm runs per query, after one cold run.
    #[arg(long, default_value_t = 5)]
    warm_runs: usize,
    /// The time limit of one DAX query, in seconds. A query over it is abandoned and its
    /// worksheet fails as `queryTimedOut`; it is not repeated.
    #[arg(long, default_value_t = rfm_fabric::dax::DEFAULT_QUERY_LIMIT.as_secs())]
    query_limit: u64,
    /// The time limit of one worksheet's queries together (the cold run, the warm runs and any
    /// retries), in seconds.
    #[arg(long, default_value_t = rfm_pipeline::run::DEFAULT_WORKSHEET_LIMIT.as_secs())]
    worksheet_limit: u64,
    /// An oracle scenario to plan and gate against; its filter steps become worksheet filters.
    /// Repeat to run several scenarios on one model. Default: default; with --templates,
    /// every scenario of the capture.
    #[arg(long = "scenario")]
    scenarios: Vec<String>,
    /// A worksheet to query and gate, by name; repeat for several. Default: every visible
    /// worksheet. Every worksheet is still planned and the model still holds what all need.
    #[arg(long = "worksheet")]
    worksheets: Vec<String>,
    /// Plan with a deliberate violation of one rule, to check that G1 catches it.
    #[arg(long, value_parser = parse_deviation)]
    deviation: Option<Deviation>,
    /// Block every worksheet that reads several related logical tables (`multipleTables`)
    /// instead of planning it across model relationships (rule R2, on by default).
    #[arg(long)]
    no_relationships: bool,
    /// Accepted for scripts written while rule R2 was an experiment: it is on by default.
    #[arg(long, hide = true, conflicts_with = "no_relationships")]
    experimental_relationships: bool,
    /// Plan a map's generated latitude, longitude and geometry from the bundled gazetteer
    /// (`docs/spikes/maps.md`). Not proven against Tableau. Needs the gazetteer staged.
    #[arg(long)]
    experimental_maps: bool,
    /// Plan a condition filter that reads a parameter or text (rule 11, `conditionFilter:parameter`,
    /// `conditionFilter:text`). Not proven against Tableau.
    #[arg(long)]
    experimental_conditions: bool,
    /// Keep the nearest 16 query texts above the worksheet module's bound.
    #[arg(long, hide = true, default_value_t = rfm_plan::Experiments::default().partial_bound)]
    experimental_partial_bound: bool,
    /// Block every worksheet sorted by a measure it does not show that the result would not
    /// return (lostField:sortMeasure), instead of returning it where Tableau lists it and
    /// leaving it out where Tableau does not (rule S1, on by default).
    #[arg(long)]
    no_sort_measures: bool,
    /// Accepted for scripts written while rule S1 was an experiment: it is on by default.
    #[arg(long, hide = true, conflicts_with = "no_sort_measures")]
    experimental_sort_measures: bool,
    /// Query every scenario with each worksheet's query module, planned once in the saved
    /// state, rendered with the scenario's input states (parameter values, filter controls)
    /// (`render`), or with the next scenario's states, to check that G1 catches it
    /// (`renderOtherState`), or with the variant the next scenario's states select written
    /// with the scenario's own (`renderOtherVariant`).
    #[arg(long, value_parser = parse_templates)]
    templates: Option<Templates>,
    /// Run every step, even when its product is current.
    #[arg(long)]
    force: bool,
    /// Stop instead of staging when the staged copy is not current: use it on a shared staging
    /// id, which only its owner restages. Its statistics are then not computed either: a rule
    /// that needs a missing one blocks as `statistics:missing`.
    #[arg(long, conflicts_with = "force")]
    no_stage: bool,
    /// Also query each filter control's domain and compare it with the domain the capture
    /// records (`oracle capture` reads it unless given `--no-domains`). Recorded in the scorecard per
    /// worksheet; never part of G1.
    #[arg(long)]
    domains: bool,
    /// Also send each dashboard's statements together, as the plan's requests (several
    /// `EVALUATE` statements in one `executeDaxQueries` request), split the answer by
    /// statement, and check each statement's rows against its own query's and Tableau's; time
    /// each request against its statements sent alone, three in flight.
    #[arg(long)]
    requests: bool,
    /// The time zone Tableau read its clock in when the capture was taken (`TODAY()`,
    /// `NOW()`): the Tableau site's, an IANA name such as `America/Los_Angeles` or `UTC`.
    /// Without one, a worksheet that reads the clock is blocked. Repeat it while the zone is
    /// not decided: every worksheet is planned under the first, and one whose plan differs
    /// under another is not evaluable (`clockZoneUndecided`), as is one that fails while its
    /// plan differs a day before the capture (`clockStale`: Tableau can serve a view computed
    /// hours before). The source server's zone: UTC for Tableau Public, the server's own zone
    /// for a Tableau Server.
    #[arg(long = "time-zone", value_parser = parse_zone)]
    time_zones: Vec<Zone>,
    /// Leave a job's notebook in the workspace when its job failed, to debug it there. Every
    /// job notebook is otherwise deleted when its job ends (a workspace holds at most 1,000
    /// items); its source is kept locally under `notebooks/`.
    #[arg(long)]
    keep_failed_notebooks: bool,
    /// The most groups a query is measured within budget at on the capacity the model runs on:
    /// a planned worksheet whose query can group by more (from staging's statistics) carries a
    /// `groupingMembers` warning in the plan and the scorecard. The default is measured on an
    /// F8 (docs/performance.md, "Grouping members").
    #[arg(long, default_value_t = GroupingLimits::MEASURED.warn)]
    grouping_warn: u64,
    /// The fewest groups a query is measured to fail at for the capacity's per-query memory: a
    /// worksheet whose query groups by at least this many members is refused
    /// (`groupingMembers`). The default is measured on an F16; an F32 or larger is not
    /// measured.
    #[arg(long, default_value_t = GroupingLimits::MEASURED.refuse)]
    grouping_refuse: u64,
    /// Run the Spark programs (staging, statistics, derive) as one notebook job each, as before
    /// the Spark session: by default they run in one session of the lakehouse, started once and
    /// deleted after the last of them.
    #[arg(long)]
    no_spark_session: bool,
    /// Which staged columns the model also holds, hidden, for finishing blocked worksheets by
    /// hand: `blocked` (every staged column a blocked worksheet reads), `all` (every staged
    /// column) or `none` (only what the planned queries read). No planned query changes.
    #[arg(long, default_value = "blocked", value_parser = crate::migrate::parse_finishing)]
    finishing_columns: FinishingColumns,
}

#[derive(Debug, clap::Args)]
struct PlanArgs {
    /// Workbooks (.twb or .twbx).
    #[arg(required = true)]
    workbooks: Vec<PathBuf>,
    /// Also write each workbook's plan, derive SQL and DAX queries under this directory.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Block every worksheet that reads several related logical tables (`multipleTables`)
    /// instead of planning it across model relationships (rule R2, on by default).
    #[arg(long)]
    no_relationships: bool,
    /// Accepted for scripts written while rule R2 was an experiment: it is on by default.
    #[arg(long, hide = true, conflicts_with = "no_relationships")]
    experimental_relationships: bool,
    /// Plan a map's generated latitude, longitude and geometry from the bundled gazetteer
    /// (`docs/spikes/maps.md`). Not proven against Tableau.
    #[arg(long)]
    experimental_maps: bool,
    /// Plan a condition filter that reads a parameter or text (rule 11, `conditionFilter:parameter`,
    /// `conditionFilter:text`). Not proven against Tableau.
    #[arg(long)]
    experimental_conditions: bool,
    /// Keep the nearest 16 query texts above the worksheet module's bound.
    #[arg(long, hide = true, default_value_t = rfm_plan::Experiments::default().partial_bound)]
    experimental_partial_bound: bool,
    /// Block every worksheet sorted by a measure it does not show that the result would not
    /// return (lostField:sortMeasure), instead of returning it where Tableau lists it and
    /// leaving it out where Tableau does not (rule S1, on by default).
    #[arg(long)]
    no_sort_measures: bool,
    /// Accepted for scripts written while rule S1 was an experiment: it is on by default.
    #[arg(long, hide = true, conflicts_with = "no_sort_measures")]
    experimental_sort_measures: bool,
    /// Plan as if Tableau's clock read this instant in this time zone: an RFC 3339 instant and,
    /// in brackets, the Tableau site's zone (the server's on Tableau Server), for example
    /// `2026-01-31T09:00:00Z[America/Los_Angeles]`. `TODAY()` and `NOW()` return its wall-clock
    /// time in that zone. Without it, a worksheet that reads the clock blocks.
    #[arg(long, value_parser = parse_clock)]
    as_of: Option<Clock>,
    /// Which staged columns the model also holds, hidden, for finishing blocked worksheets by
    /// hand: `blocked` (every staged column a blocked worksheet reads), `all` (every staged
    /// column) or `none` (only what the planned queries read). No planned query changes.
    #[arg(long, default_value = "blocked", value_parser = crate::migrate::parse_finishing)]
    finishing_columns: FinishingColumns,
}

/// The message of an `--as-of` that is not an instant and a zone.
pub const AS_OF_FORMAT: &str = "expected an RFC 3339 instant and the Tableau site's time zone \
     in brackets, such as 2026-01-31T09:00:00Z[America/Los_Angeles] or \
     2026-01-31T09:00:00Z[UTC]; the zone is never assumed";

fn parse_clock(text: &str) -> Result<Clock, String> {
    Clock::parse(text).ok_or_else(|| AS_OF_FORMAT.to_owned())
}

pub(crate) fn parse_zone(text: &str) -> Result<Zone, String> {
    Zone::parse(text).ok_or_else(|| {
        "expected a time zone of the IANA database, such as America/Los_Angeles or UTC".to_owned()
    })
}

fn parse_templates(text: &str) -> Result<Templates, String> {
    [
        Templates::Render,
        Templates::RenderOtherState,
        Templates::RenderOtherVariant,
    ]
    .into_iter()
    .find(|t| t.name() == text)
    .ok_or_else(|| "expected one of: render, renderOtherState, renderOtherVariant".to_owned())
}

/// The scenarios to run: those chosen; when none is, default, or with --templates none, for
/// the pipeline to render every scenario of the capture.
fn chosen_scenarios(args: &DataArgs) -> Vec<String> {
    if args.scenarios.is_empty() && args.templates.is_none() {
        vec![rfm_pipeline::run::DEFAULT_SCENARIO.to_owned()]
    } else {
        args.scenarios.clone()
    }
}

/// `zones` without repeats, in order.
fn unique(zones: &[Zone]) -> Vec<Zone> {
    let mut out: Vec<Zone> = Vec::new();
    for zone in zones {
        if !out.contains(zone) {
            out.push(*zone);
        }
    }
    out
}

pub(crate) fn parse_finishing(text: &str) -> Result<FinishingColumns, String> {
    FinishingColumns::parse(text).ok_or_else(|| "expected one of: none, blocked, all".to_owned())
}

fn parse_deviation(text: &str) -> Result<Deviation, String> {
    Deviation::from_name(text).ok_or_else(|| {
        let names: Vec<&str> = Deviation::ALL.iter().map(|d| d.name()).collect();
        format!("expected one of: {}", names.join(", "))
    })
}

/// Runs `migrate`.
///
/// # Errors
///
/// When a step fails, or (for `data`) when a worksheet is not planned or fails G1.
pub fn run(args: &Args) -> anyhow::Result<()> {
    match &args.command {
        Command::Data(args) => run_data(args),
        Command::Plan(args) => run_plan(args),
    }
}

fn run_data(args: &DataArgs) -> anyhow::Result<()> {
    let binding = args
        .binding
        .as_deref()
        .map(rfm_pipeline::binding::Binding::read)
        .transpose()?;
    let staging_id = match (&binding, &args.staging_id) {
        (Some(binding), _) => binding.binding_id.clone(),
        (None, Some(id)) => stage::validate_staging_id(id)?,
        (None, None) => stage::default_staging_id(&args.workbook),
    };
    let model_id = match &args.model_id {
        Some(id) => stage::validate_model_id(id)?,
        None => staging_id.clone(),
    };
    let out = args
        .out
        .clone()
        .unwrap_or_else(|| PathBuf::from("target").join("rfm-migrate").join(&model_id));
    let workspace_id = crate::fabric::resolve_workspace(args.workspace.as_deref())?;
    let mut options = MigrateOptions::new(
        args.workbook.clone(),
        args.view_url.clone(),
        staging_id,
        out,
        workspace_id.clone(),
        args.lakehouse.clone(),
    )?;
    options.set_model_id(&model_id)?;
    if let Some(model) = &args.model {
        options.model_name.clone_from(model);
    }
    rfm_fabric::model::check_name(&options.model_name)?;
    options.binding = binding;
    options.capture.clone_from(&args.capture);
    options.evidence.clone_from(&args.evidence);
    options.warm_runs = args.warm_runs;
    options.query_limit = std::time::Duration::from_secs(args.query_limit);
    options.worksheet_limit = std::time::Duration::from_secs(args.worksheet_limit);
    options.scenarios = chosen_scenarios(args);
    options.worksheets.clone_from(&args.worksheets);
    options.deviation = args.deviation;
    options.finishing = args.finishing_columns;
    options.experiments.relationships = !args.no_relationships;
    options.experiments.maps = args.experimental_maps;
    options.experiments.conditions = args.experimental_conditions;
    options.experiments.partial_bound = args.experimental_partial_bound;
    options.experiments.sort_measures = !args.no_sort_measures;
    options.templates = args.templates;
    options.force = args.force;
    options.allow_staging = !args.no_stage;
    options.domains = args.domains;
    options.allow_statistics = !args.no_stage;
    options.requests = args.requests;
    options.time_zones = unique(&args.time_zones);
    options.keep_failed_notebooks = args.keep_failed_notebooks;
    anyhow::ensure!(
        args.grouping_warn < args.grouping_refuse,
        "--grouping-warn ({}) must be below --grouping-refuse ({})",
        args.grouping_warn,
        args.grouping_refuse
    );
    options.grouping = GroupingLimits {
        warn: args.grouping_warn,
        refuse: args.grouping_refuse,
    };
    options.spark_session = !args.no_spark_session;

    let http = HttpClient::new(crate::fabric::token_provider()?);
    let clients = Clients {
        fabric: FabricClient::new(http.clone()),
        onelake: OneLakeClient::new(http.clone(), &workspace_id),
        powerbi: PowerBiClient::new(http),
    };
    let migrated = rfm_pipeline::migrate_data(&clients, &options, &mut |line| {
        eprintln!("{line}");
    })?;
    let scorecard = migrated.scorecard;
    crate::print_json(&scorecard)?;
    let mut failed = Vec::new();
    if !scorecard.passed {
        failed.push(format!(
            "{} of {} worksheets (over {} scenario(s)) are not planned or do not pass G1 ({} \
             refused at query time); fused queries that fail fusion conformance or a member's \
             G1: {}; requests that fail answer conformance or a statement's G1: {}",
            scorecard.failing(),
            scorecard.scored(),
            scorecard.scenarios.len(),
            scorecard.refused(),
            scorecard.failing_fused(),
            scorecard.failing_requests()
        ));
    }
    let domains = scorecard.failing_domains();
    if domains > 0 {
        failed.push(format!(
            "{domains} filter control domain(s) do not list what Tableau lists"
        ));
    }
    if !failed.is_empty() {
        bail!("{}", failed.join("; "));
    }
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlanOutput {
    planned: usize,
    blocked: usize,
    /// For each construct, the number of worksheets it blocks, over every workbook.
    constructs: BTreeMap<String, usize>,
    /// Query modules that serve every state, over every workbook.
    modules_complete: usize,
    /// Query modules that leave some states unserved, over every workbook.
    modules_partial: usize,
    /// Planned worksheets whose query carries runtime guards, over every workbook.
    guarded: usize,
    /// What the dashboards' requests issue, over every workbook.
    issuers: usize,
    /// The dashboards' requests, over every workbook.
    requests: usize,
    /// For each reason, the filter actions whose selection is unserved on some planned
    /// targets, and those targets, over every workbook.
    unserved_actions: BTreeMap<String, rfm_pipeline::UnservedCount>,
    workbooks: Vec<PlanReport>,
}

fn run_plan(args: &PlanArgs) -> anyhow::Result<()> {
    let mut output = PlanOutput {
        planned: 0,
        blocked: 0,
        constructs: BTreeMap::new(),
        modules_complete: 0,
        modules_partial: 0,
        guarded: 0,
        issuers: 0,
        requests: 0,
        unserved_actions: BTreeMap::new(),
        workbooks: Vec::new(),
    };
    for path in &args.workbooks {
        let loaded = rfm_pipeline::load(path)?;
        let names = NameMap::synthetic(&loaded.workbook);
        let experiments = rfm_plan::Experiments {
            relationships: !args.no_relationships,
            maps: args.experimental_maps,
            sort_measures: !args.no_sort_measures,
            conditions: args.experimental_conditions,
            partial_bound: args.experimental_partial_bound,
        };
        let options = PlanOptions {
            clock: args.as_of,
            finishing: args.finishing_columns,
            ..PlanOptions::default()
        };
        let model = &loaded.resolution.model;
        let planning = rfm_plan::sharing_names(|| -> anyhow::Result<rfm_plan::Planning> {
            let planning = rfm_plan::plan_with(model, &names, &options, &experiments);
            if let Some(dir) = &args.out {
                rfm_pipeline::write_offline(dir, path, model, &planning)?;
                let cases = rfm_plan::template::conformance(
                    model,
                    &names,
                    (&options, &experiments),
                    &planning.plan,
                    &[],
                );
                let (fused, requests) = rfm_plan::requests::fused_and_request_conformance(
                    model,
                    &names,
                    (&options, &experiments),
                    &rfm_plan::requests::app_requests(&planning.plan),
                    &[],
                );
                write_conformance(dir, path, cases, fused, requests)?;
            }
            Ok(planning)
        })?;
        let report = rfm_pipeline::plan_report(&loaded.file_name, &planning.plan);
        output.planned += report.planned;
        output.blocked += report.blocked;
        output.modules_complete += report.modules_complete;
        output.modules_partial += report.modules_partial;
        output.guarded += report.guarded;
        output.issuers += report.issuers;
        output.requests += report.requests;
        for (construct, count) in &report.constructs {
            *output.constructs.entry(construct.clone()).or_default() += count;
        }
        for (reason, count) in &report.unserved_actions {
            let total = output.unserved_actions.entry(reason.clone()).or_default();
            total.actions += count.actions;
            total.targets += count.targets;
        }
        output.workbooks.push(report);
    }
    crate::print_json(&output)
}

/// The states each planned worksheet's query module is checked under, with the planner's
/// query for each; the text of each type's awkward literals, and of each filter slot form over
/// the states that test normalisation; and the most values a filter state is served with
/// (`conformance.json`): what a renderer of the modules must reproduce. The states past the
/// bounds ([`rfm_plan::template::bounded_states`]) are written as `excess`, by worksheet and
/// why, and counted on stderr. The fused queries' modules are checked alike (`fused`): per
/// state, the fused query or none, and the members it answers. So are the requests as the app
/// sends them (`requests`, a total's statement among them: [`rfm_plan::requests::app_requests`]): per state,
/// the request's text and the planner's statements combined. Written compact
/// ([`rfm_plan::conformance`]).
fn write_conformance(
    dir: &Path,
    workbook: &Path,
    conformance: rfm_plan::template::Conformance,
    fused: (
        Vec<rfm_plan::template::FusedConformanceCase>,
        Vec<rfm_plan::template::GroupExcess>,
    ),
    requests: (
        Vec<rfm_plan::requests::RequestConformanceCase>,
        Vec<rfm_plan::template::GroupExcess>,
    ),
) -> anyhow::Result<()> {
    let ((fused, fused_excess), (requests, request_excess)) = (fused, requests);
    let disagree = |agrees: &mut dyn Iterator<Item = bool>| {
        let (mut no, mut all) = (0, 0);
        for a in agrees {
            all += 1;
            no += usize::from(!a);
        }
        (no, all)
    };
    let (case_disagree, cases) = disagree(&mut conformance.cases.iter().map(|c| c.agrees()));
    let (fused_disagree, fused_cases) = disagree(&mut fused.iter().map(|c| c.agrees()));
    let (request_disagree, request_cases) = disagree(&mut requests.iter().map(|c| c.agrees()));
    let case_excess: usize = conformance.excess.iter().map(|e| e.states).sum();
    let group_excess: usize = fused_excess
        .iter()
        .chain(&request_excess)
        .map(|e| e.states)
        .sum();
    let stem = workbook
        .file_stem()
        .map(|s| rfm_plan::names::slug(&s.to_string_lossy()))
        .unwrap_or_default();
    let path = dir.join(stem).join("conformance.json");
    let artifact = rfm_plan::conformance::artifact(
        conformance,
        (fused, &fused_excess),
        (requests, &request_excess),
    )?;
    std::fs::write(&path, rfm_plan::conformance::text(&artifact)?)
        .with_context(|| format!("cannot write {}", path.display()))?;
    if case_disagree > 0 {
        eprintln!(
            "{}: {case_disagree} of {cases} conformance states disagree with the planner",
            workbook.display(),
        );
    }
    if case_excess > 0 {
        eprintln!(
            "{}: {case_excess} conformance states left out (`excess` in {} says which and why)",
            workbook.display(),
            path.display()
        );
    }
    if group_excess > 0 {
        eprintln!(
            "{}: {group_excess} fused or request conformance states left out (`fusedExcess`, `requestExcess` in {})",
            workbook.display(),
            path.display()
        );
    }
    if fused_disagree > 0 {
        eprintln!(
            "{}: {fused_disagree} of {fused_cases} fused conformance states disagree with the planner",
            workbook.display(),
        );
    }
    if request_disagree > 0 {
        eprintln!(
            "{}: {request_disagree} of {request_cases} request conformance states disagree with the planner",
            workbook.display(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;

    #[derive(Debug, clap::Parser)]
    struct Cli {
        #[command(subcommand)]
        command: Command,
    }

    #[test]
    fn data_takes_a_deviation_scenarios_worksheets_and_a_model_id() {
        let cli = Cli::try_parse_from([
            "x",
            "data",
            "book.twbx",
            "--view-url",
            "https://example.com/v",
            "--deviation",
            "exclude-keeps-grouping",
            "--scenario",
            "s1",
            "--scenario",
            "s2",
            "--worksheet",
            "Sheet 1",
            "--model-id",
            "m1",
        ])
        .unwrap();
        let Command::Data(args) = cli.command else {
            panic!("not data")
        };
        assert_eq!(args.deviation, Some(Deviation::ExcludeKeepsGrouping));
        assert_eq!(args.lakehouse, "rfm_slice_lakehouse");
        assert_eq!(args.scenarios, ["s1", "s2"]);
        assert_eq!(args.worksheets, ["Sheet 1"]);
        assert_eq!(args.model_id.as_deref(), Some("m1"));
        let cli = Cli::try_parse_from(["x", "data", "b", "--view-url", "u"]).unwrap();
        let Command::Data(args) = cli.command else {
            panic!("not data")
        };
        assert_eq!(
            chosen_scenarios(&args),
            [rfm_pipeline::run::DEFAULT_SCENARIO]
        );
        assert!(args.worksheets.is_empty());
        assert!(args.templates.is_none());
        assert!(
            Cli::try_parse_from(["x", "data", "b", "--view-url", "u", "--deviation", "nope"])
                .is_err()
        );
    }

    #[test]
    fn data_takes_a_template_mode() {
        let parse = |mode: &str| {
            Cli::try_parse_from(["x", "data", "b", "--view-url", "u", "--templates", mode]).map(
                |cli| match cli.command {
                    Command::Data(args) => args.templates,
                    Command::Plan(_) => None,
                },
            )
        };
        assert_eq!(parse("render").unwrap(), Some(Templates::Render));
        assert_eq!(
            parse("renderOtherState").unwrap(),
            Some(Templates::RenderOtherState)
        );
        assert_eq!(
            parse("renderOtherVariant").unwrap(),
            Some(Templates::RenderOtherVariant)
        );
        assert!(parse("other").is_err());
        let cli =
            Cli::try_parse_from(["x", "data", "b", "--view-url", "u", "--templates", "render"])
                .unwrap();
        let Command::Data(args) = cli.command else {
            panic!("not data")
        };
        assert!(
            chosen_scenarios(&args).is_empty(),
            "every captured scenario"
        );
    }

    #[test]
    fn plan_reports_synthetic_workbooks() {
        let fixture = rfm_testkit::workspace_root()
            .join("crates")
            .join("resolve")
            .join("tests")
            .join("fixtures")
            .join("semantics.twb");
        let loaded = rfm_pipeline::load(&fixture).unwrap();
        let names = NameMap::synthetic(&loaded.workbook);
        let planning = rfm_plan::plan(&loaded.resolution.model, &names, &PlanOptions::default());
        let report = rfm_pipeline::plan_report(&loaded.file_name, &planning.plan);
        assert_eq!(report.planned + report.blocked, report.worksheets.len());
        assert_eq!(
            report.modules_complete + report.modules_partial,
            report.planned
        );
        assert!(
            report
                .worksheets
                .iter()
                .all(|w| w.planned || !w.blockers.is_empty())
        );
    }
}
