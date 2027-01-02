# Backlog

Follow progress in the issues, by their area labels, and in [CHANGELOG.md](../CHANGELOG.md).

What is left to do, ordered by how much each item frees, so that you can pick the one that
matters most. How to contribute: [CONTRIBUTING.md](../CONTRIBUTING.md).

**Date and tree.** The census tables start from the 2026-12-19 tree. The worksheet-blocking
table includes the 2026-12-26 planner changes; see [CHANGELOG.md](../CHANGELOG.md).

**How the numbers were produced.**

- The census of 300 public showcase workbooks, run over a supplied folder with the two
  commands in [getting-started.md](user/getting-started.md#3-the-census-over-a-folder)
  (`cargo xtask census run`, then `cargo xtask census report`). It runs every offline stage and
  needs no Tableau and no Microsoft Fabric.
- The 8 sample workbooks of `corpus/`, run end to end against Microsoft Fabric and compared with
  Tableau's own data and pictures (the drawing and control rows below).

These are public showcase workbooks. The numbers say what blocks them; they are not a promise
about anyone else's workbooks. Run the census on your own folder to get the same tables for it
([plan.md](user/plan.md)).

**To regenerate the tables**, run the census and read its `report.md`: "Blocking constructs" (the
construct tables here, ranked by the column "Sole blocker"), "Functions / Not lowered by a rule",
"App placeholders", "Filter actions unserved" and "Visual diagnostics". `report.json` holds the
same, with every construct (`constructs`). The column `Area` here is the area of the tool the
census report assigns each construct to.

**Status.** `open`: nobody is on it. `in progress`: someone is; ask in the item's issue before you
start. `needs evidence`: what Tableau does is not established; the first contribution is the
evidence, not the code. When an item is closed, it leaves its table and is listed under
[Closed](#closed) with a link to what closed it.

**Evidence.** A rule is accepted only with evidence of what Tableau does
([CONTRIBUTING.md](../CONTRIBUTING.md#the-rule-evidence-of-what-the-source-does)). The kinds named in
the tables:

- **capture**: Tableau's own data (and pictures) for a worksheet with that shape, captured from a
  public workbook (`rayfin-migrate oracle capture`), compared with what the rule computes;
- **scenario**: a capture of the worksheet after a state change (a filter, a parameter, an
  action), when the rule is about what happens on a change;
- **scale**: a measurement over many public workbooks (the census, or a batch run);
- **controlled workbook**: a workbook made for the purpose and published, when no public workbook
  settles the question ([Needs a Tableau site](#needs-a-tableau-site)).

## Access exporter: package-cleaning ceiling

**Open; the design was read and the cap stays for now.** The Access exporter can finish
reading table and query rows but still refuse to write a complete bundle: the package cleaner caps
each XML part at 2,000,000 nodes, independently of the row and time limits. A wider table can reach
this cap with only tens of thousands of rows. Larger join limits do not help a table whose rows stop
the export. No production database has been measured; real row and filled-cell counts are needed
before changing the cap. With the cap raised in a private copy, cleaning two generated rows parts
at 3.00 and 5.00 million nodes took 5.01 and 10.64 seconds, with peak private commit of 244 and
317 MiB respectively. Weigh leaving out only the rows part that is over the limit, by name, before
raising the cap.

## Access forms: exact arithmetic when a source is unread

**Open; follow up in the second part of the engine record.** `ACC0611` names an unread
source, but arithmetic through a control bound to that source can miss `ACC0602`. For
example, a control named `Price` bound to field `Price` makes `=[Price]*2` resolve to
the control. With no field type to consult, the reader admits the expression as if
the field were not exact. Treat a field-bound control on an unread source as exact
for this check and test it with that pair of controls.

Other open source-record diagnostics:

- Give the exporter's `noFields` reason the specific text "The engine gave no
  fields", rather than the generic unread-source text.
- When `-FormsSources` succeeds, report that the record was written and how many
  queries the exporter could not read, without naming them in the export log.
- When a required Windows regional setting cannot be read, name the setting,
  not its value. The exporter already stops without guessing.

## Good first contributions

Small and self-contained. Worksheet changes can be proven with unit tests and a synthetic workbook
(`rfm_testkit::TwbxBuilder`, or a worksheet added to `crates/plan/tests/fixtures/lod_variants.twb`),
without a Microsoft Fabric workspace. For the function mappings, read first `crates/plan/README.md`
("Function mappings" and "The test pattern") and `docs/spikes/functions.md`. A mapping whose
behaviour has not been checked against Tableau lands with its semantics ending "Not verified
against Tableau.", as 74 of the function table's rows do today.

| Item | What to do | Blocks (workbooks / worksheets / alone) | Read first | Status |
|---|---|---|---|---|
| `dax:DATEADD (date-time)` | A DAX form of `DATEADD` on a date-time that keeps the time of day. The Spark form exists. | 2 / 8 / 4 | `crates/plan/src/functions.rs` (row `DATEADD (date-time)`), `crates/plan/src/dax.rs` (search `DATEADD (date-time)`), `crates/plan/tests/xengine/mod.rs` | open ([#1](https://github.com/chcaru/rayfin-migrate/issues/1)) |
| `spark:WINDOW STDEV` | A Spark form of `WINDOW_STDEV`. The DAX form exists. | 1 / 10 / 5 | `functions.rs` (row `TABLECALC WINDOW_STDEV`), `crates/plan/src/expr/table_calcs.rs`, `crates/plan/src/sql.rs` | open ([#2](https://github.com/chcaru/rayfin-migrate/issues/2)) |
| `dax:INT (text)` | A DAX form of `INT` of text. The Spark form exists and states the behaviour. | 2 / 6 / 3 | `functions.rs` (row `INT (text)`), `dax.rs` (search `INT (text)`), `crates/plan/tests/xengine/mod.rs` | open ([#3](https://github.com/chcaru/rayfin-migrate/issues/3)) |
| `VIS0401` reference line formulas | Plan reference lines whose formula is `stdev`, `quantiles` or `percentile` (today a chart that can be drawn is drawn without them and says so) and draw them. The offline census found five standard-deviation lines, three quantile lines and one percentile line across six workbooks. `VIS0401` also names nine box plots in six workbooks; they are not part of this row. | nine `referenceLine` omissions (`ASM0119`); no new blockers in the census | `crates/visual/src/refline.rs`, `packages/kit/src/grammar/reference.ts` | open ([#4](https://github.com/chcaru/rayfin-migrate/issues/4)) |
| `operator:- (datetime, datetime)`, `operator:- (datetime, date)` | Subtracting date-times. Tableau gives the difference in days as a real number, fraction included, and reads a date as midnight. The Hyper API can serve as a local oracle. | 2 / 2 / 1 and 1 / 2 / 1 | `crates/plan/src/expr/operators.rs` (the days-between arm), `sql.rs` and `dax.rs` (search `ScalarFunction::DaysBetween`), `crates/plan/README.md` ("Function mappings") | open ([#9](https://github.com/chcaru/rayfin-migrate/issues/9)) |
| `spark:CHAR` | A Spark form for `CHAR`. Spark's `chr` takes the code modulo 256, so it is right only for codes 1 to 255: a literal code in that range maps directly; any other needs a guard that refuses at run, or stays blocked. | 3 / 4 / 1 | `functions.rs` (row `CHAR`), `crates/plan/src/expr/calls.rs`, `sql.rs` | open ([#10](https://github.com/chcaru/rayfin-migrate/issues/10)) |
| `untypedNull` | A calculation that is a bare `NULL` takes the type the workbook declares for the field, instead of blocking. | 1 / 1 / 1 | `crates/plan/src/expr/mod.rs` (`settle`), `expr/types.rs`, and where the resolver records a field's declared type | open ([#11](https://github.com/chcaru/rayfin-migrate/issues/11)) |

## Constructs that block worksheets

In the census with maps off, 3,861 of 6,190 worksheets are planned without the data and 2,329
are blocked. A run with the data can refuse some of the planned worksheets when a key repeats
or text differs only in case. A worksheet can be blocked by several constructs.
**Alone** is the number of worksheets this construct is the only one to block:
what fixing it frees by itself. Paths are under `crates/plan/src/`; `crates/plan/src/blockers.rs`
describes each construct and names the place, and [blockers.md](user/blockers.md) explains them in
Tableau terms.

| # | Construct | What it is | Area | Workbooks | Worksheets | Alone | Where | Evidence a fix needs | Status |
|---|---|---|---|---|---|---|---|---|---|
| 1 | `multipleDatasources` | Data blending: a worksheet reads more than one data source. | model | 28 | 127 | 127 | `planner/worksheet.rs` | capture | open |
| 2 | `unstagedSource:tde` | An extract in the older `.tde` format, which its owner can upgrade by refreshing it in Tableau 10.5 or later. It stops planning before any other check, so "alone" is an upper bound. | model | 22 | 112 | 112 | `names.rs`, `planner/worksheet.rs` |  | not planned (the user upgrades the extract) |
| 3 | `measureNames` | Measure Names is used. | view | 99 | 347 | 89 | `expr/mod.rs` (field), `planner/result.rs` | capture | open |
| 4 | `layerCopies` | Several layers at one grain, where it is not established whether Tableau lists each mark once or once per layer. | view | 77 | 248 | 81 | `planner/grain.rs` | capture of worksheets with several layers at one grain | in progress: established listings and specific refusals take precedence; the bounded shared-row rule adds two different single axes at one grain when supported shelves, cards, and Names/Values permit it (see [evidence](evidence.md#layercopies)). Other shapes need a controlled workbook (see [Needs a Tableau site](#needs-a-tableau-site)) |
| 5 | `multipleTables` | Related logical tables outside the supported tree (relationship rules R2 and R2.11). Each relationship can use one or more equalities between matching types; a calculated key part must be non-text and on the many side. One pane without measures can group by many-side fields or literals when one physical-key relationship supplies only filters. A table calculation ordered by a related table's text still blocks. | model | 37 | 313 | 67 | `planner/worksheet.rs`, `planner/relationships.rs`, `planner/design.rs` | capture | open |
| 6 | `actionFilter` | A filter set by an action whose state is not read (a saved selection, an unknown or conflicting clearing option, a field built from several fields, a selected mark with a null). | filters | 22 | 89 | 65 | `planner/filters.rs` | scenario | open |
| 7 | `paneGrains` | The panes of one worksheet are at different grains. This includes a sort directly by a constant such as `AVG(0)` that only some panes draw. Constants written indirectly or through arithmetic and sorts through another calculation are not covered by this check. | view | 72 | 187 | 61 | `planner/grain.rs` | capture | open |
| 8 | `dynamicFixed` | A FIXED value that a context filter changes, in a form rule L5 does not cover. | model | 24 | 168 | 44 | `planner/lod.rs`, `expr/lod.rs` | scenario | open |
| 9 | `parameter:computedDimension` | A computed dimension over a parameter. One name for seven shapes; see [Computed dimensions, by shape](#computed-dimensions-by-shape). | parameters | 29 | 115 | 43 | `expr/params.rs` | capture; scenario | open |
| 10 | `noDatasource` | The worksheet uses no data source. | model | 21 | 35 | 35 | `planner/worksheet.rs` | capture | open |
| 11 | `parameter:lodPlacement` | An aggregate argument over a large-domain parameter is computed inside a FIXED window or another level-of-detail expression, or reads a level-of-detail value. | parameters | 13 | 51 | 32 | `expr/params.rs` | capture; scenario | open |
| 12 | `clock:rowExpressionInAggregate` | A row-level expression over TODAY() or NOW() inside an aggregate, where the query-time forms do not apply (a staged column cannot hold the clock, rule D5). | parameters | 19 | 86 | 31 | `expr/params.rs`, `planner/params.rs` | capture | open |
| 13 | `parameter:rowIterator` | An aggregate takes a row-level expression over a parameter with too many values for a column per value, and no query-time form covers the argument without a row iterator. | parameters | 13 | 67 | 29 | `expr/params.rs` | capture; scenario | open |
| 14 | `measureFilter` | A measure filter that lists members, or one on a running sum. | filters | 15 | 59 | 24 | `planner/filters.rs` | capture | open |
| 15 | `generated:TableCount` | The table's row count field, planned only as a measure the view counts. | model | 10 | 44 | 21 | `expr/mod.rs` (field) | capture | open |
| 16 | `lodInExpression:include` | An INCLUDE level-of-detail expression inside a larger expression. | model | 7 | 49 | 20 | `expr/lod.rs` | capture | open |
| 17 | `selectionFilter:<kind>` (topNSet, conditionSet, set, markGroup, group) | A set or group on the Filters shelf with no selection, other than a set listing members of one field. | filters | 12 | 72 | 18 | `planner/filters.rs` | capture | in progress: a set listing members of one field is planned as a member filter (28 worksheets in 3 workbooks gained, 11 captured, not yet gated); top-N sets (30 worksheets), condition sets (17), marks selected in a view (10), other sets (8) and groups (7) block by name, each until proven |
| 18 | `crossEngineComparison` | A comparison of a real sum, mean, deviation or variance between the query and the derive step; whether Tableau compares exactly or within a tolerance is not established. | unassigned | 6 | 28 | 17 | `planner/worksheet.rs` | controlled workbook | needs evidence; a design exists, not started |
| 19 | `tableCalcSort` | A sort changes the order a table calculation runs in. | view | 32 | 95 | 16 | `planner/table_calcs.rs` | capture | open |
| 20 | `showFullRange` | A field shows its full range ("Show missing values"), so Tableau adds rows with no data. | view | 25 | 61 | 16 | `planner/grain.rs` | capture | open |
| 21 | `unstagedSource:noMetadata` | A Hyper extract without metadata records. It stops planning before any other check, so "alone" is an upper bound. | model | 3 | 16 | 16 | `names.rs`, `planner/worksheet.rs` | the three staged, and a capture (taken) | in progress |
| 22 | `tableCalcTextOrder:calculation` | Ordering by text that is computed, not staged, so its collation is not known. | view | 16 | 34 | 15 | `planner/table_calcs.rs` | capture | open |
| 23 | `setMembership` | Set membership (in or out of a set) on a shelf. | model | 11 | 57 | 15 | `planner/grain.rs` | capture | open |
| 24 | `clock:computedDimension` | A row-level expression over TODAY() or NOW() as a dimension, where the query-time forms do not apply. | parameters | 13 | 75 | 12 | `expr/params.rs`, `planner/params.rs` | capture | open |
| 25 | `datasourceFilter` | A data source filter on an aggregate or a FIXED value, or a text range. | filters | 2 | 21 | 12 | `planner/filters.rs` | capture | open |

`parameter:fieldDefault` needs a query that computes the parameter's opening value from its field
when the app loads. The saved value is not a fallback for that query.

`parameter:lodPlacement` and `parameter:rowIterator` split `parameter:rowExpressionInAggregate`:
a row-level expression over a parameter inside an aggregate, where the parameter has too many
values for a column per value. The former needs level-of-detail placement. The latter needs an
iterator over the table's rows if no query-time rewrite covers it. The clock member is unchanged.

A weighted form would cover the `parameter:rowIterator` arguments over one numeric column, such
as a rounded product of the column and the parameter: the measure iterates the column's distinct
values and weights each by its row count (`SUMX(VALUES(column), f(value) * row count)`). In the
census of 2026-12-19 it would plan 3 worksheets, all in one workbook, and complete it; a fourth
worksheet has the form but is also blocked by a nested level of detail. A benchmark of the form
on the 10-million-row scale model is written and has not been run. The form waits for two
reasons. Its cost grows with the column's number of distinct values, which the plan cannot see.
And it would complete one workbook. The decision of [the parameters spike](spikes/parameters.md)
to build no general iterator still applies.

Where Measure Names names one layer but not another, Tableau can fill the named measure on the
unnamed layer's rows or leave it blank. The planner refuses as `measureNames` when it cannot
settle the fill: a plain field aggregate on dual axes without a flag that determines the fill, a named
constant beside a different flagged formula, or an axis-only aggregate that neither reads the
named measure nor repeats its constant formula.

Tableau runs a table calculation along a field in its explicit alphabetic sort order, including
a descending sort. The planner reads the sort but refuses as `tableCalcSort` rather than run
the calculation in collation order.

**The rest.** 119 more constructs block 273 worksheets alone between them; 74 of them block at
least one worksheet alone. The table after this paragraph keeps rows for constructs outside the
25 above. Other constructs (workbooks / worksheets / alone):
`memberFilterStage:FixedAndTopN` 5 / 18 / 11; `topNFilter:by` (a top-N filter in a form the planner
has no rule for) 5 / 9 / 2, now that a ranking that reads a parameter plans
([filters spike](spikes/filters.md#a-ranking-that-reads-a-parameter)); `stackedTableCalcs`
7 / 13 / 9; `multipleTables:lookupOfMixedLod` 4 / 8 / 8 and `multipleTables:joinRowValue` 3 / 4 / 4,
two forms across relationships that block by name ([blockers.md](user/blockers.md#multipleTables:lookupOfMixedLod));
`collation:accentInsensitive` 2 /
10 / 10 (see [Functions](#functions)). The census records no `booleanAcrossGrains` blocker (0 / 0 / 0).
`showEmpty` 4 / 6 / 2 is open: it is now refused
only where empty rows or columns are shown with discrete headers crossed (on both shelves, or
`a * b` on one). `spark:emit` 2 / 24 / 7 is in [Functions](#functions). `areaPadding` 1 / 1 / 0 is
new: an area chart whose padding is not planned and cannot be checked (a header on a shelf, two
continuous axes, a continuous dimension on the marks card, Measure Names, or panes at different
grains); beside a table calculation, a measure filter, a computed dimension or missing values
shown, the chart plans unpadded and refuses at run as `areaPaddingNeeded` where a series lacks a
point. Maps block widely but alone almost never: `generated:GeneratedLatitude` 82 / 201 / 0 and
`generated:GeneratedLongitude` 83 / 202 / 1 (see [The tool itself](#the-tool-itself)).
`parameter:fieldDefault` (a parameter that opens on a field's value): a field of one value for
the whole model opens on a query when the app loads ([parameters.md](spikes/parameters.md), "The
opening value"), including a FIXED with no dimension nested in another under MIN, MAX or ATTR.
This took the guard from 199 worksheets in 10 workbooks to 55 in 3. Every one of the 55 is a
field that reads a parameter, the clock or the viewer, which the guard keeps blocked (5 by it
alone).

| Construct | What it is | Area | Workbooks | Worksheets | Alone | Where | Evidence a fix needs | Status |
|---|---|---|---|---|---|---|---|---|
| `nestedLod` | Nested level-of-detail expressions, other than a FIXED directly inside a FIXED (rule L6) or inside a row expression of another body (rule L10). | model | 16 | 53 | 7 | `expr/lod.rs`, `sql.rs` | capture | open |
| `parameter:fieldDefault` | A parameter reads its opening value from a field when Tableau opens the workbook, and the saved value can differ. | parameters | 3 | 55 | 5 | `expr/params.rs` | capture; scenario | in progress |
| `tableCalcOrdering:discreteAggregate` | A table calculation runs along a dimension after a discrete aggregate on the same shelf, so Tableau orders the marks by the aggregate's headers first. | view | 4 | 4 | 3 | `planner/table_calcs.rs` | capture | open |
| `conditionFilter:<kind>` | A condition filter. | filters | 6 | 30 | 1 | `planner/filters.rs` | capture | in progress: a condition on its own field plans as a row filter at the filter's stage (one that reads a parameter or text only under `--experimental-conditions`, and one in a data source filter that reads a parameter never) ([filters spike](spikes/filters.md#a-condition-filter-rule-11)); census 27 gained, none lost (28 under the experiment); gated live in the saved state with both deviations; by default a condition that reads a parameter or text blocks by name (`:parameter`, `:text`) until a capture judges it (see the open list) |
| `topNFilter:alias` | A top-N filter is on a field with aliases, so a tie at the cut can depend on the order of the alias text that the model does not carry. | filters | 3 | 5 | 1 | `planner/filters.rs` (`top_n`) | capture | open |
| `domainCompletion` | A positional table calculation over dimensions that Tableau completes with empty rows. | view | 2 | 2 | 1 | `planner/table_calcs.rs` | capture | in progress: planned with a query-time check that the result holds every combination of the completed dimensions' members, refused at run otherwise (`domainCompletionNeeded`); blocks only over panes at different grains |
| `tableCalcTotalTuple` | A total (TOTAL, percent of total) that removes one column of a filter on several columns (an exclusion of marks) beside other filters; the query keeps the other filters only on values that occur with the cell's removed member, so the total misses rows. | view | 2 | 2 | 1 | `planner/result.rs`, `dax.rs` | capture (one captured worksheet fails G1 as planned before the refusal) | open: a form is measured on that worksheet (re-apply the other filters inside the total as ordinary filter arguments, except on grouping columns), equal to Tableau's totals; not yet built |
| `conditionFilter:text` | A condition filter whose condition reads text (text equal to a literal is a staged boolean column compared in Spark, binary; against a parameter it is `EXACT` in the query; both case-sensitive). Planned under `Experiments::conditions`; refused by default. | filters | 1 | 1 | 1 | `planner/conditions.rs` | capture: a worksheet whose only blocker this is, on a field whose values differ only by case, judged in a state where the condition keeps one of them | open: the one worksheet is captured and passes G1 under the experiment, but its text field holds no two values that differ only by case, so it does not judge how case is compared |
| `tableCalcTextOrder:alias` | A table calculation runs along an unsorted text field whose aliases could change the order of its members. | view | 1 | 1 | 0 | `planner/table_calcs.rs` | capture | open |
| `conditionFilter:parameter` | A condition filter whose condition reads a parameter. Planned under `Experiments::conditions` (`--experimental-conditions`) at the parameter's value in the state, recorded at the filter's site; refused by default. | filters | 1 | 6 | 0 | `planner/conditions.rs` | capture: a scenario that changes the parameter, on a worksheet whose only blocker this is (none in the census: every candidate is also blocked by generated geometry or a computed dimension, and the nearest has no capture) | open |

If the alias list does not itself rule out the order, a worksheet can still be held at run as
`aliasOrderNeeded`. An unaliased member in the data could sort between a stored value and its
alias, so the query cannot use the stored order without checking.

### Computed dimensions, by shape

`parameter:computedDimension` (row 9) is one name for seven messages, each a separate item.
Sites are the computed dimensions that block; alone counts the sites on worksheets that this
construct alone blocks. Counted on the census of 2026-12-20, by the blocker's message.

| Shape | What it is | Sites | Workbooks | Alone | Next step | Area |
|---|---|---:|---:|---:|---|---|
| A | More than 16 values together: a column per value is refused and the dimension is not precomputed. | 21 | 6 | 11 | 21 sites left: a value grouped on a shelf, or a filter on a value holding a FIXED of a parameter. | parameters |
| B | A true-or-false dimension that can be null: where Tableau places the null group in the sort and in the key is not established. | 85 | 22 | 29 | One capture of such a dimension with a null group, with the parameter moved once. | parameters |
| C | An open set (a free-entry parameter, or one read from a field): no column per value can exist. | 11 | 1 | 9 | 11 left. | parameters |
| D | Panes at different grains. | 10 | 5 | 5 | With `paneGrains`. | view |
| E | Inside a table calculation. | 8 | 4 | 2 | With table calculations. | view |
| F | A level-of-detail value on the worksheet. | 6 | 3 | 3 | With level-of-detail placement. | model |
| G | Reads a level-of-detail value, an aggregate or a window. | 4 | 4 | 1 | With level-of-detail placement. | model |

## Functions

**Functions and operators that block by their own name**, ranked by alone (census, area
`functions`). The counts are from that census. Paths are under `crates/plan/src/`; a mapping
has a row in `functions.rs` and usually a rule in `expr/calls.rs`
(`crates/plan/README.md`, "Function mappings").

| # | Construct | What it is | Workbooks | Worksheets | Alone | Where | Evidence a fix needs | Status |
|---|---|---|---|---|---|---|---|---|
| 1 | `function:STR(real)` | `STR` of a real that is neither rounded, whole by its form, nor a column whose staged statistics show at most four decimal places: Tableau writes the shortest decimal of the double, which neither engine writes for every double. `STR(constant date)`, `STR(computed date)`, `STR(datetime)`, `STR(a real rounded to 0 or 1 digits)` and `STR(date, locale)` are its siblings (one worksheet each, or none). `function:STR(date, live)` and `function:STR(real, live)` name a date column or a real on a data source Tableau does not read from a Hyper file. The same source restriction is named by `function:DATEPARSE(live)`, `function:INT(text, live)`, `function:FLOAT(text, live)`, `function:DATENAME(live)`, `function:PERCENTILE(live)`, `function:REGEXP_MATCH(live)`, `function:REGEXP_EXTRACT(live)`, `function:REGEXP_EXTRACT_NTH(live)` and `function:REGEXP_REPLACE(live)`. | 5 | 17 | 13 | `functions.rs`, `expr/calls.rs` | capture | needs evidence |
| 2 | `collation:accentInsensitive` | A text column whose collation counts letters that differ only in accents as one value; neither engine can match it without knowing the data. | 2 | 10 | 10 | `planner/collation.rs` | capture; scale | open |
| 3 | `spark:emit` | The Spark emitter refused a design, without a more specific name. A defect that produced many of these is fixed (a sort measure with a parameter condition was rewritten twice); start on the rest by giving them a name. | 2 | 24 | 7 | `functions.rs`, `sql.rs` | capture | open |
| 4 | `function:DATE` | `DATE` of text or a number (it parses text in the workbook's locale). | 6 | 12 | 6 | `functions.rs`, `expr/calls.rs` | capture | open |
| 5 | `operator:+ (date, real)` | A date plus a real number (fractional days). | 3 | 8 | 5 | `expr/operators.rs` | capture | needs evidence |
| 6 | `function:LEFT` | `LEFT` with a real number as its length; the mapping covers a whole-number length, and what Tableau does with a fraction is not established. | 2 | 7 | 5 | `functions.rs`, `expr/calls.rs` | capture | needs evidence |
| 7 | `spark:WINDOW STDEV` | `WINDOW_STDEV` has no Spark form (a good first contribution). | 1 | 10 | 5 | `functions.rs`, `sql.rs` | capture | open |
| 8 | `dax:DATEADD (date-time)` | `DATEADD` on a date-time has no DAX form (a good first contribution). | 2 | 8 | 4 | `dax.rs` | capture | open |
| 9 | `dax:emit` | The DAX emitter refused a query, without a more specific name (in the census mostly a computed column it cannot write, such as `DATEADD` on a date-time or `SPLIT`). Start by giving it one. | 15 | 44 | 3 | `functions.rs`, `dax.rs` | capture | open |
| 10 | `dax:INT (text)` | `INT` of text has no DAX form (a good first contribution). | 2 | 6 | 3 | `dax.rs` | capture | open |
| 11 | `function:LAST` | `LAST()` reached outside the table-calculation stage (in a calculation the stage did not take), so it is refused by its own name: "LAST is a table calculation". | 2 | 4 | 2 | `expr/calls.rs` (the table-calculation check in `call`), `expr/table_calcs.rs` | capture | open |
| 12 | `function:PREVIOUS_VALUE` | `PREVIOUS_VALUE`, a table calculation that reads its own previous result. | 2 | 3 | 2 | `expr/table_calcs.rs` | capture | partial: `PREVIOUS_VALUE(e) + f` planned (running form); alone, fill-forward and text refused |
| 13 | `datePart:FiscalYearPerField` | A field whose fiscal year start differs from its data source's, used in a calculation. Narrowed to a date part whose date argument is that field: a date part of an expression of it, or of another field, reads the data source's start (stated from the documentation). | 1 | 5 | 2 | `expr/types.rs`, `expr/calls.rs`, `functions.rs` | capture | narrowed (no worksheet plans from it alone); not judged |
| 14 | `literal:date` | A date literal with no exact, locale-independent reading. | 1 | 4 | 3 | `literal.rs` | capture | open |
| 15 | `operator:%` | `%` between an integer and a real number. | 4 | 5 | 1 | `expr/operators.rs` | capture | needs evidence |

Twelve more constructs of this area each block one worksheet alone: `dax:AGG MIN (text)`,
`function:FIRST`, `spark:CHAR`, `operator:- (datetime, date)`, `operator:- (datetime, datetime)`,
`dax:AGG SUM (date)`, `function:ISDATE`, `datePart:WeekStartUndecided`, `function:WINDOW_AVG`,
`function:STR(constant date)`, `function:STR(computed date)` and `untypedNull`.

`function:MAKEDATETIME` no longer blocks a worksheet (0 / 0 / 0): its ten census worksheets
plan by the [shelf form](spikes/functions.md#makedatetime-on-a-shelf). Five pass G1 (the
hour); five are refused at query time by the full-range guard, which is that guard's open
item. Minute and second wait for a capture. The full value stays unmapped.

**Functions not lowered by a rule** (census table of the same name: 34 functions; the 15 called by
the most workbooks). Most are table calculations. A table calculation is not missing: the
table-calculation stage lowers it, and when it cannot, the worksheet is blocked by a construct
named for the reason (`tableCalcSort`, `domainCompletion`, `tableCalcTextOrder:calculation` above),
which is where the work is. "Blocks by its own name" is the construct `function:<NAME>`, where the
census has one; an empty cell means it has none.

| Function | Kind | Workbooks calling it | Calls | Blocks by its own name (workbooks / worksheets / alone) | Status |
|---|---|---|---|---|---|
| `INDEX` | table calculation | 85 | 186 | | open |
| `WINDOW_MAX` | table calculation | 54 | 298 | 3 / 5 / 0 | open |
| `LOOKUP` | table calculation | 48 | 364 | | open |
| `TOTAL` | table calculation | 40 | 109 | | open |
| `RANK` | table calculation | 33 | 93 | 1 / 2 / 0 | open |
| `WINDOW_MIN` | table calculation | 31 | 181 | 1 / 2 / 0 | open |
| `MAKEPOINT` | residual (spatial: drawn with a map component) | 25 | 235 | 15 / 44 / 0 | open |
| `RANK_UNIQUE` | table calculation | 23 | 61 | | open |
| `RUNNING_SUM` | table calculation | 22 | 83 | | open |
| `LAST` | table calculation | 21 | 74 | 2 / 4 / 2 | open |
| `WINDOW_SUM` | table calculation | 21 | 72 | 1 / 6 / 0 | open |
| `SIZE` | table calculation | 16 | 40 | | open |
| `WINDOW_AVG` | table calculation | 15 | 47 | 1 / 1 / 1 | open |
| `FIRST` | table calculation | 11 | 38 | 2 / 4 / 1 | open |
| `PREVIOUS_VALUE` | table calculation | 11 | 21 | 2 / 3 / 2 | partial: `PREVIOUS_VALUE(e) + f` planned (running form); alone, fill-forward and text refused |

The other 19, each in at most 7 workbooks: `MAKELINE`, `RANDOM`, `RANK_DENSE`, `WINDOW_COUNT`,
`USERNAME`, `RUNNING_AVG`, `WINDOW_STDEV`, `DISTANCE`, `BUFFER`, `MAKEDATETIME`, `WINDOW_MEDIAN`,
`NULLIF`, `RANK_PERCENTILE`, `WINDOW_PERCENTILE`, `TIME`, `FULLNAME`, `HEXBINX`, `HEXBINY`,
`ISDATE`. The kinds are defined in `crates/plan/src/expr/calls.rs` (`Support`): a residual is not
reproduced by design (user functions: use the semantic model's row-level security; spatial
functions: draw with a map component); ordinary calls to `ISDATE` and `MAKEDATETIME` remain in
`UNMAPPED`. The [discrete shelf form](spikes/functions.md#makedatetime-on-a-shelf) is handled
outside the function rules.

## Drawing and layout

In the end-to-end run of the 8 samples on this tree (against the same Tableau captures as the
previous run), the strict visual comparison (gate G4c) could compare 7 of them.
It compares the app's picture with Tableau's, check by check, from a stored capture ("fixture") and
from the deployed app ("live"). On the fixture it finds 187 failing checks, on the live app 176,
in 6 samples (`window` passes it). The comparisons are in
`crates/validate/src/gates/evidence/`; the drawing is in the component library,
`packages/kit/src/`.

| Check | What differs from Tableau (differences by kind, fixture) | Failing checks, fixture / live | Samples, fixture / live | Where | Status |
|---|---|---|---|---|---|
| `guideColours` | The colour of guides: gridlines, zero lines, dividers, reference lines and bands, axis rules and ticks (guideColour 78). | 44 / 41 | 5 / 4 | `grammar/compile.ts`; `evidence/colour.rs` | open |
| `control` | Filter and parameter controls: readouts 19, mode 17, search box 12, value 11, title 6, members 1. | 41 / 41 | 1 / 1 | `controls.tsx`; `evidence/control.rs` | open |
| `markColours` | The colour of marks (markColour 57). | 26 / 19 | 5 / 4 | `grammar/compile.ts`, `grammar/scales.ts`; `evidence/colour.rs` | open |
| `axes` | Headers 18, ticks 12, axis length 9, field labels 8, number of axes 7, axis titles 6, map scale 2. | 30 / 26 | 6 / 5 | `grammar/compile.ts`; `evidence/axes.rs` | open |
| `legend` | Size, shape and continuous colour legends are drawn. Ramp labels 19, visibility 4, swatch colour 3, entries 1. | 17 / 18 | 3 / 3 | `grammar/legends.tsx`; `evidence/legend.rs` | open |
| `text` | Visibility 7, wrapping 5, font weight 4, font family 4, content 2. | 15 / 18 | 3 / 3 | `text.tsx`, `fonts.ts`; `evidence/text.rs` | open |
| `markGeometry` | Mark thickness 7, line width 4, the weight of text strokes 2, markers 1. | 10 / 9 | 4 / 4 | `grammar/compile.ts`; `evidence/geometry.rs` | open |
| `tooltips` | Tooltip content (tooltip 27). On the samples 565 of 592 compared tooltips agree. | 4 / 4 | 3 / 3 | `grammar/tooltip.tsx`; `evidence/tooltip.rs` | open |

**Dashboard zones** (gate G4b, the layout gate): 19 failing checks on the fixture, 33 on the live
app. On the fixture: 13 placeholders in 4 samples where Tableau draws content (other unsupported
content 5, an image 4, a colour or size legend 4; the filter control placeholders, 27 before the
merge of 2026-12-16, are closed); 3 zones whose size differs from Tableau's (2 samples); 1 legend whose entries
differ from its scale's values; 1 header that Tableau shows and the chart does not label; 1 render
warning from the chart library (a field read as a number in one place and a date in another). The
live app adds 10 queries that failed and 5 console errors
(3 samples), and does not report the header.
Where: `packages/kit/src/layout.tsx`, `crates/layout`, `crates/assemble`.

**Other differences**, seen on the samples, on public workbooks or when apps were finished by hand.
Counts are given where they were measured; the differences seen by hand predate the merge of
2026-12-15 and some may be fixed, so check a current run first.

| What differs from Tableau | Where | Status |
|---|---|---|
| A tooltip line that holds only Tableau's placeholder for an empty run is shown as text. | `grammar/tooltip.tsx` | open |
| Tabs in a tooltip are shown as aligned columns by Tableau. | `grammar/tooltip.tsx` | open |
| Formats: a window calculation takes its measure's format; prior-period fields and years are formatted differently. | `crates/visual`, `grammar/tooltip.tsx` | open |
| A shape mark's outline, and the diameter of a sized circle ([Needs a Tableau site](#needs-a-tableau-site)). | `grammar/compile.ts` | needs evidence |
| One-pixel rules are antialiased over two rows; plot-frame rules and header dividers are drawn differently. | `grammar/compile.ts` | open |
| A continuous field inside discrete panes: marks share one scale. | `grammar/compile.ts` | open |
| Across a continuous axis the written width of a bar or Gantt tick is not drawn. The app reports the omitted size for a tick, but not for a bar. | `crates/assemble/src/chart.rs`, `grammar/compile.ts` | open |
| A horizontal bar chart gives its axis (32 px) and its row field label (no row) less height than Tableau (57 px and 29 px), so its rows and bars are too thick. Measured in four charts in one workbook. | `grammar/Chart.tsx`, `grammar/compile.ts` | open |
| A Gantt mark with a size field has no thickness in a faceted chart where nothing crosses its value axis and neither that axis nor grid lines are drawn. | `grammar/compile.ts` | open |
| Marks beyond a range that contains or touches zero, is one-sided, has equal or reversed bounds, or is on a log or date axis are not clipped, nor are marks beyond a negative range in a chart where a split bar or area has stacking switched off, unless the pane's other axis clips them. In a faceted chart they count toward its measured width, so the panes can shrink to 20 px. | `grammar/compile.ts`, `grammar/Chart.tsx` | open |
| Keyboard focus can open the tooltip of a mark that a fixed range clips away, outside its chart. | `grammar/tooltip.tsx` | open |
| A mark wholly outside a clipped pane counts as drawn. Counting it as hidden needs to know whether Tableau counts it. | `seen.ts` | open |
| A label drawn as several runs is reported as seen when one of its runs lies wholly outside its pane, although every run a viewer can see is covered. | `packages/kit/src/probe.ts` | open |
| G3 selects a mark with a click, at a point it looks for on a grid over the mark's whole box. A bar cut by a fixed range can show a part that no line of the grid meets: less than about 6 % of its length when it is cut at one end, less than about 12 % when it is cut at both. G3 then says that the mark is covered. | `crates/validate/src/gates/g3.rs` | open |
| G4a does not check the extent of a total's marks: a total's bar or cell of no thickness or no length counts as drawn. | `crates/validate/src/gates/g4/totals.rs` | open |
| Nested discrete headers draw combinations of members that have no rows for a line or an area over them, and for a chart with an independent axis per cell on the other shelf. Every other mark nests by the pairs the data holds (316 worksheets in 107 census workbooks took a form that could draw the empty combinations). | `grammar/compile.ts` | open |
| Tableau's `hnaxis='false'` keeps the innermost column level above a plot with a value axis on rows. The app input does not carry this setting. | `crates/assemble`, `grammar/compile.ts` | open |
| A column band's labels are neither turned nor cut, so names wider than their cell run into each other. | `grammar/compile.ts` (`headerBandUnit`) | open |
| A text table wider than its zone has no sideways scrolling. Its rightmost columns are cut at the zone's edge if its rows scroll and otherwise run past it, where Tableau lets the viewer scroll; G4a names measured panes outside the zone. | `scrollWindow.tsx`, `grammar/Chart.tsx` | open |
| A percent of total without a format of its own carries its field's format in the app input. The axis uses that format where Tableau shows percent. | `crates/visual` (`column_format`) | open |
| A header band's field label, or the strip kept for one, counts as a pane in `plots`. The reported rectangle used by the mark-colour comparison is then too tall, and with a row field label also too wide: it takes in the row header bands. G4a's check of a chart outside its zone reads the same rectangle: no verdict with panes changes by it, and a table without rows is judged by its row headers. | `evidence.ts`, `crates/validate/src/gates/g4/fidelity.rs` | open |
| On a worksheet's own tab Tableau can keep the sheet at its own size and wrap the title to that width. The app fills the tab (except for columns of one discrete field at Tableau's Standard fit), so the title stays on one row. Measured on 16 titles in 6 workbooks: 2 to 4 rows in Tableau, one in the app. | `crates/assemble/src/lib.rs` (`standard_columns`), `grammar/Chart.tsx` | open |
| On a landed app with kept hand edits, G4a's check of a chart outside its zone measures against the planned zone, not against a zone a person moved or widened. | `crates/run/src/landed.rs` | open |
| The ends of an automatic axis range differ, except on charts drawn only with unsized circles. | `grammar/compile.ts` | open |
| Text in a text box wraps at other points than Tableau's, in both directions (a line on one row in Tableau takes two in the app; a line on three takes two). One sample fails `wrap` on 2 text zones. The faces the workbook names are drawn in the stand-in font; a width-compatible fallback font, and the box's inner width (padding, border) measured against the evidence, would help. | `fonts.ts`, `text.tsx` | open |
| A field reference split across runs of different style is still painted raw in a title or text object, and with a filter input there is no finding. | `crates/assemble/src/zones.rs` (`merged`) | open |
| A title does not show a date part's name in the control's own format. | `crates/assemble/src/lib.rs` (`filter_text`) | open |
| A legend title loses its reference with no finding. | `crates/assemble/src/lib.rs` | open |
| The member ticked last stands last in the title; every member ticked by hand is not "All". | `packages/kit/src/controls.tsx` | open |
| A tooltip with every line lost draws an empty white box. | `packages/kit/src/grammar/tooltip.tsx` | open |
| A date filter that keeps every member prints "All" without a control and nothing with one. | `crates/assemble/src/lib.rs` (`filter_text`) | open |
| A title leaves out its field when an action filters it in an input of its own, also where the app leaves that action out; with one such input it could follow it (2 titles in 2 census workbooks, 3 with maps on). | `crates/assemble/src/lib.rs` (`filter_text`) | open |
| Card worksheets with several text styles; decorative glyph marks; a trend with a prior period. | `ValueCard.tsx`, `grammar/compile.ts` | open |
| The model keeps date-times on a 1/300 s grid. An exact use is held at run as `timeOffGrid` where rounding could change a value, a group or a filter. A date-time truncated in staging is not held by this rule. | `crates/plan/src/planner/time_grid.rs`, `crates/fabric` (staging notebook) | open |
| Axis rulers: Tableau draws them inside the pane, the app in the axis box a few pixels outside. So a guide-colour check that used to pass on grid lines Tableau does not draw now fails, on three timelines of one sample. | `grammar/compile.ts` | open |
| Main mark colours are missing from the app's recorded palettes on five worksheets in one Tableau workbook. The appearance check flags missing mark colours on one; the recorded palettes suggest the same fault on the other four, for which the check gave no verdict. | `grammar/compile.ts`, `grammar/scales.ts` | open |
| An underlined mark label is drawn without the underline. The app reports the missing decoration. | `crates/assemble`, `grammar/compile.ts` | open |
| Labels that appear when a mark is selected or highlighted. These labels stay hidden in the app. | `crates/visual`, `grammar/compile.ts` | open |
| On a circle chart whose number axis does not include zero, the app put all the circles at one place outside the chart, so nothing shows, and G4a passes it. Seen on one worksheet; the cause is not known. | Not located | open |
| Where stacked panes have axis titles longer than the panes are tall, each title is drawn on one line and takes the height, so the panes shrink to 20 px and the chart can run past the bottom of its zone, where Tableau wraps or cuts the title. G4a's check of a chart outside its zone looks at the left and right edges only. Seen on one worksheet: 20 px against Tableau's 61, and the last pane is cut off. | `grammar/compile.ts`, `grammar/Chart.tsx` | open |
| A uniformly styled mark label with more than one visible line does not honour Tableau's line alignment. The app reports this limit. | `crates/assemble`, `grammar/compile.ts` | open |
| A point label whose side is automatic sits above the mark in dark grey on a scatter plot. Tableau places it below in black where there is room, or to the side or above. On a view of weekday dots Tableau puts them to the right in the mark's colour. | `grammar/compile.ts` | open |
| The app uses its own place for circle and shape labels whose side is automatic, without reporting it. At the edge of a fixed range such a label can be cut. | `grammar/compile.ts` | open |
| A circle or shape label set above or below its mark is reported (`VIS0704`), except where the worksheet uses generated map coordinates, and keeps the app's own place. A side set with it is left out too. | `crates/visual`, `grammar/compile.ts` | open |
| A circle or shape label can run past its pane when it is wider than the pane, when it stands on its mark, and at the top or bottom of the pane. | `grammar/compile.ts` | open |
| The distance from a circle or shape to a label at its side uses one mark size for the whole card. Where a field or the width of the column sets the size, the label can start on a large mark. The 300-workbook census draws 10 such cards on 8 worksheets. | `grammar/compile.ts` | open |
| The app draws a circle or shape at its own size where neither a field nor the width of the column sets it, and a circle in place of a custom image (`ASM0110`). A label set on such a mark can hide it. The 300-workbook census draws 182 such cards with a visible mark, a number or date axis and a label on the mark, on 147 worksheets in 50 workbooks. | `crates/visual`, `grammar/compile.ts` | open |
| A worksheet not drawn as a map that uses a Gantt layer with no continuous field on rows or columns shows a `shelves` placeholder. The chart grammar needs a continuous field to place the bars. The 300-workbook census has 13 such worksheets in 5 workbooks. | `crates/assemble/src/chart.rs`, `grammar/compile.ts` | open |
| A picture check on captured rows also draws a worksheet without a data query, and those rows can hold each mark once for each marks card. Stacked bars then add the copies: each bar is two or more times as long and the number axis runs too far, so a label beside a bar can lie on it. Seen on three worksheets of one workbook. Of 61 public workbooks, 16 to 19 have such repeated rows under bars or areas, on about 60 worksheets, by which fields are taken to tell two marks apart; how many of those are drawn wrong was not counted. | `crates/assemble` (`fixture.rs`), `grammar/compile.ts` | open |
| On a worksheet without a data query, a chart can name a member that Measure Values does not have, and a picture check on captured rows then draws no chart. Seen on 4 worksheets in 2 workbooks; the cause is not known. | Not located | open |
| A map leaves out the side, above or below that the author set for a circle or shape label. Only above or below on the author's own coordinates is reported (`VIS0704`). With experimental maps, 10 worksheets of the 300-workbook census set such a label on, to the left or to the right of its mark, all on generated coordinates. | `crates/visual` (`layers.rs`), `crates/assemble` (`chart.rs`) | open |
| When the same field is on both axes, one can lose its fixed range, so its marks stand at other places across or up the pane. | `grammar/compile.ts` | open |
| A layer of stacked text that shares its position scale can lose its origin when Include zero is off. | `grammar/compile.ts` | open |
| On a bar chart with stacking off and labels shown, a quantitative parameter as the only non-measure on Detail can leave the chart without `stack: off`. The kit still counts the parameter as splitting marks, and the labels can move from the ends of the bars to the middle. No such case in the 300-workbook maps-off census. | `crates/assemble/src/chart.rs` (`stack`), `packages/kit/src/grammar/compile.ts` | open |
| A quantitative date parameter on Colour now gives a `scheme` placeholder: continuous colour accepts numbers, not dates. The app had drawn one discrete swatch. No such case in the 300-workbook maps-off census; reproduced on an altered workbook. | `crates/assemble/src/chart.rs` (continuous colour) | open |
| Colour by several fields with a quantitative parameter among them now gives a `colorCombination` placeholder. The app draws combinations of discrete fields, not combinations with a continuous one. No such case in the 300-workbook maps-off census; reproduced on an altered workbook. | `crates/assemble/src/chart.rs` (colour combinations) | open |
| A quantitative parameter on Size can now give a `layout` placeholder on a view with no axis that needs a treemap, packed bubbles or word cloud. No such case in the 300-workbook maps-off census; reproduced on altered workbooks. | `crates/assemble/src/chart.rs` (`check_layout`) | open |
| A line draws nothing when the same discrete field is on Path and Detail. One view has 209 fixture rows, split into paths of one point each. | `grammar/compile.ts` | open |
| The app does not draw six custom shapes shown by Tableau. A capture can record the images for comparison. | `crates/visual`, `grammar/compile.ts` | open |
| A map draws a circle for a fully transparent custom shape whose name starts with `:`, because it takes such a name for one of Tableau's own shapes. A chart paints nothing for it. No map drawn from the 300-workbook census has one. | `crates/assemble/src/map.rs` (`shapes`) | open |
| The drawing check leaves out every hidden mark of a grand total, also one the workbook itself makes transparent, by its opacity or by a fully transparent custom shape, and so reports the total as missing. No worksheet of the 300-workbook census has totals and such a shape. | `crates/validate/src/gates/g4/totals.rs` | open |
| Where a capture lists a fully transparent custom shape image, the zone's mark colours and geometry are not judged, also where the app paints nothing for it, as Tableau does. The capture keeps the image's hash and not whether it has a visible pixel. | `crates/validate/src/gates/g4/fidelity.rs` (`custom_shapes`) | open |
| A colour, shape or size scale whose members Tableau orders by a computed sort (alphabetic, by a field, either direction) lists them in the order of the data (`ASM0105`; 66 notes in 38 census workbooks). Headers follow the sort. | `grammar/compile.ts`, `crates/assemble` (`chart.rs`) | open |
| A header of a view at several levels of detail, sorted by an average, a ratio, a distinct count, a calculation with its own aggregate (even a sum) or a measure its query does not return, keeps the order of the query's rows (`ASM0117`, `orderValue:paneGrains`). Census, planned without the data and without maps: 14 worksheets, 9 by a measure the app does not combine (one average, two distinct counts, two ratios, two calculated sums and two calculations that choose a measure by a parameter) and 5 by one the query does not return. On five of the 9 the rows would give the value. On one, a bar can stand beside another member's name. At one level of detail, one worksheet sorted by a measure its query computes but does not return has the app's note and no `orderValue` warning. | `crates/assemble/src/chart.rs`, `crates/plan/src/planner/order_values.rs` | open |
| A worksheet planned across several related tables can lose the planner's `orderValue` warning. The app's note is unaffected. | `crates/plan/src/planner/relationships.rs` | open |
| An extra tick label at an axis's lowest end, where Tableau drops it: Tableau leaves out a tick label that falls on the pane's edge (zero within about 2 px of the bottom), and keeps one that falls inside (10 px above the edge on another chart of the same page). One sample fails `axisTicks` on it (1 axis). | `grammar/compile.ts` | open |
| Sized squares in a cell of headers that hold one mark each are drawn centred at their size, as Tableau draws a calendar (2 worksheets of one census workbook). Whether Tableau fills the cell instead when the level of detail goes beyond the headers and a cell holds several marks (a treemap per cell) is not established: no captured worksheet has that shape. | `crates/assemble/src/chart.rs` (`check_layout`) | needs evidence |
| Marks with no axis, unsized and several to a pane, are drawn on top of each other at the pane's centre, as Tableau also stacks them, except where Tableau spreads them. Census (captured worksheets with more than one mark in a pane): squares 37 worksheets in 16 workbooks, 3 captured with several (3 worksheets in 2 workbooks, 41, 27 and 4 marks to a pane); circles 24 in 16, 1 (46 marks to a pane); text 423 in 102, 8; shapes 259 in 60, 5. Each needs Tableau's screenshot before a rule. | `grammar/compile.ts` | needs evidence |
| An automatic mark in a view with no axis and a measure on Colour but none on Size is planned as text. Tableau draws squares when a measure is on Size (14 of 14 captured worksheets); with Colour alone it is not established. | `crates/visual/src/infer.rs` | needs evidence |
| A dual axis whose layers label with different number formats: each layer formats its own field (pinned by a test). 73 worksheets in 38 census workbooks have the shape, 29 in 18 captured; the evidence holds no label texts, so no capture judges it. | `grammar/compile.ts`; the evidence reader | needs evidence |
| Maps (behind `--experimental-maps`), the teaching sheet's line of stops: the app draws 28,270 rows where Tableau reports "10000, the first rows within the mark budget"; and the probe reports the point on Detail as geometry where Tableau lists it on detail. | `crates/assemble/src/map.rs`, `packages/kit/src/probe.ts` | open |
| An axis whose field is in Tableau's automatic percent format is labelled as plain numbers (`0.0` to `1.0`) where Tableau shows percent (`0%` to `100%`). Census: at most 81 worksheets in 23 workbooks; captured: 8 axes in 2 workbooks. The labels for a step below 1% and for values above 1,000% are assumed, not seen. | `format.ts`, `grammar/compile.ts` | in progress: labelled in percent by the kit |
| A member whose stored colour key differs from it only by case takes a palette colour; Tableau draws the stored colour (1 member on 1 captured worksheet). Census: 2 scales (7 members) in 1 workbook, counting only scales whose members the app input lists; 3 more scales in 3 workbooks list both spellings as members and are left as they are. The kit's fallback folds case by the Unicode default mapping, which is not shown to be Tableau's collation. | `grammar/scales.ts` | in progress: matched without regard to case when the exact key misses |
| Legend swatches are solid where the marks they stand for are drawn below full opacity; Tableau draws them at the marks' opacity. Census: 111 worksheets in 48 workbooks. Layers of one scale at different opacities, and colour ramps, have no evidence and stay solid. | `grammar/legends.tsx`, `packages/assembler` | in progress: drawn at the marks' shared opacity, over white |
| Headers of an aliased field in data-source order follow the members; Tableau orders some of them by the alias text. Ruled: a raw text column read through the older Excel connector (alone or inside a federated source) is ordered by its aliases; a calculated field, and a column read through a newer connector (the newer Excel connector, text files, extracts, JSON), keeps the members' order. The rule reaches 13 worksheets in 6 workbooks, 5 of them in 3 captured workbooks. Census: 152 worksheets in 65 workbooks have an aliased field in data-source order, 62 where the two orders differ. Of the 7 judged cases, 6 decide: 2 follow the aliases, both on the older connector, and 4 follow the members, all on a newer connector or a calculation; the rule agrees with all 6. The seventh, a numeric bin, orders the same either way. No capture shows a calculated field on the older connector, nor a raw column on the newer one; the rule keeps the members' order for both. | `grammar/order.ts`, `crates/assemble` | done for the older connector; the two untested cases need evidence |
| A colour legend lists its entries in the reverse of Tableau's order (1 legend in 1 captured workbook); the cause is not known. | `grammar/legends.tsx`, `crates/visual` | open |

**Charts placed by a layout the library does not compute.** Marks with no axis, sized by a measure
and with a level of detail beyond the headers are placed by Tableau's own layout. The library has
none, so it would draw every mark at the pane's centre; the app refuses these sheets as `layout`
placeholders instead. Census (worksheets drawn, workbooks, captured, captured
with more than one mark in a pane), in the order to build:

| Layout | Worksheets | Workbooks | Captured | Several marks to a pane | Evidence to gather first | Status |
|---|---|---|---|---|---|---|
| Treemap (squares; Tableau's automatic mark in such a view is a square) | 31 | 15 | 22 | 19 | Each cell's rectangle and their order from the captures; a treemap of one fills the pane (a census workbook's KPI tiles). | open |
| Packed bubbles (circles) | 19 | 11 | 10 | 10 | Whether positions can be matched at all, or only sizes and membership. | open |
| Word cloud (text) | 4 | 1 | 4 | 4 | Whether positions can be matched, or only each word's size. | open |

**Seen side by side with Tableau's screenshots** (on the samples; not yet counted by a check).

| What differs from Tableau | What would settle it | Where | Status |
|---|---|---|---|
| Panes under a column header whose field label is shown: Tableau's band is 20, 24 or 40 px (8 public zones; three of the 40 px ones wrap their labels onto two or three lines), and the library keeps the labels just above the panes with the field label above them. Under a hidden field label the band is 20 px and the shared axis on one sample is 123 px against Tableau's 122 (110 before). | The band's height with the field label shown, by label wrapping and the field label's own size, read from the header bands' rectangles in evidence set 9 on more zones. | `grammar/compile.ts` (`facetChannel`) | needs evidence |
| A vertical axis labels `0K` at its bottom end where Tableau leaves it out (one sample's shared axis). | See [Needs a Tableau site](#needs-a-tableau-site): an end label left out when it would crowd the next. | `grammar/compile.ts` | needs evidence |
| Weekday dots have a median diameter of 3.9 to 4.1 px in the app and 6.0 px in Tableau. Their ink fills 120 pixels in the app and 415 in Tableau. | Compare equivalent circles at more than one mark size setting. | `grammar/compile.ts` | needs evidence |
| A title has a 14 px band in one comparison, and the app's title probe reports no text. | Check the probe's title bounds and text against the rendered title. | `packages/kit/src/probe.ts` | open |
| Heat-map cells draw their horizontal borders in one pixel row. At a column width of 80.5 px, alternate vertical borders still blend across two columns. | Compare the border pixels at whole and fractional column widths. | `grammar/compile.ts` | open |

## Controls, actions and interaction

| Item | What it is | Measured | Where | Evidence a fix needs | Status |
|---|---|---|---|---|---|
| Follow the other parameter-driven zones | The app follows zones that take turns in one place, and panels that float on the dashboard and open over it. It does not follow a panel inside a container that opens where nothing else takes its place, zones that move others, a list of more than 100 values, a panel that the viewer could not set again, or zones that fail another part of the rule ([limits](user/limits.md), item 8). | | `crates/assemble`, `packages/kit` | Captures that show how the page and its requests change when a zone that moves others opens or closes. | open |
| A refused filter action is not always seen when the app asks whether a click can set a parameter | A click on a chart applies all its actions or none. The app follows a parameter by a click only when it finds none of the chart's actions refused. One refusal of a filter action escapes it: it asks before it has made every chart that opens closed and every filter control's list of values, and an action that filters one of those can still be refused. If nothing else on that dashboard sets the parameter, the dashboard has then lost its note on zones that nothing on it changes. | census 2026-12-29: of 300 workbooks, a filter action is refused in none with maps off and in one with maps on, on a chart with no other action | `crates/assemble/src/zone_visibility.rs`, `crates/assemble/src/actions.rs` | fixture | open |
| Filter action on a mark without its field | What Tableau filters the targets to is not established. The app refuses the click, or leaves the filter action out when no mark carries all its fields and a click on the source also sets a parameter. | | `packages/kit/src/state/selection.ts`, `crates/assemble/src/actions.rs` | Capture the selection of a mark without the action's field and the resulting target states. | open |
| Header labels on a dark dashboard | Draw a table's row, column and axis labels in the colour the workbook gives them. The app draws them all in one dark grey, which cannot be read on a dark background. | census 2026-12-30, maps off: 100 drawn worksheets in 28 of 300 workbooks ask for a light header label; in the opened panels of one of them, seen in a browser, none can be read | `packages/kit/src/grammar/compile.ts` | scenario | open |
| A click that lets its own mark go, where the app leaves the chart's own filter out | On some charts the app runs none of the click's actions: the clicked mark stays selected and the others are dimmed until the viewer clicks empty space. On others the click works, and the chart still carries a notice that this filter is left out. | census 2026-12-30: 6 charts in 4 of 300 workbooks, and 6 in 4 | `crates/assemble/src/actions.rs` | fixture | open |
| `filterControlDomain` | A filter control whose list of values is not established; the app shows a placeholder. A control lists what its dashboard zone says, else what its card says, else every value of the data. | census: 35 workbooks, 189 placeholders; the only cause holding back 1 workbook (once) | `crates/plan` (filters), `controls.tsx` | capture: a zone that writes nothing while its card names relevant values, where the two lists differ; a cascading listing | open |
| `filterControl` | A filter control the app does not draw. | census: 93 workbooks, 407 placeholders; the only cause holding back no workbook | `controls.tsx`, `crates/assemble` | capture | open |
| `parameterControl` | A parameter control the app does not draw. | census: 8 workbooks, 22 placeholders | `controls.tsx` | capture | open |
| `actions` | Dashboard actions the app leaves out. | census: 177 workbooks, 1,330 worksheets with an action left out | `crates/plan/src/planner/filters.rs`, `crates/assemble` | scenario | open |
| Actions the app does not wire | On-select highlights on named fields now dim non-matching marks on drawn targets. Unwired actions or parts are named omissions on the drawn sources (`urlAction`, `setAction`, `navigationAction`, `activationHover`, `activationMenu`; for highlights, `highlightAction` without a plan record, `highlightSourceUnplanned` for a drawn source missing from the record unless the plan refuses the whole action, and `activationHover`, `highlightAllFields`, `highlightField`, `actionPane`, `actionField` and `highlightTarget` when parts cannot be wired; a filter action the data plan cannot serve, `filterTargetUnplanned` or `filterSourceUnplanned`, or whose targets the app does not draw, `filterTargetNotDrawn`; a parameter action, `parameterUnread`; one that repeats another is wired through it and named at info, `parameterDuplicate`). An action on a source drawn as a placeholder is listed there as `sourceNotDrawn`. | The comparison below counts actions on drawn sources and has no `navigationAction` omission. | `packages/kit`, `crates/assemble` | capture: what a highlight shows; scenario: a set action's members | open |
| Actions from the tooltip menu | An action Tableau runs from the link its caption makes in a mark's tooltip, beside Keep Only and Exclude. The workbook writes it with no activation type (an `<activation>` without `type`, or no `<activation>` element); no census workbook writes `on-menu`. A click does not fire it (6 of 6), and the link does: two filter actions on one census workbook and two on a second census workbook each opened their target dashboard filtered to the selected mark; a URL action's link is shown, not clicked. The app leaves it out by name (`activationMenu`). | census: 50 actions with no type, 28 of them URL actions (named `urlAction`); the filter and parameter actions leave 22 omissions in 7 workbooks (26 before sources drawn as a placeholder listed their actions as `sourceNotDrawn`) | `crates/assemble`, `packages/kit` | design: a tooltip menu in the app, and the navigation it opens | open |
| A second click on a mark that the first click has changed | What Tableau does then varies: in one of two views the same two clicks gave both outcomes. In the app it depends on whether the changed mark still counts as the selected one and on whether the parameter allows the value that the click would set. | two Tableau views with one button each ([limits](user/limits.md), item 12) | `packages/kit` | scenario: two clicks in a row on one mark, where the first changes a dimension of the mark, and where it changes only a measure | needs evidence |
| Filter actions unserved, `datePart` | An action on all fields whose source shows a date part as a dimension. Rule A5 serves year, quarter, month, week, weekday and day parts on the staged part column; what stays is two derivations of one field in one action, and hours, minutes and seconds. | census: 6 actions in 6 workbooks (24 before rule A5) | `planner/actions.rs` | scenario: an action on two derivations of one field | open |
| Filter actions unserved, `noField` | The action filters on no field. | 25 actions in 9 workbooks (247) | `planner/filters.rs` | scenario | open |
| Filter actions unserved, `dateTrunc` | A truncated date as a dimension. Rule A5 serves year, quarter, month, week and day truncations on the staged truncation column; hour, minute and second truncations stay. Truncations are proven synthetically only. | 2 actions in 1 workbook (17 before rule A5) | `planner/actions.rs` | capture: a click on a truncated date | open |
| Filter actions unserved, `targetFilter` | The target's filter is also set by something else, or at a stage an action input does not take. | 14 actions in 9 workbooks, 93 planned targets, after rule A6 (12 actions after rule A5, 8 before it; rule A5 uncovers this reason on 3 date actions, rule A6 on 2 actions whose shape's filter a parameter also sets) | `planner/filters.rs` | scenario | open |
| Filter actions unserved, `sourcesDiffer` | Several sources whose dimensions differ. Rule A6 serves them when clearing shows all values and each target saved one filter per shape; what stays is a target that saved no filter for a source's shape (20 actions) and a source that shows no field the action filters on (1). | 21 actions in 7 workbooks, 437 planned targets, after rule A6 (23 actions after rule A5, 22 before it); an unserved action is counted only once a target of it plans, and one more action is counted since its targets plan | `planner/actions.rs` | scenario: a selection on a source whose shape the target saved no filter for | open |
| Filter actions unserved, `differentSource` | The field is not in the target's data sources. | 17 actions in 5 workbooks, after rule A5 (16 before it) | `planner/filters.rs` | scenario | open |
| Filter actions unserved, `noScalarType` | Generated geometry or a set. | 2 actions in 2 workbooks (2) | `planner/filters.rs` | scenario | open |
| Filter actions whose only targets are placeholders | A placeholder's query can still read the filter, so the action stays wired and filters nothing shown. Check whether the placeholder still needs the result before leaving the action out by name. | census for the unread-target change: 6 actions in 2 apps with maps off, 3 in 1 app with maps on, unchanged by that change; 3 of 43 wired filter actions in the 16 apps of the constant-axis offline comparison | `crates/assemble/src/actions.rs` | design | open |
| Interaction states refused on the samples | States the app refuses by name: `actionFilter` 160 (36 worksheets), `parameter:variants` 38 (10), `parameter:rowExpressionInAggregate` 4 (2), `function:DATETRUNC(dynamic part)` 2 (2), `untypedNull` 2 (2), `function:DATENAME(quarter)` 2 (1), `parameter:computedDimension` 1 (1). | samples: 183 states | `crates/plan`, `crates/validate` | scenario | open |
| Interaction gate G3 | Not evaluable where no captured scenario changes a filter, a parameter or an action. Seven of the 8 samples hold only scenarios at the saved state (`atSavedState`), which drive nothing; `seattle`, captured again with its filter controls' member lists, is evaluated and passes. On the public workbooks, 12 of the 13 new passes at the merge of 2026-12-19 are on captures taken again, which hold such scenarios. Captures with such scenarios are needed for the rest. | samples: 1 of 8 evaluated, in fixture, and it passes. 135 public workbooks rerun at the merge of 2026-12-19, by workbook, live: 21 pass, 4 fail, 104 not evaluable (no captured scenario changes an input of the app), 6 with no data plan (8, 3, 119 and 5 at the merge of 2026-12-18); in fixture: 22, 3, 104 and 6 | `crates/validate`, `docs/interaction.md` | scenario | open |

In the "Filter actions unserved" rows, the number in brackets is the planned target worksheets of
those actions. The placeholder counts are from the apps of all 300 workbooks. The interaction
rows retain the blocker names and counts from the earlier sample run.

The maps-off census has 52 complete apps. In the earlier comparison that changed only the recording of omissions,
17 of 66 otherwise complete apps acquired an omission. The table counts actions on drawn sources
in that comparison. An action can leave more than one omission.

| Reason | What the app leaves out | Actions | Workbooks | Omissions | Status |
|---|---|---:|---:|---:|---|
| `highlightAction` | Highlights left out before on-select named fields were wired; now used when no plan record exists. | 184 | 89 | 594 | in progress |
| `urlAction` | Opening a URL from a mark. | 61 | 32 | 203 | open |
| `setAction` | Changing a set's members. | 38 | 8 | 58 | open |
| `activationHover` | A filter or parameter action triggered by hovering over a mark. | 13 | 8 | 17 | open |
| `activationMenu` | An action run from the tooltip menu, which the workbook writes with no activation type. | 9 | 7 | 22 | open |

## The tool itself

| Item | What it is | Measured | Where | Status |
|---|---|---|---|---|
| Table-wide reference on a rounding edge | G4a can falsely fail a table-wide line on a rounding edge that is drawn again in an empty pane with a header: the empty-pane step compares by text before the tolerance retry. | Synthetic probe with two populated panes and an empty one, 1234567.890499998 in the data and 1234567.890500002 drawn: expected 2, rendered 3; without the empty pane the comparison passes. | `crates/validate/src/gates/g4/reference.rs` | open |
| Encoded worksheet names in older messages | Decode worksheet names written with percent escapes in older diagnostics. New zone visibility messages already decode them. | 15 `ASM0404` messages on each leg of the 300-workbook Tableau census. | `crates/assemble` | open |
| Driven zone inside a toggleable container | Check whether an ordinary show/hide button can reveal a zone whose parameter-driven visibility the app does not follow. If so, distinguish the two controls in the omission message. | Possible from the code; no example in the 300-workbook Tableau census. | `crates/assemble/src/buttons.rs` | needs a fixture |
| Repair brief message cutoff | A brief stops each dashboard's joined omission message at 600 characters. Keep each condition's name and detail readable in the brief, as they are in the full app input and diagnostics. | Of 228 zone visibility conditions across 48 dashboards in 26 of 300 workbooks in the offline census of 2026-12-29, 120 lack a full driver name in the brief; another 17 have the name but lose part of the detail. | `crates/run/src/repair` | open |
| Run omission wording in code comments and schema | The acceptance helper and the scorecard's pass description do not name omissions. A named omission fails the run and cannot be accepted as a deviation. The scorecard description is copied into a schema snapshot. | | `crates/run/src/accepted.rs`, `crates/ir/src/gates/run.rs` | open |
| Power BI `visualContainer` 2.14.0 schema | When Microsoft publishes it, compare it and its references with the 2.13.0 schemas. Record the differences by JSON pointer and read, name or refuse each one. Replace the temporary exception and remove `PBI0008`, or refuse what changed if the reader cannot handle it. | 189 files in three Microsoft sample reports; none in a public project that opens | [`docs/sources/power-bi.md`](sources/power-bi.md#current-offline-reader), `crates/powerbi/src/read.rs` | needs evidence: published schema |
| Draw stacked series in Power BI bars, and the new Card | Map saved roles to supported shapes, read Card reference-label measures and aggregates, and refuse projection or filter shapes the producer cannot honor. A ready binding is not evidence that the visual can be drawn. | 56 visuals in the public projects: 10 stacked bars with one value and no series are drawn, 21 visuals (8 stacked bars, 13 new Cards) remain placeholders and 25 are on pages not produced | [Stacked bars and the new Card](sources/power-bi.md#stacked-bars-and-the-new-card) | open |
| Maps | Maps are drawn only behind `--experimental-maps`; the bundled gazetteer lacks small places outside the US. | census with the switch on: 134 more worksheets are planned without the data in 56 workbooks, none lose a plan; complete apps rise from 52 to 60 (9 gained, 1 lost) | `crates/geo`, `packages/kit/src/map/` | in progress: waiting on a rendered check that needs a sign-in |
| A map takes the clicks of a zone on top of it | The marks of a map stand in a layer above every zone of the page. Where another zone lies on top of the map's drawing area, the map takes the pointer and its marks are drawn over that zone. A repair must leave the map's tooltip above every zone: only the land, the marks and the frame may go into a layer of their own. | Seen in a browser with `--experimental-maps`: a filter control on one dashboard and a parameter control in a panel a button opens on another, both over a map without marks; on one dashboard the marks of a query-backed map showed over two panels opened one at a time. By the layouts of 300 Tableau workbooks, 117 zones lie over a map or its title on 43 dashboards in 33 workbooks; 112 are open when the dashboard opens, and 15 of these are filter or parameter controls. Panels that a show/hide button opens add three dashboards. Panels whose parameter nothing else reads add two. | `packages/kit/src/map/MapChart.tsx` | open |
| Basemap detail | The basemap is drawn from bundled Natural Earth outlines (public domain): land and coastlines simplified to about 10 km, country borders, and first-level region borders while the view spans less than 90° of longitude. It follows the worksheet's map style, washout and water setting. Adequate at world, country and region scale; at city scale the coastline is visibly coarse and the map says that streets are not shown. Measured limit: first-level regions are simplified to about 3 km with neighbours together (shared borders on the same vertices), and on a city-scale sample a coast within that tolerance draws water where Tableau shows the city's land (the earlier per-region simplification drew land where Tableau shows water: both are wrong at that scale). Not drawn: streets, place labels, terrain, lakes and rivers. Tiles would need an external tile host, and the app loads nothing from one. | census: Tableau draws no basemap on 44 of the map worksheets the map census counts; of the 63 captured public map views, 32 are at country scale, 20 at region scale, 11 world-wide and none at city scale (the one city-scale case is a sample) | `packages/kit/src/map/`, `crates/geo` | known limit: street detail and place labels at city scale (no bundled street data; a tile host waits on the rendered check) |
| Map layers used as a layout canvas | `MAKEPOINT` of constants, parameters or numbers computed from the data, near 0,0, used to lay out tables, KPI cards, sparklines and calendars on map layers with no base map. Not geography: proposed as a layered x/y chart with equal scale on both axes, and not the map component (Mercator moves a canvas mark by at most 0.06% of the plot's height). Tableau's summary data lists each mark's computed point as the generated latitude (first argument) and longitude (second), which gives a position oracle. | census: 34 worksheets in 12 workbooks (19 constant, 2 parameter, 13 computed), 6 alone; 21 also need panes at different grains, 20 have a trellis | `crates/plan`, the visual plan, `packages/kit` | open: the visual plan's form is asked of the visual area |
| Points from the data's own coordinates | `MAKEPOINT` of two columns. | census: 2 worksheets in 2 workbooks, 1 alone | `crates/geo`, `packages/kit/src/map/` | in progress |
| Geometry gathered above its role | One mark is several members. Tableau outlines only the outer edge and gives one centroid per member (evidence taken). | census: 11 worksheets in 4 workbooks, 4 alone | `crates/geo`, `packages/kit/src/map/` | open |
| A spatial column in the extract | Geometry stored in the extract itself. | census: 1 worksheet | `crates/tableau/src/extract`, `crates/geo` | open |
| Route lines | `MAKELINE` between two points. | census: 3 placeholders in 2 workbooks | `packages/kit/src/map/` | in progress |
| Map checks on where marks are | Checks on a map's extent and its marks' positions are measured but not judged until their tolerances are approved; a map app reads as not fully evaluated until then. | | `crates/validate/src/gates/evidence/` | open |
| Data that is not an extract | Published data sources, live connections, custom SQL. | The census cannot measure it: no public workbook has one as a worksheet's only source (`unstagedSource:notExtract`: 0). | `crates/plan/src/names.rs`, `crates/fabric`, `crates/pipeline` | in progress: a source binding is designed (a file naming the Lakehouse table that holds each data source, checked against the Lakehouse before planning). Its first slice, proved on a sample with its extract removed, is being built. |
| One model table for data sources that copy one extract alike | Two data sources (or two logical tables) over one staged table each get a model table and a Delta table of their own, since their columns, filters and calculations differ. When they are identical, one model table could serve both. A check at plan time that no two model tables of a workbook name one Delta table would also refuse by name what deploy refuses today. | census: 3 such pairs in 2 workbooks; the cost is one more derived table each | `crates/plan/src/names.rs` (`name_model_delta_tables`), `crates/model/src/validate.rs` | open |
| Keeping a migrated app's data current | Designed, not built: the model table defined as a materialized lake view of the derive step and refreshed on a schedule. | measured on one small capacity only | `crates/fabric`, `crates/pipeline` | open |
| Capture with a sign-in | Capture from Tableau Server or Tableau Cloud with a sign-in is designed, not built; capture works signed-out on Tableau Public only. | | `crates/cli/src/oracle.rs` | open |
| A worksheet inside a tooltip | Viz in tooltip. | census: holds back 47 workbooks (90 times) | `crates/visual`, `packages/kit` | open |
| Forecasts | Tableau's forecast. | census: holds back 7 workbooks (11 times) | `crates/plan` | open |
| Stories, extensions, device layouts | Recorded, not planned. | | `crates/layout` | open |
| Row-level security, user filters | Not migrated; row-level security defined on the semantic model applies to the app. | | | open |
| A clean can delete the model under a kept app | `run --deploy` wires the deployed app to the data path's semantic model by item id, fixed at deploy time, and keeps the app. Nothing marks that model as needed by an app, so `fabric clean --prefix` (and `--older-than`) deletes it unless `--runs` names the run that deployed the app; the app's queries then fail. Proposed: the model records whether a verification run or an app depends on it, and an app's model is deleted only by naming it. | found by reading the code; not seen on a kept app yet | `crates/cli/src/fabric_items.rs`, `crates/run/src/lib.rs` (`deploy`) | open |
| Two workspaces in one live batch | Unit-tested only. | | `crates/run/src/batch.rs` | open |
| `caseVariants` | A worksheet is held at run if it shows text from a case-insensitive field that contains values differing only in case and the model can show only one spelling. A worksheet that only filters on that text still plans. | found at run | `crates/plan/src/planner/collation.rs` | open |
| A guard on one worksheet stops its combined request | A guard is a check that stops a query rather than return a number that may differ from Tableau's. When a guarded worksheet's query is combined with other worksheets' queries into one request, the guard applies to the whole result: when it fires, every worksheet in the request shows a query error. Fix: a worksheet's guard stops only its own rows, or a guarded worksheet stays out of a combined request whose other worksheets do not carry its guard. The fix changes the second workbook's query texts, which the census must show. | census: 10 guarded combined requests in 6 workbooks (4 in 3 at the merge of 2026-12-18). In 2 workbooks a request holds a guard that some of its worksheets do not carry. In one, 3 worksheets that the merge of 2026-12-18 drew share a request with a newly planned one whose guard (`textExtremeUndecided`) fires in the rerun at the merge of 2026-12-19, and they show a query error. In the other, 8 worksheets in two requests are combined with a guard they do not carry, as at the merge of 2026-12-18; it does not fire on their data, and they pass in both reruns | `crates/plan/src/planner/fusion.rs`, `crates/plan/src/dax.rs` | open |
| Dual axes listed once where Tableau lists them once per layer | The planner now refuses the observed arrangements under `layerCopies`: different measures at one drawn grain over a header and a continuous dimension that is not a date truncation, or a folded line with circles or shapes repeating one ordinary axis measure under a raw or date-part discrete header on the opposite shelf, with no date truncation or continuous dimension on either shelf. Per-layer planning still needs evidence. | Three previously planned worksheets have summaries listing each row twice. The pinned `drill` sample lists once without a header and keeps its plan. | `crates/plan/src/planner/grain.rs` | needs evidence |
| Automatic lines in the older repeated-measure hold | The older R1/R2 hold for a line folded with circles or shapes names only `Line`. Collect evidence before extending it to an Automatic mark drawn as a line. | No census plan depends on that distinction. The census's private list identifies three captured worksheets that repeat an axis measure this way under a discrete header with no continuous dimension. All three are already refused. Each summary lists every row twice: 96 rows and 48 distinct on two worksheets, 100 rows and 50 distinct on the third. | `crates/plan/src/planner/grain.rs` | needs evidence |
| Wording of the Automatic shared-fold refusal | The diagnostic says the fold has a line even when the planner infers circles for its Automatic layer or cannot infer a mark. Distinguish a named line from an Automatic mark not inferred as bars without changing what is refused. | No worksheet in the census, pinned samples, or invented fixtures receives this misleading wording. | `crates/plan/src/planner/grain.rs` | open |
| A continuous date arm lists a view once against a twice-listed summary | One worksheet draws area and circles over a continuous week truncation, without a header and with a discrete aggregate only on the first card. Its existing formula refusal must not lift until the listing contradiction is settled. | Its summary lists every row twice (44 rows, 22 distinct; the census's private list names it); 29 other captured worksheets that the same arm lists once also list once in their summaries | `crates/plan/src/planner/grain.rs` | open |
| Single quick percent of total on a folded axis | Both the older once-listing hold and the shared-fold refusal are caution. The older hold will be the last blocker of four worksheets in one workbook when `parameter:computedDimension` lifts; use listing evidence to narrow the applicable checks. | Two captured single-percent folds list once and have older refusals; two chained percent folds list twice. The four worksheets have no stored summary; the census's private list names them. | `crates/plan/src/planner/grain.rs` | needs evidence |
| A worksheet held at run shows a query error | A guard that stops a query should show the user a refusal and its reason, not a query error in the sheet or a failed query in the browser console. | Samples, at the merge of 2026-12-19: 1 worksheet of one sample, held at run by `domainCompletionNeeded`; its dashboard shows a query error. In the 2026-12-24 paired run, a table-calculation sort guard refused two worksheets at run time, with two failed queries in one dashboard's console. | `packages/kit/src/useQuery.tsx`, `examples/skeleton-app/packages/frontend/src/sheets/SheetStatus.tsx` | open |
| The census's default time limit | 180 seconds per stage is too tight for the largest workbooks. | census, run with `--timeout 1200` on a busy machine: the slowest plan took 299 s against the 180 s default; no stage timed out | `xtask/src/census` | open |
| Generated notices for a binary release | A binary release would need generated notices for the Rust dependencies it links; none are generated. | | | open |
| The Tableau reader on the shared bounded reading | The Tableau reader predates the rules a new source's reader meets ([whom these rules bind](sources/README.md#whom-these-rules-bind)). It has measured limits but no budget by construction and no lint gate. Its archive entry limit is checked after the ZIP library has read the directory. Nothing guards the XML parser's reservation ahead of the node limit, or its namespace and attribute work. Its output has no not-read entries, and no option raises a read limit. | its 308 public packages: largest workbook XML 128,722 `<`, 83,252 `=`, 19 attributes on one tag, 1 namespace, 200,690 nodes, depth 38; 2,640 archive entries, all deflated, with no data descriptor, ZIP64, encryption or duplicate name, and every local header agreeing with the directory | `crates/tableau`, `crates/testkit` | open |
| A Top N's null-sort guard judges the whole result | A worksheet that plans can refuse at run time because a member outside the kept N has a null sort value. Check the sortability of the kept members, and capture a Top N with null values in the tail to check when those values are outside the result. | rerun of 2026-12-20: 2 worksheets in one public workbook | `crates/plan/src/dax.rs` | planned |
| Synthetic column names can collide | Offline planning and fixtures can treat different column names as one when they shorten to the same name, including names shortened to `c_`. Use the same de-duplication as staging. The plan made from a staged copy already uses the staged names. | census analysis of 2026-12-20: 7 planned worksheets in 3 public workbooks read a merged column | `crates/plan/src/names.rs` (`NameMap::synthetic`), `crates/fabric/src/notebook/stage.py` | planned |
| A unique rank's sort guard judges the whole partition | `RANK_UNIQUE` can refuse with `calcSortTies` because the measure the view sorts by is not distinct over the whole partition, even where the kept row's rank cannot change with the tie order. Let the kept row through when its own ranked value is unique; use a narrower sort guard for other cases only once the tie order is known. | rerun of 2026-12-20: one worksheet in one public workbook | `crates/plan/src/dax.rs`, `crates/plan/src/planner/table_calcs.rs` | open |
| Showing missing date members requires the full domain | A worksheet can refuse with `fullRange` because its data covers only part of a date part's domain. In the captures, the displayed bounds move with the filter. Check the members between the result's own least and greatest, while still requiring all combinations of its grouping members. | rerun of 2026-12-20: 3 confirmed over-refusals in one public workbook | `crates/plan/src/dax.rs` (`full_range_guard`), `crates/plan/src/planner/grain.rs` (`full_range_members`) | planned |
| A bounded date range may add combinations the query omits | Where a worksheet shows missing date members, an empty cell can mean a member combination has data outside the selected period, or that Tableau added one which never occurs. The narrower range check alone would not reproduce the latter. Count the combinations on the staged copy to distinguish them. | rerun of 2026-12-20: 2 further `fullRange` refusals in that workbook not yet determined | `crates/plan/src/dax.rs` (`full_range_guard`) | planned; needs counts |
| A missing bound edge is reported as no relationship | Bare `multipleTables` can say no relationship of equalities connects the tables when the workbook did write one, but binding dropped it for an unresolved end or a key part it could not bind. Keep the discarded edge's reason so the refusal says what to fix. | seen in the census | `crates/plan/src/names.rs`, `crates/plan/src/planner/relationships.rs` | open |
| A bound tree check does not see every written edge | The check counts repeated pairs only among bound relationships and does not check for cycles. A written graph with a dropped edge can therefore hide a repeated pair, and a bound cycle is not detected by that check. Reject those shapes explicitly before treating the graph as a tree. | census analysis of 2026-12-20: 152 written relationships, no cycles or parallel pairs | `crates/plan/src/names.rs`, `crates/plan/src/planner/relationships.rs` | open |
| Statistics read-back can misstate why the run is absent | If the statistics document does not list the run, the current reason says the notebook wrote nothing. The notebook may have written nothing, or another run may have written the document after it. Say both rather than claiming the first. | found by reading the code | `crates/fabric/src/statistics.rs` | open |
| A failed statistics run is reported as not run | The freshness reason can say the program has not run on the staged copy even when its own last run failed. Distinguish a failed attempt from no attempt. | found by reading the code | `crates/pipeline/src/freshness.rs` | open |
| Copy statistics only to column types that use them | `with_statistics` copies fields without checking column types, and the relationship and hand-off readers of some counts do not check the types either. Copy a statistic only for the type the program counts it on. | found by reading the code | `crates/pipeline/src/offline.rs`, `crates/plan/src/planner/relationships.rs`, `crates/plan/src/planner/finishing.rs` | planned |
| Relationship counts can disappear between statistics runs | Interleaved runs of different statistics programs on a staged copy can leave it without a workbook's relationship counts. Planning refuses a relationship whose counts are needed and unknown; the next run recounts them. | traced in the code, not run | `crates/fabric/src/notebook/stats.py`, `crates/pipeline/src/freshness.rs` | open |
| Statistics writes can discard another run's update | The document is written as a whole; the read-back can reject a document it cannot use, but it does not prevent a lost update. Write `stats.json` conditionally on the version read, so a change between the read and write cannot be overwritten. | traced in the code, not run | `crates/fabric/src/statistics.rs`, `crates/fabric/src/notebook/stats.py` | open |
| Tableau's collation for relationship keys is not measured | Capture how Tableau matches text relationship keys under primary (`S1`) and secondary (`S2`) collations. Without that evidence the planner requires the counts to support an exact match and refuses a key it cannot clear. | no capture of these key matches | `crates/plan/src/planner/relationships.rs` | needs evidence |
| A join weight can refuse safe unmatched bridge rows | `multipleTables:joinUnmatched` refuses bridge rows with no root match even if none carry other-side rows. Count bridge rows that match the other side but not the root, and stamp that count with the statistics program that wrote it. | shown by a planner test | `crates/plan/src/planner/relationships/join_grain.rs`, `crates/fabric/src/notebook/stats.py` | planned |
| The SQLite test stand-in refuses integer-to-text casts | SQLite and Spark write the same decimal text for an integer, but SQLite stores booleans as integers and Spark prints booleans differently. The stand-in refuses both. Permit integer-to-text casts only where the test can establish that the input is an integer rather than a boolean. | test tool only | `crates/plan/tests/fixtures/derive_sqlite.py` | open |
| A case-folded count misses other collation equivalences | Width, kana, compatibility forms, equivalent encodings and ignorable characters can make distinct stored values compare equal; Japanese can also equate width and kana forms at tertiary strength. A count that folds only case cannot see these pairs. Add a folded count and check it before relying on exact comparison. | measured scope and limits in [#27](https://github.com/chcaru/rayfin-migrate/issues/27) | `crates/plan/src/planner/collation.rs`, `crates/fabric/src/notebook/stats.py` | planned |
| The first failed root can hide an actionable reason | When a worksheet can be tried from more than one root, reporting only the first root's refusal can hide the root that could plan with more evidence and why that root was refused. Prefer a reason the user can act on, or report each relevant root's reason. | found by reading the code | `crates/plan/src/planner/relationships.rs` | planned |
| Binary relationship keys still reject case variants | A text key whose ends both declare `binary` can be refused for case variants. Those values remain distinct under exact matching, so the guard is stricter than needed in this case. | found by reading the code | `crates/plan/src/planner/relationships.rs` | open |
| Offline plans do not list what they assume | `migrate plan` and the census do not list the per-worksheet conditions a run must check: relationship uniqueness, nulls on the one side, case variants, trailing spaces, key counts and collation; worksheet `caseVariants`; timestamps off the grid; `MAKEDATETIME` nulls; and the size bounds (computed-dimension combinations, grouping members, quadratic windows). Carry the conditions in the plan and count worksheets that depend on each. `assemble --data-plan` can accept that offline plan: report the assumptions when assembling it, or refuse to use it with `--live-model`. | not counted by condition today | `crates/cli/src/migrate.rs`, `crates/plan`, `xtask/src/census` | planned |
| A blocked worksheet's hand-off can name a refused relationship | A worksheet with another blocker does not get the relationship checks, including key uniqueness, unmatched rows and key collation, because its field reads can be incomplete. Say that these checks are made once the other blockers are supported, rather than promising the worksheet will plan. When another worksheet is refused on the same relationship, include that reason on the hand-off. No hand-off warns of a key condition today: a join in the hand-off carries its keys and `inModel` only. | Planned again with this merge's planner on the staged copies of 134 of the 135 workbooks rerun against Tableau, 80 worksheets name a non-unique relationship key in their refusal and none has another blocker; 71 were refused so in the rerun itself, and the other 9 are among the 17 below. 21 blocked worksheets of one workbook list a join outside the model without a collation warning, though 17 other worksheets of that workbook are refused on the same relationship because of its key's collation: 11 that plan offline, which the rerun planned before the collation check was added, and 6 refused on it for another reason, offline and in the rerun. None of the 17 planned before this merge, which is the first to bind that relationship. | `crates/plan/src/planner/worksheet.rs`, `crates/plan/src/planner/finishing.rs` | planned |
| Accent-insensitive text refuses before a run can check it | `collation:accentInsensitive` refuses offline because no staged counts show the column is plain ASCII. Decide whether to follow the same assume-and-check contract as the other count rules. | reason is named in the [blockers reference](user/blockers.md#collation) | `crates/plan/src/planner/collation.rs` | planned |
| Live string and number functions can use the database's rules | `LEN`, `LEFT`, `MID`, `RIGHT`, `TRIM` and its variants, `UPPER`, `LOWER`, `PROPER`, `ASCII`, `CHAR` and `ROUND` can compute differently on a live connection. For example, SQL Server's `LEN` ignores trailing spaces. `CLOCK` states the time zone for extracts only. Check which mappings are justified when Tableau does not read from Hyper, and refuse by name where they are not. | needs conformance evidence | `crates/plan/src/functions.rs`, `crates/plan/src/expr/calls.rs` | planned |
| A worksheet's text collation has no list of checked languages | Relationship keys now refuse languages not on their list; the worksheet rule reads a collation with the strict parser but has no corresponding list. Check the language before assuming the case rule applies. | [#26](https://github.com/chcaru/rayfin-migrate/issues/26) remains open | `crates/plan/src/planner/collation.rs` | planned with [#27](https://github.com/chcaru/rayfin-migrate/issues/27) |
| Text comparisons can ignore case where the plan compares exactly | The plan compares text exactly for `=`, `<>`, `CONTAINS`, `STARTSWITH`, `ENDSWITH`, `FIND`, `FINDNTH`, `REPLACE`, `SPLIT`, and group and set membership. Under a declared `_S2`, on an extract, group membership was observed to ignore case; it is not known whether declaring `_S2` made the difference. Capture `=` and `CONTAINS` under `_S2`, set membership under `_S2`, and group membership under `binary`. Map only what the checked languages and values support; a lower-cased value is not a general collation key outside plain ASCII. Where refusing by count is cheaper, count values equal to a literal ignoring case but not exactly. Align the function catalog and the comparison, group and collation notes with the resulting rule. | observation and limits in [#28](https://github.com/chcaru/rayfin-migrate/issues/28) | `crates/plan/src/functions.rs`, `crates/plan/src/expr/operators.rs`, `crates/plan/src/expr/groups.rs`, `crates/plan/src/planner/collation.rs` | planned with the worksheet collation rule |
| Kind of chart in the other reports | The gates' own report files, the portfolio and `pull-request.md` count charts with a query and charts from captured rows alone together. Name the kind there too, and count the failed checks on legends that show such a chart's rows. | On the eight samples, 6 of 112 drawn worksheets; one sample's G4a reads 19 of 23, with 3 passes and the failure on such charts. | `crates/ir/src/gates/g4.rs`, `crates/validate/src/gates/g4`, `crates/run/src/portfolio.rs`, `crates/run/src/score.rs` | open |

The map figures in these rows are from the earlier map measurements. The worksheet census
above does not measure the effect of turning on `--experimental-maps`.

## Needs a Tableau site

These cannot be settled from public workbooks. Each needs a workbook made for the purpose,
published where it can be captured, with a worksheet of exactly that shape and the cases listed.
Contribute the workbook and its capture (it must be yours to publish); the rule follows.

| Question | What the workbook needs | Status |
|---|---|---|
| The diameter of a sized circle: how Tableau maps a size value to a circle's diameter. | A circle mark sized by a measure, with known values across the size range, at more than one size setting. | needs evidence ([#5](https://github.com/chcaru/rayfin-migrate/issues/5)) |
| A boolean dimension whose null group holds rows: how Tableau shows and filters it. | A true/false field with true, false and null rows, on a shelf and in a filter. | needs evidence ([#6](https://github.com/chcaru/rayfin-migrate/issues/6)) |
| When Tableau drops the label at an end of an axis because it would crowd the label next to it. | Number axes whose end label sits 6 to 14 px from its neighbour, on a horizontal axis and on a vertical one. | needs evidence ([#7](https://github.com/chcaru/rayfin-migrate/issues/7)) |
| Layers at one grain where captures disagree or none exists: whether Tableau lists each mark once or once per layer (a line beside bars or points; bars or points with a dimension on a marks card; automatic marks). | One workbook with a view per shape, each changing one feature from a base view. | needs evidence |
| A filter control whose dashboard zone writes no listing while its card names relevant values: which list Tableau shows. | A filter control in a dashboard zone with no listing, whose card names some of the field's values. | needs evidence |

## Closed

**By the merge of 2026-12-19** ([CHANGELOG.md](../CHANGELOG.md)):

- County outlines and points for maps are built behind `--experimental-maps`. A county with no
  state in the view lies in the data source's default state, and no county map is captured yet
  ([#12](https://github.com/chcaru/rayfin-migrate/issues/12)).
- CBSA and MSA areas for maps are built behind `--experimental-maps`, with 2023's codes and
  names, and 2018's point and outline where 2018 holds the code
  ([#13](https://github.com/chcaru/rayfin-migrate/issues/13)).
- Tied header sort values follow Tableau: a sort from the toolbar orders tied members by name,
  descending; a sort set in the dialog keeps them ascending by name, ignoring accents
  ([CHANGELOG.md](../CHANGELOG.md)).
- A manual, natural, alphabetic or computed sort saved in the older form is read, and so is a
  data source order, which keeps its direction (a descending one on Measure Names is still
  reported, `VIS0303`). A sort of another class is reported (`TWB0101`)
  ([CHANGELOG.md](../CHANGELOG.md)).
- A date axis with the author's own tick spacing draws its chart, not a page error
  ([CHANGELOG.md](../CHANGELOG.md)).
- Replacing a selection: a selection on one source of an action clears the selection on its other
  sources, and releases another action's filter on a target where both filter the same field; a
  highlight from another source of the same action replaces the earlier one; a selection that sets
  a parameter clears that of another sheet that had set it, when that sheet's actions only set
  parameters that keep their value on clearing, or start highlights the selected sheet starts too
  ([CHANGELOG.md](../CHANGELOG.md)).
- A click that lets its own mark go, where the workbook filters the clicked chart from one constant
  to another: the click runs the chart's actions and then clears each one
  ([CHANGELOG.md](../CHANGELOG.md)).
- Clicking empty space on a chart that holds no selection does nothing, as in Tableau
  ([CHANGELOG.md](../CHANGELOG.md)).
- Names in an action's exclude list keep a space at either end, and an escaped comma or
  backslash is read as part of the name ([CHANGELOG.md](../CHANGELOG.md)).
- The worksheets known to be wrong at the merge of 2026-12-18: the nested level-of-detail value
  summed again is fixed; the table calculation repeated on a dual axis is refused as
  `layerCopies`; the two worksheets with two continuous dates side by side are planned pane by
  pane and pass live; percentile thresholds are taken once per combination (rule L6w) and pass
  live; the sample worksheet is planned pane by pane and is not judged (its views are only in a
  story). Found since and settled: a line and an area over one discrete header, split by a colour,
  are padded and pass live; a line over two discrete headers with a colour and a detail is
  refused at run as `areaPaddingNeeded` ([CHANGELOG.md](../CHANGELOG.md)).
- On live data, a worksheet that did not plan but still has a chart sends no request; its sheet
  says the view is not migrated yet, and G4a and G4b can report it as `notPlanned`
  ([CHANGELOG.md](../CHANGELOG.md)). On fixtures it can be drawn from the captured rows, where
  there are any, and judged.
- A capture one day behind: a worksheet that reads the clock is also planned a day earlier. A
  pass at the capture's time is a pass; a fail that passes at the earlier reading is a pass
  (`clockMatchedEarlier`); a fail with a different plan that cannot be judged at the earlier
  reading is held as `clockStale` ([CHANGELOG.md](../CHANGELOG.md)).
- A pie in a grid of two discrete headers (one captured census dashboard): a whole member of a
  real field is keyed as the app keys it, so a header's aliases are drawn; the pie is drawn in
  each cell at the cell's size; a text field with aliases on a legacy Excel connection is ordered
  by its aliases ([CHANGELOG.md](../CHANGELOG.md)).
- The row-header band of a heat map is drawn at the width the worksheet stores (84 px on the
  sample, as in Tableau). No gate compares band widths yet ([CHANGELOG.md](../CHANGELOG.md)).

**Since the merge of 2026-12-17**:

- Build from a fresh install: `npm run build` after `npm ci` builds the component library before
  the generator (the generator's `prebuild`), with nothing built beforehand.

**By the merge of 2026-12-17** ([CHANGELOG.md](../CHANGELOG.md)):

- A full run compares a filter control's list with Tableau's or names the missing evidence
  ([CHANGELOG.md](../CHANGELOG.md)).
- Selecting a mark on an experimental map drives its wired filter and parameter actions
  ([CHANGELOG.md](../CHANGELOG.md)).
- Styled mark labels carry the font, weight, size and coloured runs to the app. Underline and
  multi-line alignment remain open ([CHANGELOG.md](../CHANGELOG.md)).
- With automatic alignment a map symbol's label sits below it. A vertically centred label
  sits on the mark in a contrasting colour. A colour set by the author still wins
  ([CHANGELOG.md](../CHANGELOG.md)).
- A map on supplied coordinates has the inner frame Tableau draws
  ([CHANGELOG.md](../CHANGELOG.md)).
- The rendered comparison can find a painted shade even when its cluster is named after a
  neighbour. It measures the chart at its position on the padded surface
  ([CHANGELOG.md](../CHANGELOG.md)).
- `repair list`, `repair brief` and `repair check` list the remaining items, describe one
  difference and judge that item again after edits ([CHANGELOG.md](../CHANGELOG.md)).
- A worksheet that would show the wrong spelling is held at run as `caseVariants`. Showing
  each spelling is still open ([CHANGELOG.md](../CHANGELOG.md)).

**By the merge of 2026-12-16** ([CHANGELOG.md](../CHANGELOG.md)):

- `spark:WINDOW MAX (text)`: FIXED `MIN` and `MAX` of text plan, with a refusal at run
  (`textExtremeUndecided`) where a partition holds more than one text
  ([CHANGELOG.md](../CHANGELOG.md)).
- The three `DATEPARSE` pattern items (12-hour clock, quarter name, month name), for US and UK
  English; other locales stay blocked ([CHANGELOG.md](../CHANGELOG.md)).
- A debug build that panicked on some workbooks ([CHANGELOG.md](../CHANGELOG.md)).
- Two worksheets wrong against Tableau: a count on a layer's rows, and an area chart's padding
  ([CHANGELOG.md](../CHANGELOG.md)).
- A synchronised dual axis inside discrete panes, now drawn once per row or column of panes
  ([CHANGELOG.md](../CHANGELOG.md)).
- The default listing of a filter control ([CHANGELOG.md](../CHANGELOG.md)).
