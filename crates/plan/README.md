# rfm-plan: contributor guide

This crate turns a resolved workbook (`rfm_ir::semantic::SemanticModel`) and the names its
extracts get when staged (`NameMap`) into a data plan (`rfm_ir::plan::DataPlan`): one physical
design per data source, which becomes the model tables and the semantic model, and one query
plan per visible worksheet, or the typed reasons why a worksheet cannot be planned yet. It also
emits the plan: Spark SQL for the model tables (`sql`) and one DAX query per worksheet (`dax`).

This guide is for an engineer, or a coding agent, who has been given **one construct to
support**. Read `AGENTS.md` at the repository root first, then sections 5 and 6 of
`docs/architecture.md` (the order of operations every rule follows), `docs/performance.md`
(the approved query forms), gate G1 in `docs/validation.md`, and `docs/spikes/data-path.md`
(how the existing rules were proven).

## Module map

Every module starts with a doc comment that says what it owns; this is the summary.

| Module | Owns | Typical change |
|---|---|---|
| `lib.rs` | the public surface: `plan`, `plan_with`, `NameMap`, `PlanOptions`, `Deviation`, `Experiments` | rarely |
| `blockers.rs` | **the registry**: one entry per unsupported construct, its stable name, codes, description and where support goes | remove an entry when you support it |
| `codes.rs` | the `PLN` diagnostic codes | add a code for a new kind of refusal |
| `names.rs` | binding of fields to staged tables and columns, the logical table of each staged table and the relationships between them; the name of each model table, unique across data sources (`name_model_tables`); the staged Delta types the planner reads | a new staged type, a query across a relationship |
| `literal.rs` | exact, locale-independent reading and writing of literals (numbers, dates, times) | a new literal kind |
| `functions.rs` | **the function table**: one row per operator, function and aggregation, with its Spark and DAX forms and its null, type and edge-case behaviour; the check that each engine has a form for each node | add a row per function |
| `expr/mod.rs` | translation from the calc syntax tree: the lowering state, fields, references, literals | a new kind of field (bins, groups, combined fields, parameters) |
| `expr/types.rs` | node constructors and type rules: aggregate result types, coercion | type rules |
| `expr/operators.rs` | unary and binary operators, `IN`, `IF`, `CASE` and their typing | an operator for new operand types |
| `expr/calls.rs` | **the function rules**: one `Rule` per Tableau function the translator lowers | add a rule per function |
| `expr/lod.rs` | level-of-detail expressions: requests, dimensions (fields or, for FIXED, expressions), FIXED and table-scoped windows inside a row expression | nested LOD, INCLUDE or EXCLUDE on an expression |
| `expr/params.rs` | parameters under a state: the typed literal, folding of what the value decides, the record of each read, state labels for design columns | a parameter type or a folded form |
| `expr/sets.rs` | sets: membership of the saved members as a row-level condition, `IN` a set | condition, top-N or multi-field sets |
| `planner/mod.rs` | `plan`: every visible worksheet in id order, the designs they keep, cross-worksheet checks | rarely |
| `planner/options.rs` | `PlanOptions` and the deliberate violations (`Deviation`) | add a deviation with each rule |
| `planner/worksheet.rs` | one worksheet: binding to a data source, the logical table it reads, the phases in order, trial emission | a new phase; a query across logical tables; multiple data sources |
| `planner/design.rs` | the physical design: copied, derived and key model columns and their names, row filters, semi joins and relationships of a model table | new column kinds |
| `planner/naming.rs` | the names of derived columns, from the fields of the data source that give each definition by itself (row value, date part or truncation, aggregate argument), in one order over the fields, never in the order worksheets ask; constants by value | a new kind of definition a field gives by itself |
| `planner/relationships.rs` | a query across model relationships (`Experiments::relationships`): a root and a tree of relationships (R2), including composite or computed keys (R2.11); key checks from the staged statistics; integer model keys per edge; guarded physical lookups and grouped lookups across a bridge ([R3](../../docs/evidence.md#calculations-across-relationships-r3)) | a measure of a related table, many-to-many lookups, a data source filter on a related table |
| `planner/grain.rs` | the view's grain: panes, dimensions, the column of each dimension instance | densification, derivations |
| `planner/filters.rs` | filters: one rule per scope, stage and kind; filter members as literals | a filter kind or stage |
| `planner/params.rs` | parameter-dependent row-level values as design columns per value, and the record of what each parameter changes | the per-value threshold, a new realization |
| `planner/param_filters.rs` | filters whose condition depends on a parameter: member filters, per-value columns, constant conditions | a parameter in a filter kind |
| `planner/measures.rs` | measures: aggregation of a field, user aggregates, measure names | measure derivations |
| `planner/table_calcs.rs` | table calculations on a measure: addressing, ordering, the running sum | a quick table calculation |
| `planner/guard.rs` | the check that every field on the view is a column of the result or blocks the worksheet (`lostField`) | a place on the view whose fields Tableau returns |
| `planner/order_values.rs` | the value per member a header is sorted by where the view's rows do not give it (`QueryPlan::order_values`): the sort's aggregate as a total partitioned by the member, a result column no comparison with Tableau reads | a sort kind or filter the value can be computed under |
| `planner/lod.rs` | level-of-detail values: placement at their grain, the FIXED value under a context filter as a query measure (L5), the nested FIXED (L6 in `sql.rs`); a FIXED in a row expression of another body (L10, `lod_in_expression`); SUM, COUNT and AVG of a value read only through FIXED values, once per combination of their dimensions (L9, `fixed_grain_values` in `planner/worksheet.rs`) | other `dynamicFixed` and `nestedLod` forms; the other aggregates of such a value (`fixedGrainAggregate`, checked in `planner/worksheet.rs`); a query sum compared with a staged one (`crossEngineComparison`, the same file) |
| `planner/result.rs` | result columns, their mapping to Tableau's column instances, name collisions | Measure Names and Values |
| `planner/engines.rs` | the check that each engine has a verified form for what it is given | rarely |
| `planner/bounds.rs` | bounds from staging's counts (rows, distinct values); forms blocked above the size they are measured within budget at | a form measured at scale (`docs/spikes/scale.md`) |
| `planner/collation.rs` | text whose values differ only in case, where an engine compares unlike Tableau or, under a collation that ignores case, where the worksheet shows the text (`caseVariants`), a primary collation over values outside printable ASCII (`collation:accentInsensitive`), and `statistics:missing` where that is not known | a collation rule |
| `planner/diagnostics.rs` | one diagnostic per blocker and one per worksheet | rarely |
| `planner/finishing.rs` | after every worksheet is planned: the hidden copies of the staged columns blocked worksheets read (`FinishingColumns`, `--finishing-columns`), added to the existing model tables or to a table of their own, and each blocked worksheet's hand-off (`WorksheetPlan::finishing`: the columns, calculations, parameters, relationships, filters and shelves it reads) | something more a person finishing a worksheet needs |
| `remainder.rs` | the hand-off as Markdown, the app's `queries/<name>.remainder.md` | its wording |
| `sql.rs` | the Spark SQL emitter (derive step): quoting, literals, the node forms | a node's Spark form |
| `dax.rs` | the DAX emitter: quoting, literals, `SUMMARIZECOLUMNS` and the node forms | a node's DAX form |

Relationship notation used in the planner (separate from the `layerCopies` rules of [evidence](../../docs/evidence.md#layercopies), which also use R numbers):

- **R2:** Plan a worksheet over a tree of logical tables rooted at the table all its measures read; each edge is a single-direction many-to-one model relationship with a unique key on the one side. A one-pane view without measures can also group on the many-side root or literals across one physical-key edge, if the related table only filters it.
- **R2.11:** For several equalities or a calculated key part (non-text, on the many side only), use one integer key per edge: number the one side's distinct non-null combinations and look up the number for the many side's parts.
- **J:** Aggregate at the join grain without duplicating root rows in the model: look up the other side's per-key FIXED values and use its match count where multiplicity matters.
- **A → U ← B:** A is the root many side and B is the opposite many side. Both reach the unique bridge U, so a row of A can match multiple rows of B through U.
- **P2 (relationships):** At each end, count distinct complete computed keys, rows with any null key part, and rows with a complete key that has no match at the other end; P2 in `expr/params.rs` instead folds expressions decided by parameter state.

Ownership follows the table. Two engineers who work on constructs in different rows rarely
touch the same file. The shared files are the registry, the function table and the function
rules (each change is one sorted entry, so conflicts are small and mechanical), the snapshot
files, and the expected corpus counts in `crates/pipeline/tests/corpus_plan.rs`.

## The life of a worksheet

`plan` takes the visible worksheets in id order. For each one (`planner/worksheet.rs`):

1. **Binding.** The worksheet must use exactly one data source, staged as exactly one table
   (`noDatasource`, `multipleDatasources`, `unstagedSource` and `multipleTables` block here).
   A data source with several tables is planned once as if it had one, only to report what
   else blocks the worksheet.
2. **Design.** The worksheet works on a copy of its data source's design (`planner/design.rs`):
   the columns that earlier worksheets added, to which this worksheet adds its own. The copy is
   kept only if the worksheet plans completely, so no query reads what a blocked worksheet
   would have added.
3. **Phases**, in this fixed order. A derived column's name does not depend on that order or
   on which worksheets plan (`naming.rs`; `crates/pipeline/tests/naming.rs` plans each
   worksheet alone and each sample in reverse and fails on any name or query text that moves),
   except for a definition no field gives by itself (an operand, a condition), which keeps
   its first asker's name:
   1. grain (`grain.rs`): panes, densification, the resolver's grain;
   2. dimensions (`grain.rs`): one model column per dimension instance (a copy, a date part, a
      truncation, a row-level calculation or a static FIXED value);
   3. filters (`filters.rs`): each filter by scope, stage and kind, with its members read as
      typed literals;
   4. measures (`measures.rs`): one aggregate expression per measure instance, lowered by
      `expr` in aggregate mode;
   5. level-of-detail values (`lod.rs`): FIXED values as columns, INCLUDE and EXCLUDE in the
      query, at their own grain;
   6. result columns (`result.rs`) and table calculations (`table_calcs.rs`);
   7. engine checks (`engines.rs`): each node must have a verified form in the function table
      for the engine it goes to;
   8. checks against the staged copy's counts, once the query exists: windows whose direct
      form is quadratic (`table_calcs.rs`), computed dimensions with too many combinations
      (`bounds.rs`), text with case variants (`collation.rs`). Rows and distinct values come
      from the staging result; the case-folded distinct count comes from the staged copy's
      statistics document, which a separate read-only program computes (`stats.py`), so a
      new statistic never changes the staging key or forces a restage. Planned without a
      Lakehouse (`migrate plan`), these checks block nothing (G1 is the check). Planned on a
      staged copy (the binding carries the command that computes the statistics), a rule
      that needs a statistic the document does not have blocks as `statistics:missing`,
      naming that command, and only where the rule would block if the statistic were
      unfavourable: unknown is not "no variants". A rule that needs a new statistic adds it
      to `stats.py` (one more aggregate in the table's single pass) and reads it through
      `StagedColumn`; the older documents are then not current and are completed by the
      next statistics run, without restaging.
4. **Trial emission.** The query is emitted as DAX and the design as Spark SQL; a refusal by
   either emitter blocks (`dax:emit`, `spark:emit`).
5. **Outcome.** A worksheet with no blocker gets its query plan. Otherwise it gets every
   blocker, sorted and deduplicated, so one pass reports everything that blocks it.

After all worksheets, `plan` checks for names shared across worksheets (`nameCollision`) and
writes one diagnostic per blocker and per worksheet. A late derived column for a cross-table
calculation takes its caption, or a free suffix if a model column, measure, or query-time
level-of-detail value has that name. The names of planned worksheets sharing the design are
reserved first, so a new column cannot rename them or block them. Last, `planner/finishing.rs`
adds the finishing columns: hidden copies of the staged columns blocked worksheets read, which no query
reads, so that adding them changes no query, name or row (`tests/finishing.rs` checks that the
plan at `none` is the default plan without them), and writes each blocked worksheet's hand-off.
A rule that makes a worksheet plan removes its hand-off; nothing else is needed.

Expressions go through `expr` in one of two modes. **Row** mode gives a row-level expression
over staged columns, which becomes a derived model column computed by Spark. **Aggregate** mode
gives an expression over aggregates, which becomes a DAX measure. Lowering continues past a
blocker, so every blocker in a calculation is reported.

## The blocker registry

`blockers.rs` lists every construct the planner does not support. Each entry has:

- a **stable name**: what `migrate plan` reports and `docs/evidence.md` tallies;
- the **diagnostic codes** it may carry, the usual one first;
- a **description**;
- the **place where support would be implemented**, a path under `src/` that a test checks
  exists.

A family entry (`function`, `aggregate`, `datePart`, `literal`, `dax`, `spark` and others)
has members named `family:detail`, for example `function:LEFT`. Blockers are raised only
through the registry: `b::CONTEXT_FILTER.raise().at(node, message)`, or
`b::FUNCTION.member(name)`. A different code goes through `.code(codes::X)`, which must be one
of the entry's codes. The corpus test fails if a blocker names a construct that is not in the
registry, or carries a code its entry does not list.

`migrate plan` over the corpus prints, per worksheet, whether it is planned or which constructs
block it. That list is the work plan.

`domainMember:*` refuses wiring a Measure Names control, not the worksheet. The worksheet keeps
the saved query and `ASM0408` names the first applicable reason:
`driven` (an action, parameter or scenario filter drives it), a
[`DomainRefusal` key](../ir/src/semantic/measure_domain.rs) such as `textSource`, `layout`
(more than one grain or layer, or a carried measure), `shared` (a filter group), `bound`
(more than 27 members), `arm` (an additional measure does not plan), `order` (the saved
drawing order would change) or `unlistedOrder` (a sort's unlisted tail is not established).

### Nested pane grains

The planner admits an independent numeric literal under `MIN` on a finer pane's
axis, with a typed blank on strictly coarser rows, only in the
[witnessed shape](../../docs/evidence.md#a-constant-axis-at-a-finer-pane-grain).
Older fill rules and other refusals still apply. The test deviation
`finer-literal-axis-filled` puts the constant on the wrong rows without changing
their grouping keys.

### `layerCopies`

Tableau lists a layered mark once or once per layer. At one grain, the planner now lists it once
in these arrangements:

- The same axis measure on every layer, with a discrete shelf header, no continuous dimension,
  and card dimensions only on colour or absent (R1, R2).
- The same axis measure on every layer over a continuous dimension, with neither a header nor a
  card dimension (R1b). With both a header and a continuous dimension and no card dimension, the
  existing once-per-layer rule still applies.
- Different measures under a header other than a date truncation, no continuous dimension or
  Measure Names or Measure Values, and card dimensions only on colour or text (R5).
- Different measures with a header and continuous dimensions, only when those continuous
  dimensions are date truncations.
- Different measures over a continuous non-date dimension with no header or card dimension,
  when the marks are Automatic and the layers use the same encodings apart from text and tooltip
  (R6).

R8 checks for later-card discrete aggregates absent from the first card in the rules it guards.
The observed per-layer arrangement has a discrete aggregate on the later card and none on the
first card.
Quick percent of total on either axis of a two-layer fold of different measures replaces an
older once-listing with `layerCopies` but leaves an older refusal or per-layer listing alone.
The repeated-measure header rules (R1 and R2) also hold a line folded with circles or shapes
at the view's grain: both axes draw the same ordinary measure, the opposite shelf has a raw
or date-part discrete header, and neither shelf has a date truncation or continuous dimension.
The pinned-sample test stopped a broader rule that also held a raw continuous date with no
header, even though its worksheet lists once. These specific refusals take precedence over the
shared-fold rule.

If the older rules cannot tell, a fold of exactly two different single axes at one grain can
share a row set. Every card dimension must already be on the shelves, which hold only plain
or grouped headers (not raw dates) or continuous date parts without a header and no additional
shared continuous measure. Measure Names and Measure Values cannot be displayed. A discrete
aggregate on the later card is allowed only if the first card holds a discrete aggregate too.
This rule does not admit quick percent of total on either axis or a fold that pairs circles
or shapes with either a line or an Automatic mark that the planner does not infer as bars.
See [listing evidence](../../docs/evidence.md#layercopies) for the limits of these holds.
In a union of grains, layers can merge at one grain even if they repeat an axis
measure; a folded view still needs an established once-listing for that group (R3). A folded
view with an empty coarser All pane can omit it and list its full-grain layers separately when
they repeat one axis under a header, with no continuous dimension, a card dimension, and neither
Measure Names nor Measure Values (R4).

Unestablished arrangements still block: a repeated measure beside other axis measures, a
donut with no shelf dimension that does not match an existing rule, different measures under a
truncation header or over a continuous date where no other rule applies, and layered
Measure Names or Measure Values not covered by their own rules. A dual axis of two dimensions
is no longer treated as one mark listing.

## Adding support for a construct

1. **Pick the entry** and read what the corpus says about it: `docs/evidence.md`, the section
   "What blocks the data path, by construct", and
   `rayfin-migrate migrate plan corpus/workbooks/*.twbx`, which shows which samples and
   worksheets it blocks and what else blocks them. Prefer a sample where it is the only
   blocker, so that you can prove it live.
2. **Write down the rule before the code**: what Tableau computes, at which stage of the order
   of operations, and the approved query form or physical column that computes the same thing
   (`docs/performance.md`). If no approved form exists, stop and ask. Do not invent one.
3. **Implement it in the module the entry names.** Keep the change inside that module: a new
   filter kind is a function in `filters.rs`, a new function is a row in `functions.rs` plus a
   rule in `expr/calls.rs`. Anything the rule cannot handle still blocks, with a more precise
   name if useful. A rule that covers part of a construct leaves an entry, or a family member,
   for the rest.
4. **Remove the registry entry** (or narrow it). The compiler then shows every place that
   raised it.
5. **Add a deliberate violation** of the rule (below), so that G1 can show it has teeth.
6. **Test** (below). Update the expected counts in `crates/pipeline/tests/corpus_plan.rs` for
   the samples the construct now plans, and nothing else.
7. **Prove it live** against Tableau (below), on every sample where it is now the last blocker.
8. **Record the evidence**: the rule, the run, the scenarios and the teeth checks, in the
   form of `docs/spikes/data-path.md`. Propose changes to `docs/evidence.md` in your pull
   request.

## The test pattern

- **A synthetic workbook variant.** `tests/fixtures/lod_variants.twb` is a small synthetic
  workbook (a table `Shop` with dimensions, a measure and a date). Add a worksheet to it that
  uses the construct, or vary it inside a test by string replacement, as
  `a_dimension_that_shows_missing_values_blocks` in `tests/variants.rs` does. Use synthetic
  names only, never a sample's field names or data. Add a second fixture when the construct
  needs a different shape of data source.
- **Assertions that name the rule.** Assert what the rule decides: the stage of a filter, the
  realization of a LOD value, the grain of a measure. Asserting only that "it plans" is not
  enough.
- **Snapshots** of the plan, the derive SQL and every DAX query
  (`plans_sql_and_queries_are_stable` in `tests/variants.rs`). Review each change with
  `cargo insta review`. An unexpected change elsewhere in a snapshot is a bug in your change.
- **Variants that must block.** For each case the rule does not cover, add a variant and
  assert the blocker's construct name.
- **Hostile names** (`tests/adversarial.rs`). If the rule puts a new name or literal into
  either emitter, extend the hostile-name variants and check that the output still parses as
  intended.
- **Corpus counts** (`crates/pipeline/tests/corpus_plan.rs`): planned and blocked per sample.
  It also checks that planning is deterministic, that every planned worksheet emits DAX, and
  that every blocker is in the registry. Corpus tests assert counts and outcomes only. Nothing
  derived from a sample goes into a committed file.

Run the tests with:

```powershell
cargo xtask corpus fetch
$env:RFM_REQUIRE_CORPUS = "1"
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo fmt --all --check
```

## Proving a rule against Tableau

`rayfin-migrate migrate data` runs the whole data path on a sample:

1. capture, or reuse, the oracle;
2. stage the extracts into the Lakehouse;
3. plan;
4. derive the model tables with Spark;
5. deploy a Direct Lake model;
6. run one DAX query per worksheet;
7. gate each result against Tableau (G1).

Its exit code is 0 only when every chosen worksheet is planned and passes G1 in every chosen
scenario. All artifacts go to `--out`, which must be outside the repository or in a gitignored
path, because they hold a sample's names and data.

```powershell
$env:RFM_CAPTURE_DIR = "$env:USERPROFILE\.rayfin-migrate\captures"
rayfin-migrate migrate data corpus\workbooks\<id>.twbx `
  --view-url <the capture's source.viewUrl> --capture $env:RFM_CAPTURE_DIR\<id>.json `
  --staging-id <id> --model-id <your_work> --out <outside the repo>
```

**Two ids.**

- `--staging-id` names a copy of the sample's extracts: the staged tables, the staging
  notebook and `Files/rfm/staging/<staging id>/`. Everyone working on one sample can share one
  staging id and stage it once.
- `--model-id` (default: the staging id) names what you build on that copy: your model
  tables, the derive notebook, `Files/rfm/models/<model id>/` and the semantic model
  `rfm_<scope>_model_<model id>`. Use your own model id, so that your tables and model are
  separate from everyone else's.

A model id whose tables were derived from another staging id is refused unless you pass
`--force`.

On a shared staging id, pass `--no-stage`: the run stops instead of restaging when the staged
copy is not current, so that only its owner ever replaces it.

**What is skipped.** Staging, the derive step and the deployment each record a content hash
with what they produce in Fabric:

- staging: `inputKey` in `g0.json`;
- the derive step: `inputKey` in `Files/rfm/models/<model id>/derive.json`;
- the deployment: `Files/rfm/models/<model id>/model.json`.

A step is skipped when its product is current, whatever `--out` is and whichever machine runs.
The scorecard's `steps` say for each step whether it ran, why, and how long it took. A change
that only alters DAX skips everything up to the queries, and reruns into the same `--out` send
only the queries whose key changed (the model's contents, the query plan or its DAX); the
others' saved results are read back and G1 is evaluated on them again. A change that alters the
physical design rederives, and redeploys only if the TMDL changed (otherwise it only refreshes).
`--force` runs everything.

The first refresh after derive writes a new model table can fail for minutes with `0xC14700DF`
("source tables either do not exist"), even though the table exists. The model step retries
that error alone, for up to 10 minutes, and the step `tables readable` shows how long it
waited. A run that fails past the bound can simply be rerun. The measurements are in
`docs/spikes/data-path.md` ("Direct Lake and new tables").

**A fast loop.** Rerun only what you are working on:

- `--worksheet "<name>"` (repeatable) queries and gates only those worksheets. Every worksheet
  is still planned, and the model still holds what they all need.
- `--scenario <id>` (repeatable) gates against each of the capture's scenarios in one run, on
  one model.

With staging, the derive step and the model current, a one-worksheet rerun takes about 15 s.

**The corpus run.** `cargo xtask corpus run --model-prefix <yours>` runs `migrate data` on every
sample, on the shared staged copies `p2_<id>` (`--staging-prefix`), with model ids
`<prefix>_<id>`, and never stages. It prints and writes (`summary.json` under `--out`) per sample
and in total: worksheets visible, planned, passing G1, failing (by class), not evaluable, and
times. A sample without a capture is `not evaluable`, one with nothing planned is `blocked`, one
whose staged copy is not current is `not staged`. A capture with failures still runs: G1 judges
them per worksheet (`docs/validation.md`), and the summary counts them by reason, with how many
were tolerated and how many worksheets they leave not evaluable. Worksheets passing G1 is the
metric each merge is measured by; run it before and after your change.

**Scenarios.** A rule is proven only in the states that were captured. Capture scenarios that
exercise it: a filter on the dimension the rule is about, on an unrelated dimension, and
selecting several members.

```powershell
rayfin-migrate oracle capture <view url> --scenarios scenarios.json --out <capture>.json
```

The format is `{"scenarios": [{"id": "...", "steps": [...]}]}`. The steps a scenario can use
are listed in `crates/pipeline/src/scenario.rs`. A step that cannot be expressed is refused,
not approximated.

## Deliberate violations: does the gate have teeth?

Every rule comes with a way to break it on purpose, so that you can show G1 fails when the rule
is wrong.

1. Add a variant to `Deviation` in `planner/options.rs`, with a kebab-case name and a doc line
   saying what it breaks. Apply it at the one place in the rule where the right decision is
   made.
2. Run the sample with `--deviation <name>`, on the worksheets and scenarios where the rule
   matters (`--worksheet`, `--scenario`). The run must exit 1, with the G1 class you predicted
   beforehand (for example `measureValues` or `missingRows`), written in `g1/<worksheet>.json`.
3. Write down any scenario where the deviation does not fail, and why. A rule that changes
   nothing on any sample is covered by a synthetic snapshot only. Say so.

## Function mappings

A function is supported only when the function table says how it behaves in all three
systems.

1. Add a `Mapping` row to `functions.rs`, in key order. It has the Tableau form, the Spark form
   and the DAX form (`None` where no form is verified), and its `semantics`: what happens on
   null and blank, the result type (integer, real, date, date-time), the edge cases (empty
   input, division by zero, out-of-range values) and the collation for text. Where DAX
   behaves differently on blank, the DAX form guards for it explicitly, and only when the
   operand can be null.
2. Add a `Rule` to `RULES` in `expr/calls.rs`, in name order, with the arities it accepts and
   the mapping rows it relies on. Type the result exactly as the mapping states. A type the
   mapping does not cover blocks with `function:<NAME>` and `TYPE_MISMATCH`.
3. Give each emitter the node's form. `functions::supported` lets the engine checks pass a node
   only if its engine has a form.
4. **Verify the statement**: unit tests per arity, with null arguments and each edge case, in
   both emitters. Then a live run on a sample that uses the function, or on a synthetic
   calculation compared against a Tableau capture. A statement nobody has checked against
   Tableau is marked as unverified in its `semantics`: every `semantics` ends in "Verified
   against Tableau (sample, scope)." or "Not verified against Tableau."
5. **Hold the two engines together**: add cases that hit the function's edges to
   `tests/xengine/mod.rs`, run the live cross-engine check
   (`RFM_XENGINE_RECORD=1 cargo test -p rfm-pipeline --test cross_engine -- --ignored`) and
   commit the re-recorded `tests/fixtures/cross_engine_expected.json` with the
   `cross_engine` snapshot. Where the engines cannot be made to agree, the function is
   supported in one engine only. See `docs/spikes/functions.md`.

## Names and literals

Names and literals from a workbook are untrusted.

- Each emitter quotes every identifier and string literal: DAX `'table'[column]`, `"text"`;
  Spark ``` `name` ```, `'text'`.
- Literals are read and written exactly and without locale by `literal.rs`: integers are
  64-bit, reals are written in Rust's shortest round-trip form, dates are `YYYY-MM-DD` real
  calendar dates, and times are `HH:MM:SS`. Each emitter checks a literal again before
  writing it, because a plan can come from elsewhere (a parameter value, a hand-edited plan).
- A literal without an exact reading blocks (`literal:<kind>`).
- The names that queries use for their own variables and helper columns are reserved. A
  workbook name that clashes with one blocks.

Do not build query text by concatenating a workbook value anywhere except through the
emitters' quoting functions.

## Rules of the road

- **Approved query forms only** (`docs/performance.md`). A new form is a design decision, not
  an implementation detail.
- **Nothing guessed.** A construct the rules do not cover blocks with a registry name. A
  plausible query is never emitted.
- **Physical columns over query-time work.** Whatever the data alone determines (copies, date
  parts, row-level calculations, static FIXED values) is a model column computed by Spark.
  Only what depends on the view or its filters is computed in DAX.
- **No special cases for a sample.** Nothing in this crate names a workbook, a field or a
  value. A rule that passes on a sample for a reason that does not hold in general is wrong,
  even if it passes G1.
- **Deterministic output.** The same input gives byte-identical plans, SQL and DAX. Iterate
  over ordered maps and sort before emitting.
- **Report everything.** Lowering and planning continue past a blocker, so that a worksheet
  reports every construct that blocks it.
