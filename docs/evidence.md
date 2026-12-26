# Evidence

The measurements behind the design in [architecture.md](architecture.md): a census of the sample corpus and a set of experiments.

Terms:

- The **corpus** is the 8 sample workbooks below.
- A **calc** is a calculated field defined in a workbook. A **level-of-detail expression** (`FIXED`, `INCLUDE`, `EXCLUDE`) computes an aggregate at a grain other than the worksheet's. A **table calc** is computed over the rows of a worksheet's result (running totals, ranks, differences, percent of total).
- The **oracle** is Tableau itself, driven by a script with no LLM, used as the reference for what a report shows.
- A **fingerprint** is a hash of an item's structure with names abstracted away, so that items with the same shape collide.

## The sample workbooks

Eight public workbooks from Tableau Public. They belong to their authors and are not redistributed in this repo; each is fetched by URL from `https://public.tableau.com/workbooks/<WorkbookName>.twb`. The authors, source pages and download URLs of the 8 samples are recorded in `corpus/manifest.toml`.

| Corpus id | Notes |
|---|---|
| `lod` | 3 worksheets, 4 calcs; the walking-skeleton workbook |
| `window` | |
| `hr` | 4 dashboards |
| `kpi` | 5 dashboards |
| `drill` | |
| `crunch` | |
| `seattle` | |
| `twoeras` | Published only as a story; the hardest sample |

## Corpus census

All 8 together: 116 worksheets (112 placed on a dashboard, one more shown only in a tooltip), 22 dashboards and 2 stories, 519 layout zones, 27 parameters, 297 defined calcs. The first census came from scripts that matched text patterns. The numbers below are now the ones the extractor and the resolver compute and assert in their corpus tests; where they replaced a census figure, the old figure is given.

| Finding | Number | Consequence |
|---|---|---|
| Calcs reachable from a visible worksheet | 196 of 297 (census: 199; 3 were named only as sort members of a measure list that the sheet's filter excludes) | Compile only what is reachable. A third is dead code. |
| Reachable calcs that depend on a parameter | 103 of 196 | Parameters are the main path, not an edge case. |
| Row-level calcs | 110 of 196, of which 49 depend on a parameter (census: 60 and 40) | The census counted a level-of-detail expression as an aggregate. Unwrapped, it is a row-level value. The 49 cannot be materialized in the lake or as model columns. |
| Calcs with a level-of-detail expression | 52 contain one; 93 depend on one through other calcs. Of the 93: 78 table-scoped, 13 FIXED, 1 INCLUDE, 1 EXCLUDE (census: 53 containing one) | Filter-stage semantics ([Calculations and queries](architecture.md#6-calculations-and-queries)) are core. Context filters appear 55 times, 49 of them in the workbook that holds most of these calcs. |
| Table calcs | 23 calcs, plus 12 quick table calcs on shelves | A small family: window, running, index, rank, percent of total. |
| Distinct functions in reachable calcs | 33 (census: 29; its pattern was case-sensitive and missed three, and it matched words inside field names) | The function table is small. Grammar is `IF`/`CASE`, boolean and arithmetic operators. |
| Mark type "Automatic" | 63 of 196 mark entries | The XML does not say what Tableau drew. Tableau reports the resolved type through its API (E8), so an inference rule is needed only as an offline fallback. |
| Worksheets with several panes or dual axes | 33 of 116 | Layering and independent scales are core. |
| Map worksheets | 12, in 5 of the 8 workbooks | Maps are in v1 scope, with a stated limit ([v1 scope](roadmap.md#v1-scope)). |
| Actions | 25 filter, 16 parameter, 3 set | Assuming that all actions are filter actions holds only for the HR sample. Five of the filter actions write their field mapping as a link; the profiler first counted those as URL actions. |
| Zones | 113 worksheet, 104 text, 23 image, 21 filter control, 14 parameter control, 9 legend, 27 dashboard objects (buttons and similar) | Legends and filter controls are separate zones, not parts of a chart. |
| Dashboard sizing | 22 fixed, 2 automatic | Absolute layout is exact for almost all. |
| Data | 8 of 8 are Hyper extracts of files; 5 joins; 4 logical relationships | **Not representative.** No published data sources, live connections, custom SQL, blending or user-based filters. An enterprise portfolio will have them. |

The classification of the 196 reachable calcs by where they run is in [Where each calc class runs](architecture.md#where-each-calc-class-runs).

## What blocks the data path, by construct

The query planner plans a worksheet exactly or reports every construct that blocks it (`rayfin-migrate migrate plan`; the corpus test asserts these counts). After the walking skeleton, 5 of the 113 then-visible worksheets planned. The current offline corpus test plans 106 of the 116 visible worksheets and blocks 10 (a worksheet published as a tab of its own counts as visible). The last recorded corpus run of gate G1 against Tableau (`cargo xtask corpus run`) was made when 101 of the then 113 visible worksheets planned: 94 passed, none failed, and 7 could not be evaluated, all in the sample published only as a story, where Tableau returns no data to compare with. With the merge of 2026-12-19 the eight samples were run again end to end, live and in fixture (`rayfin-migrate fleet run`): of 106 ready worksheets, the value gate finds 97 right and none wrong; 8 are not judged (7 in the sample published only as a story) and 1 is held at run by its query's own guard. This table is the work plan for the rest of Phase 2: 10 worksheets, counted with `rayfin-migrate migrate plan` at the merge (the corpus test asserts each sample's planned and blocked counts, not this table). A worksheet usually has several blockers; "sole" counts those where the construct is the only one.

| Construct | Worksheets blocked | Sole blocker |
|---|---:|---:|
| Coordinates or geometry Tableau generates by geocoding (a residual) | 4 | 1 |
| A computed dimension on a worksheet with panes at different grains | 3 | 0 |
| Forecasts (a residual) | 2 | 2 |
| A view sort over a table calc's addressing | 2 | 0 |
| Layer copies: a dual axis that draws different measures at one grain, in an arrangement Tableau has not been seen to list | 2 | 0 |
| A FIXED used as a dimension under a context filter that tests a FIXED value or a key | 2 | 0 |
| A dimension that shows its full range and is not a fixed date part | 2 | 0 |
| A true-or-false parameter that some layers draw and others do not | 1 | 0 |
| A top N beside a level-of-detail value computed in the query | 1 | 0 |
| A spatial function, a column of unknown type | 1 each | 0 |

The generated fields of one feature count as one row here: a geocoded latitude and longitude are one, and so are a forecast and its indicator.

Removed by work in the filters area, with the worksheets each blocked before: filters set by an action (39), data source filters (29), context filters (20), member-range filters (11), measure filters (11) and a range filter (1). Member ranges, ranges and measure filters are proven against Tableau, in a saved state and in seven filter scenarios with deliberate violations that fail the gate; data source, context and action filters are tested synthetically only, because every worksheet that has them is also blocked by a construct outside filters ([record](spikes/filters.md)). A FIXED value under a data source filter no longer counts as dynamic (7 worksheets before), because that filter is applied at staging, before the value is computed. 8 worksheets also report that they have nothing to query; that follows from their measures being blocked and is not a construct of its own.

Removed by work in the functions area: the week and weekday date parts (10 and 8 worksheets), `ATTR` over text (6), `DATEDIFF` (4) and seven other functions and operators (1 or 2 each). Of the 160 functions the calc parser knows that are not table calculations, 73 have a form in both engines, 18 in one engine only, 67 are named residuals (user, pass-through, spatial and source-specific functions) and 2 are not mapped (`ISDATE`, `MAKEDATETIME`), each with a reason. The function table has 163 rows (a function can have a row per argument type, and a fiscal part has its own), of which 42 are verified against Tableau and 121 are not (by the cross-engine check, or from the documentation alone); every row says which it is. The other 121 will not be verified by the samples: five generated conformance workbooks, whose data and worksheets are invented, hold a probe for each of them (or the conformance test names why a row has none) and wait to be published and captured ([`corpus/conformance`](../corpus/conformance/README.md)). A check that runs each function through the Spark form and the DAX form on the same synthetic rows holds the two emitters together: 236 of 236 cases agree, including groups that are null, all null and mixed, and text outside the Basic Multilingual Plane, where DAX counts UTF-16 units and Spark counts characters (the Spark form is authoritative and the DAX form is guarded to agree; no sample holds such text) ([record](spikes/functions.md)).

Removed by further work on functions: a true-or-false value that can be null in a query measure (9 worksheets), and the maximum, `ATTR` and a derive-step window of one (5). DAX has no blank true-or-false value, so each place that must hold one has its own stated form ([architecture](architecture.md#true-or-false-values-that-can-be-null)). 9 worksheets on two samples that these alone held now plan and pass; reversing the order of true and false fails the one worksheet where a group holds both.

Removed by work on parameters: a parameter in a calc (41 worksheets), a filter driven by a parameter (38) and a date part taken from a parameter (2). A worksheet is planned for one state, with the parameter's value written in and what it changes recorded. Proven against Tableau on one sample, 17 worksheets in the saved state and 82 of 82 gateable results over five states that set its two parameters to other values, with two deliberate violations that fail the gate: the typed literal, a column per parameter value, and a member filter for a filter on a parameter condition. The fold of what a parameter's value decides is tested synthetically only, because no worksheet that needs it plans yet. In two of those states Tableau's view of 2 worksheets is empty, which the capture cannot tell from a failed read, so they could not be gated ([record](spikes/parameters.md)).

Removed by work on the data model: several tables in one data source (48 worksheets), a table-scoped level-of-detail expression inside a larger expression (20), a level-of-detail expression used as a dimension expression (4) and sets of saved members (4). Tableau has two mechanisms for several tables. A join is already one table in the extract, so the staged table is the joined table. A relationship is resolved per worksheet: Tableau reads only the logical tables whose fields the worksheet uses, and every worksheet in the samples reads one, so each is planned against that table alone. Proven on two samples that share a fact table and two related tables: 9 worksheets pass, and keeping only the fact rows that an inner join with the related tables would keep fails the gate. A set of saved members is a physical column (2 worksheets pass; inverted membership fails). A data source filter is applied in the derive step before a table-scoped level-of-detail value (ignoring it fails). No worksheet in the samples reads across a relationship, so the model relationship itself is a decided design that has not been run. Level-of-detail values inside larger expressions are placed as window columns; 4 of the 7 worksheets that carry them pass, and the other 3 are among the failures below ([record](spikes/data-model.md)).

Removed by work on the view's shape: panes at different grains (17 worksheets), percent of total (11), a table-calc field (11), Measure Names with Measure Values (6 of 10), the generated count of rows (3) and a disaggregated measure that was a generated coordinate. Tableau's summary data is a union over layers: panes at different grains give a row set per grain, and two layers drawing one measure list each mark twice. The query reproduces that table and marks each row with its grain. Proven on three samples, every rule with a violation that fails: the union of grains (7 worksheets), percent of total (7), layer copies (4), a table calc's partition and order (6), the Measure Values unpivot (2). A belief held since the first design, that a table calc shown as a discrete header does not partition the others, is now proven on 4 worksheets ([record](spikes/view-shape.md)).

Removed by further work on filters: top N as a construct (5 worksheets; what is left of it is named above, and no worksheet with a top N plans yet, so the rule is tested synthetically and by a count: the ten values Tableau shows across three worksheets are ranks 1 to 10 of the generated ranking) and the filter of a Viz in Tooltip (1 worksheet, which passes; keeping no row fails it). The same work captured six states of one sample with context filters set, which is the proof of a FIXED value under a context filter that the data-model work lacked ([calculations](architecture.md#tableaus-order-of-operations-is-the-contract)), and counted what filter controls and actions can change for [interaction](interaction.md). Later work proved what a viewer does with filters, before any of it becomes a slot ([record](spikes/filters.md#third-pass-selections-control-domains-l5)): a filter action's selection in 19 captured states of four dashboards (168 of 168 worksheet-states), and what a filter control lists in 99 of 99 control-states of two samples. With Measure Names planned, and `ATTR` of a conditional value written as the other conditional aggregates are, all 15 worksheets that switch to the query form of a FIXED value under a context filter are gated and pass in all six such states (90 of 90).

Removed by later work on functions: a true-or-false column that some grain of a view lacks (6 worksheets, 3 with nothing else in the way). The union carries the column as its integer code and the final projection turns it back; the 3 pass, and reading the code back with true and false swapped fails exactly those 3.

Removed by further work on the data model: worksheets that read no column (7 worksheets, axis helpers built from constants, planned against the root table for existence only; all 7 pass), a FIXED nested in another (4, computed in the derive step once per distinct combination; all 4 pass, and aggregating over rows instead fails all 4), and a FIXED that a context filter can change, where it is a table-scoped value inside an aggregate's condition (1 of 3). That last one passed in the saved state without proving anything, because its context filter removes no row there; the proof came with the filters' captures of other states (above). A query across a relationship is built behind a flag and has no worksheet to prove it. Every query now has a time limit ([validation](validation.md)).

Removed by later work on the view: Measure Names without Measure Values (4 worksheets, a union over the layers; all 4 pass and a violation fails all 4), a full range on a fixed date part (2, behind a guard that refuses when a member is missing; both pass and a shifted range fails both), and a filter on a table calc as a construct (built and run live; its 3 worksheets keep other blockers). Text order stays blocked, with the collation evidence in the record.

Removed by work on sorting: table-calculation sort refusals for constant partitions, supported nested shelf sorts, and manual member order, including a field's default order where the view does not sort it. The initial 300-workbook census gained 18 offline plans: 3 with only a constant partition, 5 field defaults with manual member order, and 10 explicit manual orders. Five more planned by these rules, 4 by nested shelf sorts and 1 by a computed sort across partitions, and passed G1 live, but `domainCompletion` refuses them again: a constant partition dimension had hidden a completed domain of two dimensions on rows, and their data holds every combination of those members, so completion added no row there and the passes do not show that it never does. For the same reason the rule refuses 2 worksheets, with no capture, that planned before these rules, so the census nets 16. A computed sort across partitions orders by an aggregate at the addressing level, before a hide filter. On the census worksheet that planned by it, the mark-level deviation changed the query but not the held order. One sample worksheet (`drill`) tells the two levels apart by computation: its capture is what the addressing-level order over a completed domain gives, and what an order at the mark cannot give with or without the completed domain. No live run of a planned worksheet tells them apart. The one worksheet that could needs domain completion; it now plans with a check at query time that its result already holds every combination of the completed dimensions' members, and is held at run as `domainCompletionNeeded` where it does not ([architecture](architecture.md#the-shape-of-the-result)). Over panes at different grains the calculation still blocks as `domainCompletion`.

**No judged worksheet fails the gate now, and one thing on the way here is worth keeping in mind.** Before this work 8 worksheets failed, none on a value: each lacked a column or rows that Tableau has, because a field on the view had become neither a result column nor a blocker (a parameter shown on the view; Measure Names without Measure Values) or because Tableau lists a mark once per layer. The gate caught every one, and the planner now refuses a plan that would not return a field on the view.

What blocks most now is small and varied, and half of it is residual: coordinates Tableau generates and forecasts are not in the workbook to translate. The rest: computed dimensions over large domains, view sorts over a table calc's addressing, bins, text order. Every blocker is an entry in the planner's registry (`crates/plan/src/blockers.rs`): one per unsupported construct or family of constructs (one family per function, for example), each with a stable name, its diagnostic codes and the file where support would go. The corpus test fails if a blocker is raised that the registry does not hold. Some entries have no instance in the samples and will matter on real portfolios; among them a filter member that contains a double quote (the workbook's escaping of it is unknown, and data with inch marks will hit it), a workbook name that clashes with a name the queries reserve, and a measure that shares a name with a model column. The guide for adding support for a construct is [crates/plan/README.md](../crates/plan/README.md).

### `layerCopies`

A capture lists a layered mark once when its row count equals the number of distinct mark keys,
and once per layer when it equals that number times the layer count. Every captured worksheet of
the public census whose layers sit at one grain was classified so, by its arrangement (the terms
of `listing` in `crates/plan/src/planner/grain.rs`). These are the earlier observations, not a
guarantee that every later capture of an arrangement lists it the same way. The holds below
also apply where an older rule would list a fold once. Individual census observations are
identified by the census's private list.

| Rule | Captured worksheets | Workbooks | Listing |
|---|---:|---:|---|
| R1 | 43 | 10 | Once: one measure on every layer, under a header, no continuous or card dimension, subject to the line-and-symbol hold below |
| R1b | 11 | 7 | Once: as R1 over a continuous dimension, with no header |
| R2 | 4 | 4 | Once: as R1, with dimensions on the cards only on colour, subject to the same hold |
| R5 | 79 | 16 | Once: different measures under a header that is not a date truncation; one fold with a chained quick percent of total contradicted this (8 rows, 4 distinct) |
| R6 | 5 | 1 | Once: different measures over a continuous dimension that is not a date, Automatic layers drawn alike |
| R3 | 10 (5 folded) | 9 | Once within the shared grain, in a view whose panes are at different grains |
| R4 | 2 | 2 | Once per layer at the view's grain, with no rows from an empty coarser pane |
| Shared fold | 83 in the original shape; 76 with the holds | 26 in the original shape | Original shape: 69 once, 13 indeterminate, 1 once per layer (quick percent of total). With the holds: 69 once, 7 indeterminate |

The shared-fold count uses the planner's shape check on the frozen 300-workbook census, before
the quick percent-of-total and raw-date holds, joined to saved summaries captured after the
workbooks' publication dates. It includes views already classified by an older arm. The
twice-listed view has quick percent of total; the raw discrete dates are indeterminate. No
otherwise eligible fold shares another continuous shelf measure. Of the 69 once-listings, 25
in eight workbooks depend on the new rule. Among the 27 views that depend on it, one summary
is indeterminate and one is missing. These are saved summaries from Tableau, not a live
check of equivalent state or a rule from Tableau's documentation.
See [the six conditions](architecture.md#the-shape-of-the-result).

In the observed per-layer arrangement (R8), only a later marks card holds a discrete aggregate;
the first holds none. The older arms that check for matching cards retain their subset test.
At one grain, the arm for different measures with a header and continuous dimensions lists
once only when the continuous dimensions are date truncations. This includes unions in which
the drawn layers share their effective dimensions, even if the pane for all layers is coarser.
One fold has a raw continuous dimension and lists twice (722 rows, 361 distinct). Two views
have a continuous date truncation and list once: one in the same workbook (192 distinct
rows) and one in a different workbook (53 distinct rows). Two other twice-listed views
have different arrangements: one has a
discrete header but no continuous dimension (24 rows, 12 distinct); the other has no header
(308 rows, 154 distinct) and is also refused because its marks are not Automatic. When the
drawn layers have distinct grains, the older once-listing for a merged group is unchanged.
Two such views list once, with a raw continuous dimension on another layer (15,080 and 876
distinct rows).
Two other unions list once, and two are indeterminate, with a truncation on another layer.

The older once-listings for folds of two different axis measures, including R5, no longer
answer once if either axis of the fold has quick percent of total. Two observed folds with a
cumulative total followed by percent of total list twice (8 rows, 4 distinct, and 1,586
rows, 793 distinct). Two folds in one workbook have percent of total alone, list once
(three distinct rows each), and keep their earlier refusal. Four other sheets that gain
this cause have no saved summary. The hold on a single percent of total is caution, not
an observed double listing. The shared-fold rule refuses a quick percent of total on either
axis for the same reason. Older specific refusals take precedence. A repeated axis measure
is unchanged.

The line-and-symbol hold replaces an older `Once` only in R1 and R2: two layers at the view's
grain draw a line and circles or shapes on the same ordinary axis measure. An additional
measure on the opposite shelf is not a layer axis. The shelf opposite the folded axes has
a raw or date-part discrete header; neither shelf has a date truncation or continuous
dimension. Three saved summaries list twice: a fold with no marks-card dimension (12 rows,
6 distinct), another with a colour dimension (24 rows, 12 distinct), and a third with a
colour dimension and a table calculation on the repeated measure (60 rows, 30 distinct).
The first two were planned; the third already lacked a plan because of its table-calculation
text order. No summary establishes a once-listing under a discrete date part: the two nearest
cases in one workbook list twice (96 rows, 48 distinct each) but are already refused by R8.
Including date-part headers changes no real plan in the probe. No worksheet exercises the
older, unverified once-listing for a line with symbols under a raw header in R5 or a
date-truncation header in R1/R2.

The pinned-sample test caught an earlier, broader hold. A fold in `drill` has a raw continuous
date, no header and Detail on the cards. It lists once (four rows, all distinct) and passed
both recorded live checks at the pinned state. It keeps its plan, as does a fold with a raw
continuous date-time, no header and no saved summary. No worksheet known to list once is
refused by the narrowed hold.

For comparison, the broader **public census** summary cohort at one grain or over a coarser
pane counts mark types named in the workbook, not marks rendered from Automatic, and
excludes views with Measure Names or Measure Values on the layers. Its counts are not the
number of worksheets this hold applies to:

| Shelf dimensions | Twice | Once | Indeterminate |
|---|---:|---:|---:|
| At least one, all raw | 8 in 7 workbooks | 0 | 2 in 1 workbook |
| A date part or truncation | 0 | 8 in 3 workbooks | 5 in 1 workbook |
| None | 0 | 2 in 1 workbook | 0 |

All eight dated once-listings have a continuous date truncation and no header. Seven draw
different measures; one repeats its axis measure.

This is not a rule that raw shelves always list twice. Six excluded worksheets in two
workbooks (five in one and one in the other) have Measure Values on both axes and list
once. All have Measure Names on the line's path and the circles' colour. Another worksheet
with Measure Values on both axes lists twice (72 rows, 36 distinct), with Measure Names on
both layers' colour. These seven keep an older refusal. Six more excluded worksheets, with
Measure Values on one axis, also list once: two in one workbook plan with separate row
sets for their layers, three in another are refused as `dynamicFixed`, and one in a third
keeps older refusals.

The shared-fold rule refuses any fold that pairs circles or shapes with either a line or an
Automatic mark that the planner does not infer as bars. Seven public worksheets with a saved
summary reach the rule and pair a drawn line with circles or shapes: two have a named line
and five have an Automatic layer drawn as a line. All seven list twice: six repeat every
row, and the remaining summary has 147 rows and repeats 72 of 75 distinct rows. Earlier
conditions already refuse all seven. No saved
summary exists for a fold that only the mark condition refuses. In particular, Automatic
drawn as a line over a continuous date part or under an innermost discrete aggregate of a
date is refused without a saved summary either way. The holds are tested with invented
workbooks. None of the 22 newly planned worksheets pairs a named or drawn line with circles
or shapes, or has a quick percent of total on either axis.
These shared-fold findings compare saved summaries.

One paired run on Fabric on 2026-12-24 compared `main` as of pull request #103 with the
build that adds the shared-fold rule, on eight workbooks. Of the 22 newly planned worksheets,
20 returned the saved rows with each shelf key once. Guards on the sort of a table calculation
refused the other two at run: one sorts by a measure whose values tie or are null, the other
by a measure with a null value or by tied marks with a null member.

- Seven passed the row comparison, the live data comparison and the comparison of drawn data
  points. The appearance comparison gave no verdict on any of them. The recorded colours
  suggest that four of them lack a main mark colour ([backlog](backlog.md#drawing-and-layout)).
- Ten are not established as correct: the two refused; five that fail the appearance
  comparison (axes on three, guide colours on one, mark and guide colours on one); two whose
  saved data has columns the row comparison cannot map; and one whose drawing could not be
  compared.
- Five passed the row comparison against captures that do not establish their filters. Three
  of them fail the appearance comparison, and the other two have no verdict from it.

No previously planned worksheet lost its plan. As a check of the comparison itself, two
worksheets were also run with their rows deliberately listed once per layer. Each returned
every row twice and failed only the row count and multiplicity checks.

The run used one capacity and one account on one day, with maps off. It did not cover three
more worksheets whose saved requests change only with maps on; with maps off, both builds
refuse them.

In the 300-workbook census with maps off, the shared-fold change takes the count of worksheets
planned without the data from 3,786 to 3,808 of 6,190: 22 gains in seven workbooks and none lost.
A run with the data can refuse some of them when a key repeats or text differs only in case.
The `layerCopies` blocker falls from 275 worksheets in 82 workbooks to 248 in 77, and from
103 to 81 as the sole blocker. Five worksheets lose it but stay refused; 84 stay refused
with changed explanation text only. No previously planned worksheet's own query text changes.

The census findings compare summaries of the saved state; some worksheets also have other
captured states. One of the three worksheets newly refused by the holds on the older rules
was run on Fabric on both builds on 2026-12-24: the published build returned each of 12
distinct rows once where the capture lists 24 rows. The corrected build refuses it, and
the nine surviving worksheets returned the same rows on both builds. The other two were
not run live for those holds. The fold with a raw continuous dimension had already failed
live, as the
[changelog entry of 2026-12-19](../CHANGELOG.md#2026-12-19-grand-totals-layer-copies-panes-at-their-own-grain-header-padding-measure-names-controls-selection-rules-actions-counted-by-worksheet-map-layers-pinned-captures)
records.

A dual axis of two continuous dimensions is not a layered mark: Tableau lists it once per axis,
each axis a grain of its own.

The census of 300 public workbooks before and after these rules, on the code they were built on,
with the pane-grain and sort-measure rules beside them: 182 worksheets that carried
`layerCopies` newly plan in 47 workbooks (147 with a capture; one also needs the sort measure
across grains), and `layerCopies` remains on 262 worksheets (95 as the sole blocker), down from
504 (279). At the merge of 2026-12-19, 190 worksheets in 49 workbooks that carried it on the
previous merge plan, with other rules beside these, and it remains on 262 (99 as the sole
blocker). Each of the deviations `layers-listed-per-layer` and
`merge-layer-copies` changes the result shape of every newly planned worksheet it applies to, or
refuses it through an existing guard; a group merged inside a union of grains (R3) has no listing
deviation, and its proof is its plain G1 pass. Run live against the captures of 33 workbooks, the
147 newly planned worksheets with a capture: 124 pass G1 and 20 fail it, 1 is refused at run by the
sort-ties guard (`calcSortTies`), and 2 are not evaluable, held at run by `caseVariants`, which
reads the staged copy's values. Of the 20, 18 are on two copies of one workbook: Tableau's summary
data lists an aggregate calculation the view does not draw, as a column with no instance, which G1
has no candidate column for (`columnMapping`; the rows and every mapped value agree), and 2 lacked
the rows that padding along a discrete header now adds (`missingGroups`;
[architecture](architecture.md#the-shape-of-the-result)). Every one of the 135 worksheets a
deviation applies to fails under it. The other 12 have none.

### Calculations across relationships (R3)

A row-level calculation over a many side and its adjacent unique tables uses a physical lookup value on the many side. The derive must keep the staged row count and return null for the calculation where a lookup does not match. Offline planning assumes key conditions that require statistics; a run checks those conditions on the staged copy. The synthetic fixture exercises matched and unmatched rows and verifies that a duplicate lookup key fails the derive as `lookupChangedRowCount`. In the rerun of 135 public workbooks against Tableau on 2026-12-20, 23 planned worksheets read a lookup value: 18 passed G1 and 5 were not evaluable. Planned again with this merge's planner on that rerun's staged copies, 12 of them keep the same query, and all 12 passed; the other 11 are refused for their relationship key's collation.

A FIXED or table-scoped window can aggregate that guarded row value. The guard belongs inside the aggregate, so unmatched rows do not contribute a value but still receive their partition's FIXED result. The FIXED dimensions must belong to the many side.

A lookup can also take a FIXED or table-scoped value computed over the one side alone. Its input query reads the one side's staged rows before the join, with raw keys and no model-date holding. A worksheet that reads the value on the one side gets its own model column there; dates written to a model table are still held as usual.

Across two many sides of a unique bridge, the opposite side's FIXED must be on exactly its key to the bridge. The derive reads both staged tables at their bound versions, groups the opposite side by its raw key, and looks up the count and FIXED values through the bridge. Physical column sums reproduce SUM, COUNT and AVG at the join grain. MIN, MAX, COUNTD and ATTR skip unjoined rows without weights. COUNT and COUNTD return zero for an all-null joined group and blank when no joined row exists. A parameterized SUM with a zero ELSE also needs a joined row before its query-time default can return zero. A native measure filtered by the calculation instead tests each root row with the opposite side absent if it has no join match.

| Refusal | Evidence or limit |
|---|---|
| `multipleTables:fanOutChain` | A calculation across two many steps is outside the lookup rule. Legacy queries across model relationships still plan as before. |
| `multipleTables:joinContextFilter` | Context changes both the joined rows and the FIXED before the join count is known. |
| `multipleTables:joinDataSourceFilter` | The bound lookup does not apply data-source filters of the opposite many side or the bridge. |
| `multipleTables:joinDimensionOfOther` | A view or level-of-detail dimension on the opposite many side makes the count depend on the dimension member. |
| `multipleTables:joinDimensionWithNative` | A view or level-of-detail dimension or sort uses the join calculation beside a measure that reads a table independently. No capture establishes the members or values in that combination. |
| `multipleTables:joinFilterOnOther` | A worksheet dimension, measure, set or top-N filter on the opposite side makes the count a query-time value. |
| `multipleTables:joinGrainAggregate` | Only SUM, COUNT, AVG, MIN, MAX, COUNTD and ATTR are covered. |
| `multipleTables:joinGrainAggregate` (COUNT, COUNTD or a SUM with an automatic zero default beside a native measure) | No capture covers an unjoined-only group kept by a measure that reads a table. Table-free aggregates are not native measures. |
| `multipleTables:joinInsideLod` | A FIXED, INCLUDE or EXCLUDE over the join calculation aggregates at a grain other than the view's. |
| `multipleTables:joinLodOfOwn` | A root-side FIXED inside the calculation has no capture establishing its join behavior. |
| `multipleTables:joinNullKey` | A run refuses null keys at either end of either join edge. |
| `multipleTables:joinRowValue` | A value from the opposite many side is not FIXED on exactly its key. |
| `multipleTables:joinThreeTables` | A third many side multiplies the join count again. |
| `multipleTables:joinUnmatched` | A run refuses root rows with no bridge match. Rows that match the bridge but no opposite-side row have weight zero. |
| `multipleTables:keyNotCounted` | A run cannot establish the rule if the statistics omit a needed relationship key. |
| `multipleTables:lookupAggregate` | Only SUM, AVG, MIN, MAX, COUNT and COUNTD of the lookup value are covered. |
| `multipleTables:lookupOfMixedLod` | A FIXED input of the lookup reads both the many and one sides. It cannot be computed on the one side alone. |
| `multipleTables:manyToMany` | A duplicate on the proposed one side can multiply rows. A lookup is not equivalent to that join. |
| `multipleTables:nullTest` | A calculation that tests the one-side value for null with unmatched rows is outside the proven form. |
| `multipleTables:relationshipSettings` | Unrecognized relationship settings or a unique-key assertion contradicted by the data are outside the rule. |
| `multipleTables:unmatchedDimension` | A lookup used as a dimension, filter or sort needs full matching; the treatment of unmatched or null keys in that role is not covered. A FIXED over a lookup also cannot partition by a one-side dimension. |
| `multipleTables:unmatchedMembers` | A worksheet grouped by one-side members not reached from the many side needs a full-domain capture. |

### A constant axis at a finer pane grain

Saved Tableau summaries distinguish keeping a finer pane's axis constant on its own
rows from also filling it on coarser rows. The new rule covers only a user aggregate
written as `MIN` of one numeric literal, with parentheses and one unary minus allowed.
It reads no field or parameter, has no quick table calculation, and no sort reads it
directly or through a calculation. A view sorted by a table calculation whose own
addressing is sorted by the constant is refused too. A table calculation that the panes
draw, other than a total such as a percent of total, is refused at different pane grains
by its own rule. The fine pane draws the constant axis, the coarse pane does not, and the
effective fine keys properly contain the coarse keys. No added key is Measure Names or was
set apart by concatenation. An empty coarse grain must have a field on its own marks card.
Each pane keeps its keys and rows; the constant is null
outside the grain that draws it.

An older rule decides first where the coarser pane has keys and an added key reads a
column that they do not: it leaves every measure of the finer pane blank there. This rule
decides where the coarser grain is empty, and where the added keys are not known to read
more than the coarser keys do. There, a constant `MIN` that a sort reads stays refused.
Established fills and independent refusals do not change. A view sorted directly by
a constant such as `AVG(0)` that only some panes draw is refused rather than leaving
it blank on other panes' rows. A saved Tableau summary filled the constant on all
5,000 rows of one worksheet where the app left 4,000 empty, and an earlier live value
check failed there. One saved state does not establish a rule for filling it.

The evidence is which rows hold the constant in saved summaries. Thirteen worksheets in
six workbooks show it blank on the coarser rows in all 34 of their saved states; eleven of
them newly plan, and two stay refused for a level-of-detail value finer than the view.
Twenty-four more worksheets in two workbooks, across related tables, show the same in all
34 of theirs, and all newly plan. The states are repeated observations of those worksheets,
not independent shapes. In all 35 newly planned worksheets (of which at most 16 can plan
with their data) each coarser row has one finer row. Three other worksheets show the same
blank where a coarser row has several finer rows; this change plans none of them. Seven
observed constant `SUM` axes are blank too, but that form is not admitted. A field-dependent
calculation on a card alone, and an empty coarse grain whose pane has no field on its own
card, are outside the rule.

On the maps-off census for the constant-axis change, 35 more worksheets were planned
without the data (3,808 to 3,843), with at most 16 able to plan live. The other 19
need a one-side key that repeats in staged
data; the census lacks those counts. The saved summaries are not a live verdict. In one
live window those 16 planned and their query rows matched the saved ones, four of them
without a check in an app; the other 19 were refused on both builds.
The rule does not establish drawing or appearance, and a capture that does not
establish the worksheet's state cannot prove the answer at opening.

## What blocks the visual path, by construct

The assembler emits each worksheet on the most specific layer of the component library that fits it, or as a visible placeholder that names what blocks it (`rayfin-migrate assemble`; the corpus test asserts these counts). Of the 112 worksheets it emits across the 8 samples, 96 land on the chart grammar (86%), 8 on a composite (7%) and 8 on a placeholder (7%). The composite is `ValueCard`, the first component promoted from the pattern index: a single-value card that recurs in two workbooks ([record](spikes/reuse-loop.md)). The level-of-detail sample is emitted with no placeholder and passes gates G6, G4b and G4a against Tableau.

| Blocking construct | Occurrences |
|---|---:|
| Filter controls | 21 |
| Parameter controls | 14 |
| Channels the library cannot express yet | 4 |
| Whole sheets with no visual plan (maps) | 4 |
| Images that are not in the workbook's package | 4 |
| Measure Names on colour with no Measure Values on a shelf | 4 |
| Legends the library cannot express yet | 2 |
| A mark type | 1 |

Controls are the largest group: they need the interaction state (parameters, filters and actions), which is the next phase. Beyond placeholders, the first corpus run found defects in the component library (null measures drawn as points on dual-axis layers, a null legend entry, a mark with a null colour dropped, three charts in one sample failing inside Vega, nested headers drawn as one level); all are fixed. The gates then stopped passing on missing data, and a second colour field, which had been dropped without a diagnostic, became a placeholder: by worksheet 68 now pass G4a, none fails and 44 cannot be evaluated (37 are not charts, 5 have no captured data, 2 have no description from Tableau), and G4b checks header levels ([record](spikes/assembler.md#corpus)). A second pass on coverage then removed 16 worksheet placeholders and every dashboard-object placeholder: navigation and show-and-hide buttons (31 zones), reference lines and bands (13 worksheets), the workbook's palettes and ramps (8), and a colour by several fields; tooltip text, label text and styled titles are drawn. By worksheet **85 now pass G4a, none fails and 27 cannot be evaluated** (17 are not charts, 7 have no captured data, 3 have no description from Tableau). 20 worksheets moved out of "not a chart": 17 to a pass, and 3 that are now drawn and honestly not evaluable. What a setting costs when it is read and not drawn exactly is counted per diagnostic; the largest are mark size (96, no evidence for the mapping from Tableau's size to pixels), text styles inside tooltips and labels (114) and Tableau's default tooltip (32, its field order is not known). A third pass drew Measure Values (9 of 13 worksheets: text tables and charts) and bound the layers of a union of grains by the grain column, drew tooltips as HTML with their styles, and built the fallback for worksheets Tableau cannot describe. By worksheet **94 now pass G4a, none fails and 18 cannot be evaluated** (8 are not charts, 7 have no captured data, 3 have no description from Tableau and carry the fallback, their points agreeing with Tableau's rows). It also fixed a false pass: one sample drew its layer copies twice. Every title, text run or tooltip drawn in the library's base style for a setting the workbook leaves unset is now counted (145). What remains outside placeholders: fields and parameters in titles, the field labels above header bands, label text styles (41), Tableau's default tooltip (32), and mark size. The census then drove two more passes on coverage (parameter and filter controls, Measure Values from one member rule, dashboard objects, legends and channels): on the samples 100 worksheets land on the grammar, 8 on a composite and 4 on a placeholder; by worksheet 98 pass G4a, none fails and 14 cannot be evaluated; 15 of 22 dashboards pass G4b, where 10 did ([record](spikes/visual-coverage.md#the-answer-in-numbers)).

**What the gates do not see.** A similarity score over screenshots, run by hand on the two samples whose apps pass every gate, gave 0.46 and 0.52 for the whole dashboard. The differences are plain to a viewer and outside what G4a and G4b compare: fonts (the browser's serif fallback, bold lost), axis tick formats, date header labels, the spacing of panes, the position of marks within a date bin, line markers. An evidence capture read from the rendered Tableau view now holds what a gate needs to check most of them (text styles, legends, controls, axes and headers, mark colours, tooltips), with a comparison for each, now gate G4c (rendered fidelity; the similarity score is reviewer evidence) ([validation](validation.md#gates), [record](spikes/oracle-evidence.md)). This is the largest known gap between "every gate passes" and "as close as possible to the original".

**Rendered fidelity (G4c), first run on the 8 samples.** Of 237 zones, 124 pass, 100 fail and 13 cannot be evaluated; every sample with evidence fails the gate, as it should today. By check, pass / fail / not evaluable: text 183 / 20 / 0; legends 2 / 7 / 0; controls 0 / 29 / 0 (all placeholders until the interaction phase draws them); axes 58 / 32 / 15, of which 21 fail on the tick sequence (how many ticks, where an axis starts, an axis shared by several panes); tooltips 50 / 37 / 18. The fixes made with the gate open took text failures from 70 to 20, axes from 48 to 26 under the first, tolerant comparison, and tooltips from 53 to 37: fonts (a measured open substitute, bundled), Tableau's default styles by kind, its default tooltip, its automatic tick format and date-part header names. G4a and G4b are unchanged by the gate, worksheet by worksheet and dashboard by dashboard. A title's size changed in a generated app fails G4c and nothing else ([record](spikes/visual-fidelity.md)). **With the evidence made sound** (both sides' marks counted on a screenshot of the marks alone, axes compared one by one, single-value cards reporting what they draw): of 237 zones, 87 pass, 140 fail and 10 cannot be evaluated. Text 181 / 22 / 0 (two headings that wrap where Tableau's do not); axes 67 / 30 / 8 (two false failures removed: an axis drawn as image tiles, now not evaluable, and ticks read out of screen order; eight single-value cards now evaluated); tooltips 56 / 37 / 12; mark colours 41 / 50 / 14, 44 of the failures on a hue; guide colours 23 / 68 / 14, all greys; mark geometry 15 / 35 / 55 (zones failing on bar thickness 30, line width 4, markers 3; not evaluable where no mark colour has a measured shape on both sides); legends and controls unchanged. Two captures of the same Tableau view through the whole gate: no failure on any check. A palette colour, a line width, markers or a gridline colour changed in a generated app each fail G4c on that zone; G4a and G4b outcomes are unmoved. Not judged by any gate yet: the size and shape of points, formatted mark labels, near shades within ΔE 5, and what the other composites (maps, trend cards: 7 zones) draw ([record](spikes/oracle-evidence.md#round-4-the-evidence-contract-end-to-end)). **The next pass** leaves the zone tally at 87 / 140 / 10; mark geometry moves to 14 / 36 / 55 (measured with the lower quartile of ink thickness, and markers compared only between line-like marks; one zone moves from pass to fail). Controls are compared in full (mode, members and selection, readouts, the shown value) once the app's control components report them; until then the 29 control zones fail as before. G4a and G4b are unchanged. Two Tableau captures through the comparisons still give no false failure; a capture at another window size moves only the dashboard that sizes itself to the window, and one at another device scale factor moves colours (so G4c refuses them) and tooltip samples, not the DOM checks ([record](spikes/oracle-evidence.md#round-5-breadth-controls-the-clock)). **With a tooltip hover plan**, the samples were captured again with per-hover records, and the geometry comparison now needs both readings (the lower quartile and the median of ink thickness) to agree, and is not made where the palettes differ. Against the batch before it, in fixture mode: zones 113 / 111 / 13 become 116 / 112 / 9. Of the 28 tooltip checks left not evaluable before it, 18 are judged again (14 raise nothing, 4 fail as they did before); 10 still cannot be judged because no hover landed on a mark (KPI cards and indicators). Two slider controls stop failing because the new capture reads both readouts. Mark geometry is not evaluated on 20 zones whose mark colours already fail (13 of them passed and 7 failed); every one of those zones still fails on its colours. The markers rule now fails below 0.4 as many markers, not a quarter: the library's lines, nearer Tableau's width, leave more thick joins, and removing a line's markers had stopped failing. This brings back one real failure (Tableau draws 4 markers on a line, the app none) in a zone that fails anyway. Pies and donuts, where Tableau's scene puts every slice at the centre, are now hovered by pixels, and one sample's four donuts went from a false "no tooltip" to agreeing. G2 to G4b are identical, outcome by outcome. A dot plot's point size is still not judged: the four zones that showed it are now missed (see the record).

**Chart fidelity, second pass.** Tableau's automatic tick rule, derived from every axis of a newer
evidence capture (its rectangle and its labels), is the smallest 1, 2 or 5 step that puts at least
40 pixels between ticks; it reproduces 42 of 43 numeric axes, and the library now uses it, after the
author's explicit tick interval and visibility, which were dropped before. Mark geometry follows
rules measured from Tableau's pixels (line width from the mark size, bar thickness as a share of
the band, markers when the workbook asks for them). Numbers and dates are written with the field's
own Tableau format and Tableau's automatic date forms. Gate G2 (formats) is built: the library's
formatter, as the app's query modules call it, must give Tableau's formatted string for every
captured cell. On the 8 samples G2 went from 2,822 of 5,491 cells to 10,279 of 10,488 (6 samples
pass, 1 fails on one custom date field the extractor does not read, 1 is not evaluable). G4c, pass /
fail / not evaluable: axes 58 / 32 / 15 to 62 / 28 / 15, tick-sequence failures 21 to 11; tooltips
50 / 37 / 18 to 60 / 27 / 18; zones 124 / 100 / 13 to 129 / 95 / 13. G4a and G4b are unchanged,
worksheet by worksheet. One zone has one more axis difference, because the app's plot is shorter
than Tableau's. Not done: one axis shared by folded panes, contiguous panes with dividers, nested
and faceted headers, field labels, and marks spread along the days of a date bin
([record](spikes/chart-fidelity.md)).

**Chart fidelity, third pass.** Judged by G4c on the newer capture (axes one by one, mark geometry,
mark and guide colours). A short axis keeps three labelled ticks (a floor on the tick rule); date
axes take a calendar step that puts at least 65 pixels between ticks, at least three intervals and
never finer than the field's level; lines with no size are drawn 2.6 and none under 1.25; labels on
bars, lines and points are black and text marks `#333333`, or the worksheet's own colour; column
headers go above a text table or heat map, Measure Names gets no field label, and a heat map's
squares fill their cell; a custom date bin is read as its truncation; a line's markers take its
colour. On the 8 samples, against the tree before it: zones 93 / 138 / 6 to 95 /
132 / 10; zones failing axes 34 to 20 (tick-sequence differences 30 to 7), mark geometry 35 to 20,
guide colours 72 to 57, mark colours 50 to 47, tooltips 41 to 31; G2 11,149 of 11,149 cells (7
samples pass, 1 not evaluable). G4a and G4b are unchanged. The tick rule as fitted
on the samples gives Tableau's sequence on 101 of 111 automatic axes of 11 public workbooks it was
not fitted to (107 with the floor, which those axes suggested). Not done: one axis for folded
panes, contiguous panes, cut and calendar-like headers, label styles per run
([record](spikes/chart-fidelity.md)).

## The whole run, per workbook

The two tables above count each path by itself. `rayfin-migrate fleet run` joins them: every sample goes from the workbook to a scorecard in one batch, with no one in the loop ([record](spikes/batch-run.md)). On the 8 samples, without deployment:

| | Count |
|---|---:|
| Workbooks that pass every gate that ran | 2 of 8 |
| Workbooks whose generated app builds, lints and passes its own tests (G6) | 8 of 8 |
| Visible worksheets | 113 |
| Planned, and with a generated query in the app | 101, 100 |
| Drawn, and placeholders | 104, 8 |
| Passing every gate that judges them | 86 |
| Failing a gate | 17 |
| Not judged by any gate | 10 |

A workbook fails on its worst part: one sample has all 9 worksheets passing against Tableau and fails on dashboard layout, where filter controls and images are still placeholders. Failed checks are 114 on dashboard layout (G4b, both modes) and 8 on live data; 35 of the 66 placeholders drawn are filter and parameter controls. The speed gate judged nothing in this run, because it needs a deployment.

## A wider census: 300 public workbooks

The 8 samples steered the work until the census, and they are too few to rank what is left. Until a real portfolio's inventory is available, the next best evidence is a census of public workbooks: 300 from Tableau Public, by 253 authors, first published from 2010 to 2026, in 16 file-format versions (7.11 to 18.1), each run offline from a supplied folder through every stage that needs no service, each stage in its own process with a time limit (`cargo xtask census run`, then `cargo xtask census report`; [record](spikes/functions.md#the-census)). Only counts are recorded. The list and the files stay outside the repository, because they are other people's work.

**How it is biased.** Public dashboards are made to be looked at: maps, layered marks, Measure Names and dashboard actions are over-represented, and row-level security is nearly absent (`USERNAME` in 3 workbooks). Tableau Public accepts extracts only, so live and published sources are under-counted, and an enterprise portfolio is the opposite. It is about one workbook per author, where a portfolio repeats a few teams' templates. So the census ranks what authors write in views and calculations well, and says little about data sources and governance.

| Stage | Workbooks that complete it |
|---|---|
| Read, extract, resolve, plan, visual plan, layout | 300 of 300 each; no crash, no time-out |
| A generated app with no placeholder (`assemble --no-gates`) | 26; 273 incomplete, 1 error. After more visual coverage work: **65**; 235 incomplete, 0 errors |
| Wholly migrated: a complete app and every worksheet planned | 5. After more visual coverage work: **13** |

Of 5,784 worksheets, **2,126 are planned without the data and 3,658 are blocked**.
For every census planning count on this page, a run with the data can refuse some
of the planned worksheets when a key repeats or text differs only in case.
Of the workbooks, 14 plan every worksheet, 163 some, 106 none, and 17 have no worksheet.

| What blocks the data path | Area | Workbooks | Worksheets | Sole blocker |
|---|---|---:|---:|---:|
| Measure Names | view | 110 | 514 | 131 |
| Measure Values | view | 73 | 240 | 0 |
| Generated latitude and longitude | maps | 72 | 159 | 0 |
| A filter action across data sources (`selectionFilter:crossjoin`) | filters | 68 | 517 | 190 |
| A sort by a table calculation | view | 55 | 185 | 16 |
| A data source that is not an extract | model | 53 | 320 | 320 |
| Layer copies | view | 52 | 205 | 116 |
| A parameter that switches a dimension | parameters | 50 | 413 | 108 |
| The text order of a table calculation | view | 46 | 137 | 31 |
| Several tables in one source | model | 41 | 396 | 114 |
| Generated geometry (filled maps) | maps | 40 | 98 | 1 |
| Groups | model | 36 | 332 | 63 |
| Nested level-of-detail expressions | model | 34 | 212 | 46 |
| The first function (`STR`) | functions | 24 | 100 | 25 |

| What leaves an app incomplete | Workbooks | Count | After more visual coverage work: workbooks / count |
|---|---:|---:|---:|
| Filter controls | 137 | 752 | 117 / 526 |
| Drawing Measure Values | 135 | 619 | 61 / 220 |
| Parameter controls | 117 | 371 | 0 |
| A channel the library does not draw | 114 | 253 | 90 / 183 |
| A sheet that is not drawn (maps: 84 workbooks, 184 worksheets) | 88 | 190 | 89 / 191 |
| Dashboard objects | 84 | 464 | 66 / 293 |
| Legends | 82 | 175 | 61 / 121 |
| Mark types | 63 | 131 | 64 / 132 |
| Reference lines | 35 | 76 | 35 / 76 |
| Images not in the package | 5 | 22 | 5 / 22 |

**After more visual coverage work** ([record](spikes/visual-coverage.md)), with the census assembling on the offline data plan as a run does: 65 apps are complete (26 before) and 13 workbooks are wholly migrated, a complete app with every worksheet planned (5 before; 15 workbooks plan every worksheet). Every parameter control is drawn and wired. What blocks the rest is mostly the data path: of the 526 filter controls left, 446 are on worksheets that do not plan, so there is no filter input to wire them to, 51 are in workbooks with no data plan and 23 on queries that do not read the filter; a filter control drawn and not wired counts as a placeholder. Measure Values is drawn from one member rule that both paths read (`SemanticModel::measure_members`); what is left of it is Measure Names on layers whose measures are not established (119) and on the path (64). Maps, buttons and web pages, channels and legends make up most of the rest. A sheet that draws but leaves out a part a viewer sees (a row of totals) counts as incomplete too (an omission): totals are the first, on 102 sheets in 27 apps of the census, which takes 4 apps from complete to incomplete (61 complete; wholly migrated unchanged at 13).

**What it changes.**

- The portfolio is blocked in the view, model, filters and parameters areas and in the visual path's controls, not in functions: the first function is the 21st entry.
- Maps are in 84 of 300 workbooks. They were treated as residual on the evidence of the samples; they are now an area of work of their own.
  - **Assumed, behind `--experimental-maps`: map layers placed at different points are listed apart** (`MAKEPOINT` of different arguments on layers of one grouping: each layer's marks at its own point, a grain each; [record](spikes/maps.md#makepoint-and-makeline-34-census-worksheets)). It rests on a synthetic fixture, Tableau's description of such views and the summary data of two captured layered sheets (one row per layer of one grouping, each at its own point), not on a G1 pass: it is unproven until a capture of a layered map with different points passes G1 and fails under the deviation `layer-points-shared`.
  - **Assumed, behind `--experimental-maps`: a finer layer's point is empty on a coarser layer's rows** (a layer's `COLLECT`, its point or geometry, in the coarser-pane rule; [record](spikes/maps.md#makepoint-and-makeline-34-census-worksheets)). Seen for points in the summary data of nine layered sheets of two captured public workbooks, not for a spatial file's geometry; the column itself is not compared (G1 leaves spatial columns out).
- Constructs the samples have no instance of are common: sets (75 workbooks), a week that starts on Monday (73), context filters (46), top N (36), blends (28). Relative dates are moderate (8) and fiscal calendars rare (3).
- 279 of 300 workbooks use only extracts, 182 have a source of several tables (61 by relationships, 30 by joins, 10 by unions), 28 blend, 21 have a live connection.
- Reading the XML held up: one guess was wrong (the anchor of a relative-date filter, and a second form written by version 18.1), found by the census and fixed.
- **Parameter rules, rerun on the same 300.** Its rules ([record](spikes/parameters.md#the-census-lane-parameters-in-public-workbooks): a filter condition computed in the query, a condition compared with `TRUE`, and a level-of-detail value a parameter picks) and the reader of a real parameter saved with a bare point, plan 2,205 worksheets without the data where the tree before them, after the shared filters were read, plans 2,102 (+103, none lost, compared worksheet by worksheet in two runs; 21 workbooks gain, 106 plan none). "A parameter that switches a dimension" falls from 50 workbooks, 415 worksheets, 114 as sole blocker to 38, 246, 70; a parameter's row expression inside an aggregate from 27, 222, 86 to 24, 151, 71; an unreadable parameter value (16 workbooks, 108 worksheets) is gone: it was one cause. The rest of the first is mostly not a switch of dimensions: a value of more than 16 parameter values, or of an open domain, used as a dimension, and a boolean dimension that can be null (80 worksheets). 74 workbooks hold 723 parameter actions, which scenarios used to drop silently. Gated against Tableau on six public workbooks in every scenario: 57 newly planned worksheets, 55 pass, and the 2 that fail are a layered view (a rule of the view's shape, not a parameter's). The same runs judge every worksheet of those workbooks, and 21 worksheets that the earlier tree already planned fail in every scenario, with the same query text there: 2 are a union of grains that keys a pane's columns on the physical column where two fields share one (a rule of the view's shape), 1 sums a calculation that is constant per row where Tableau shows the constant, and 18 in two workbooks are not diagnosed yet. They are planned and wrong today, found only because the whole run was reported.

**How much reuse to expect.** `fleet organize` over the same 300 workbooks gives the first number of its kind ([record](spikes/organize.md#1-how-much-reuse-to-expect-the-coverage-curve)). Of 5,233 worksheets on dashboards, 4,287 are drawable today, in 620 coarse shapes. If the N most frequent coarse shapes were components, they would draw:

| N | 1 | 5 | 10 | 20 | 50 |
|---|---:|---:|---:|---:|---:|
| Share of all worksheets | 12.9% | 23.2% | 29.4% | 38.2% | 51.7% |
| Share of drawable worksheets | 15.7% | 28.3% | 35.9% | 46.7% | 63.1% |

The first shape is the single-value card, the one component promoted so far: 673 worksheets in 113 workbooks. By exact structure the 50 most frequent shapes draw 20% (1,985 shapes), so components have to be matched at the coarse level and parameterised, as `ValueCard` is. These workbooks come from 253 authors; a portfolio made by a few teams from shared templates should repeat more, and the same corpus has almost no copies (2 near-duplicate pairs, no exact copy) where a real portfolio has many. Shared data is rare here for the same reason: 4 clusters of 2 workbooks.

A rule built for a construct the samples do not hold is gated against Tableau on public workbooks that use it, kept outside the repository like the census; where none can be gated, the rule is marked as assumed.

## The first waves: right and wrong on workbooks no rule was tuned on

Every rule was written against the 8 samples, so their gates say little about the next workbook. Three waves of the wave plan over the public census (15 public workbooks; the first tier, which the tool calls wholly ready, and two waves of the second) went through `fleet run` end to end against Tableau: the published view captured, the data staged and modelled on Fabric, G1 on every worksheet, the app assembled and gated ([record](spikes/waves.md)). *Ready* is `fleet organize`'s word: the worksheet plans, has a query and is drawn, judged from the workbook alone.

| Of 227 worksheets the tool called ready | Count |
|---|---:|
| Pass G1 | 185 |
| **Planned and wrong (G1 fails)** | **23** |
| Planned, and the query is refused by Fabric | 11 |
| Not judged (the capture cannot reach the worksheet) | 4 |
| Blocked at run by what only the data shows | 4 |

**Of the 208 that G1 judged, 89% are right.** On the samples the same figure is 100%, which is what tuning on them means. G1 caught every wrong one; no other gate would have. One sample ran in the third wave as a control and passed 23 of 23. Two of the workbooks were rerun independently and gave the same rows per worksheet.

| Cause | Worksheets | Area |
|---|---:|---|
| Layers at one grain drawing different measures: Tableau lists a mark once per layer, the plan once | 15 | view |
| Layers drawing the same measure, planned as copies: Tableau lists a mark once. This falsifies the layer-copies rule as it stands | 7 | view |
| A copy of a dimension on one pane of a view with panes at different grains: filled on every pane | 1 | view |
| Measure Values with one member: a union of one table, which the engine refuses (not silent) | 11 | view |
| Worksheets only on dashboards the published view does not open | 4 | oracle |
| Text values that differ only in case, seen at staging | 4 | data |

**What it changes.** A rule read from a few samples and applied silently everywhere is how a planned worksheet comes out wrong. Where the evidence for a rule covers one arrangement, the planner must plan that arrangement and block the others by name, and the rule is then settled against Tableau on public workbooks. A blocked worksheet is a known cost; a wrong one is the failure the gates exist to prevent. The same wave count is the measure every later piece of work is steered by: the share of ready worksheets that are right, and the share of worksheets that are ready.

**No workbook's run passed.** 11 of 16 have a worksheet that does not plan or a placeholder; the other 5 fail only checks of the rendered app (zones not rendered, mark colours, tooltips, controls). The 16 runs took 3 h 57 min one after another: the data path on Fabric 51%, the generated app's own checks 28%, the install 10%, the live gates 7%. Finding each published view and running the captures were done by hand; a wave now runs from its manifest alone ([architecture](architecture.md#batch-runs-and-the-portfolio-summary)).

**What work on the view's shape did with it.** Every layered or cross-grain arrangement that Tableau has not shown is now blocked by name, and the arrangements it has shown are planned ([record](spikes/view-shape.md)). Measured on the 16 wave workbooks, where the answer is known for every worksheet G1 judged (457 worksheets, those not called ready included):

| G1 on those workbooks before | Still planned | Now blocked |
|---|---:|---:|
| Pass | 321 | **0** |
| Fail | 1 (its query changed; it passes run again) | **48** |
| Refused by Fabric (the union of one) | 11 (the union is gone) | 0 |

Four more worksheets of those runs had failed for a fault of the machine and pass when run again; they are still planned.

No worksheet that was right is lost and every worksheet that was wrong is blocked or fixed. Across the 300 public workbooks, 2,239 worksheets are planned without the data (2,326 before): 220 are blocked (175 layered, 43 across grains, 2 on Measure Names) and 133 newly plan, of which 74 pass G1 on six public workbooks with none failing, 50 are a republished copy with identical queries, 6 are assumed and 3 could not be judged. One workbook leaves the set that plans every worksheet: its blocked worksheet fails G1. Two checks follow from this and now gate every change to the planner: the census compared with main's worksheet by worksheet, and the plans compared with these G1 outcomes (a worksheet that passes may not become blocked, and one that fails may not stay planned unchanged, without a stated reason).

## Experiments

| # | Question | Result |
|---|---|---|
| E1 | Can Tableau be used as a scripted oracle without REST credentials or an LLM? | Yes. Headless Edge plus the Embedding API captured 107 of 116 worksheets across the 8 samples with no errors, in 5 to 31 s per workbook (the other 9 were unreachable: 8 in a workbook published only as a story, 1 on no dashboard): native values, formatted strings, exact field identifiers, dashboard size and zone rectangles. Parameter changes and mark selections work, about 5 s per state. One gap: sheets published only inside a story return nothing. |
| E2 | Can table calcs be expressed in DAX over a query's result table? | Yes. DAX window functions work when partition columns come from the model. For computed columns the engine rejects `PARTITIONBY`; a `FILTER` form works everywhere and gave identical numbers. |
| E3 | Can several worksheets share one request? | Not yet in the app. The JSON endpoint refuses several `EVALUATE` statements; the Arrow endpoint returns one stream per statement. The library reads every stream of an answer itself, and the planner writes a request plan (101 queries, 80 fused, 21 requests on the samples); the app does not send requests yet, so today each worksheet is one call ([fusion](spikes/fusion.md)). |
| E4 | Can a query group by an expression with no model column behind it? | Yes, for one computed dimension. A `GENERATE` + `TREATAS` pattern matched ground truth on 1.6M rows, including a distinct count across merged members. Several computed dimensions on one sheet are a design, not yet run ([Computed dimensions](architecture.md#computed-dimensions)). |
| E5 | What constructs does the corpus contain? | The [corpus census](#corpus-census) above. |
| E7 | Which Rust crates exist for the parts? | `hyperdb-api` reads `.hyper` files but needs the `hyperd` executable at run time; `chromiumoxide`, `wry`, `github-copilot-sdk` and `vl-convert-rs` are available. |
| E8 | Does Tableau expose what it actually drew? | Yes. `getVisualSpecificationAsync` returned the resolved mark type per pane, the field bound to each channel (color, size, label, tooltip, detail, shape, geometry) and the row and column fields for 104 of 107 worksheets. Sheets the XML marks "Automatic" come back as `line`, `bar` and so on. Three sheets fail with an internal Tableau error. |
| E9 | What do the candidate DAX forms cost? (1.64M-row Import table, REST endpoint) | Every request has a floor of about 0.9 s before any engine work. Above the floor: a day dimension from a physical column +0.1 s, computed at query time from a timestamp +2.9 s. A running total over a 4,277-row result: window functions +0.5 s, the `FILTER` form +8.2 s (it is quadratic; at 333 rows both are negligible). Eight single-value cards: 7.5 s as sequential requests, 1.1 s in parallel, 0.9 s fused into one query. |
| E11 | What does an idiomatic Rayfin analytics app look like, and what does building one need? | The `universal-app` template (npm workspaces, React, Vite) with the `connectors`, `analytics` and `visuals` packs and in-repo agent skills. Building needs Node; build time is measured in [app-build-deploy](spikes/app-build-deploy.md). |
| E12 | How much repetition is there to deduplicate, and can it be found mechanically? | Fingerprints with field names abstracted away: 104 worksheets → 67 structural shapes and 50 coarse shapes; 70% of sheets share a coarse shape with another. 199 calcs → 121 templates; 53% of calcs share a template, the largest 20 times. Indexing workbooks one at a time gives the same index as all at once. |
