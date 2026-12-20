# Performance design

Speed is a design input, not a check at the end (D13 in [architecture.md](architecture.md#2-design-decisions)). This document covers the target, where the time goes, the levers, the query forms the emitters may produce, and how all of it is enforced. Measurements are from experiment E9 ([evidence.md](evidence.md#experiments)).

Terms:

- The **request floor** is what a trivial query costs end to end, before the engine does any work.
- **Engine time** is a query's time above the request floor.
- A **fused query** serves several worksheets of one dashboard that share a table, filters and inputs with one request ([fusion](spikes/fusion.md)).
- A **gate** is a pass/fail check with a numeric diff; G5 is the speed gate ([validation.md](validation.md#gates)).

**Capacity.** Every timing here was measured on an F8 capacity unless it says otherwise; none has been repeated on a larger SKU.

## Target

The migrated app is at least as fast as the Tableau original on load and on every interaction, and faster where the platform allows; G5 checks it ([validation.md](validation.md#gates)).

## Where the time goes

For one view:

```
time ≈ first-load chain + (request waves × request floor) + slowest query's engine time + render
```

- The **request floor** on the public Power BI REST endpoint is about 0.9 s (E9), reproduced by the tool's own client on a Direct Lake model at a median of 0.87 s ([record](spikes/model-and-dax.md)). **On the deployed connector the floor is about 0.4 s**: a median of 0.38 s (p10 0.33, p90 0.46) against 0.93 s for the REST endpoint in the same minutes, and 0.35 and 0.39 s in a later rerun ([record](spikes/connector-path.md)).
- A view cannot answer faster than one floor. No interaction has been timed yet.
- Engine time is what the model and the DAX forms control. E9 shows the range: the same result costs +0.1 s or +2.9 s, +0.5 s or +8.2 s, depending on the form.
- **Idle cost.** Measured from one machine: the first query after five idle minutes took 1.75 s against 0.87 s warm through the REST endpoint, and about 6 s in one observation after a longer idle period; the first query after a deployment took 0.8 to 1.3 s. Through the deployed connector, the first load after an idle pause can take several seconds (observed). Nothing in a generated app can remove this; lever 4 is about it.
- **The idle load fails G5.** In the first batch that deployed (two samples), the first load after six or more idle minutes was over G5's 5 s ceiling ([record](spikes/batch-run.md#a-batch-that-deploys)). G5 keeps reporting `idleLoad` as a failure for every deployed app while that holds, and a fleet's owner may accept it by name for their fleet through the accepted-deviations file.
- **The first generated queries are close to the floor.** On the level-of-detail sample the three worksheet queries run at a warm median of 0.81, 1.03 and 1.15 s against a floor of 0.93 s on the same connection. Removing filters for EXCLUDE costs nothing measurable, the INCLUDE iteration about 40 ms and the windowed running sum about 20 ms; the slowest query's extra time is mostly its 1,854-row result as JSON. Both FIXED values are physical columns, so they cost nothing at query time. On a second sample with a table of 1.2M rows, queries with a range filter and a measure filter ran at warm medians of 0.9 to 1.3 s, within about 100 ms of the same queries without the filter ([record](spikes/filters.md)).
- **The request floor is most of the first whole-app load.** The generated app for the level-of-detail sample, drawing three charts from the deployed model through the validation endpoint, loaded in a cold median of 1.48 s in one series of 10 and 1.67 s in another, with warm medians of 1.50 and 1.47 s. The floor in those two series was 0.89 and 1.08 s, so between 60% and 65% of the app's load is one request's fixed cost. The queries cost 0 to 0.32 s above the floor. These numbers do not decide G5: the path is not the deployed connector ([validation](validation.md#gates)). They do say where the time is. Single calls through the deployed connector took 0.4 to 0.7 s once warm ([record](spikes/walking-skeleton.md)).
- **Through the deployed connector, on what can be measured without a person.** The app's production bundle (its own client and session, the deployed connector and model) was timed by one harness, 10 cold and 10 warm loads per series, on the level-of-detail sample. Medians in ms:

  | Series | App cold | App warm | App's slowest warm load |
  |---|---|---|---|
  | 1 | 1,231 | 913 | 976 |
  | 2 | 1,556 | 1,082 | 1,350 |
  | 3 | 1,766 | 1,043 | 1,441 |
  | 4 | 1,054 | 842 | 3,965 |
  | 5 | 1,175 | 769 | 2,673 |
  | 6 | 1,184 | 962 | 1,311 |

  The app's files came from the loopback interface and not from the deployed site, which is behind a sign-in that only a person can pass, so these do not decide G5. Where a cold load goes (series 3, a busy machine): HTML at 66 ms, runtime configuration at 99 ms, scripts at 428 ms (1,389 kB, 441 kB compressed), the first query sent at 440 ms, the last query answered at 1,538 ms, the last chart drawn at 1,766 ms. The cold and warm series start after the connector has answered once, so none of them contains the idle load, which is measured apart from them.
- **The site's hosting is a large part of a first visit.** Loaded from the deployed site, the same production bundle took longer, cold and warm, than from the loopback interface (observed); an app cannot change how the site is served. Splitting Vega into chunks so that the queries leave first sent the first query 0.29 s earlier, drew the last chart no earlier cold and 0.3 s later warm, and was not kept ([record](spikes/connector-path.md#the-site-and-its-host)).
- **The deployed connector, as the library meets it.** The library's data layer handles these in every app: a result of 1,000,000 rows or more is treated as possibly cut and is an error (`truncated`); a 429 is retried up to six times with a capped backoff, at least 75 s in all, while the sheet shows that the service is busy, and then fails as `throttled`; at most three calls are in flight. A filter control's member list (its domain query) is sent in the background: it starts only when no sheet's query waits or runs and none has for 100 ms, one at a time, so a sheet never waits behind it; it counts toward the request limit like any call, one per listed control, and an error (over the 100,000 rows of the validation endpoint, say), a refusal or an empty answer leaves the control listing the members its states name ([record](spikes/filters.md#twelfth-pass-filter-controls-that-list-their-domain)). The library reads the whole answer, every Arrow stream of it, checks it for an error, and reports a guard's refusal as `refused` with the guard's message. A query that returns no rows comes back as a table with its columns and no rows; every deployed run checks both. A real 429 has not been seen in a browser: the validation endpoint never returns one.
- **Limits of the REST endpoint used for validation.** It returns at most 100,000 rows and 15 MB per query, and signals both with a short result inside a successful response. The client turns each into a distinct error, so a truncated result can never be compared as if complete. A worksheet above those limits needs the Arrow endpoint, which returned typed columns with the same sign-in but is not implemented yet.

## Levers

Largest first.

| # | Lever | What the design does | Evidence |
|---|---|---|---|
| 1 | Fewer, parallel requests | One wave per view. Worksheets of a dashboard that read one table under the same filters and inputs are fused into one query, a union of their grains (common for rows of single-value cards); worksheets with the same query and inputs share it. No query waits on another. On the deployed connector, the statements of a wave can go in one call: the connector answers one Arrow stream per `EVALUATE` and the library splits them by statement (`splitArrowAnswer`); the data layer will batch by the planner's request plan. Built in the plan over the samples' dashboards: 80 queries instead of 101 (32 waves at three in flight instead of 41), and 21 requests of several statements ([fusion](spikes/fusion.md)) | 8 cards: 7.5 s sequential, 1.1 s parallel, 0.9 s fused (E9). The tool's client measured 6.8 to 7.0 s sequential and 1.8 s parallel on an F8 capacity: about two floors, not one. A client that opens a new connection for each request pays about 0.6 s more per request ([record](spikes/data-path.md)), which probably explains it, so the generated app must reuse connections; fusion stays the safer of the two. Several statements in one connector call cost one floor up to 10 statements: warm medians 0.39, 0.38 and 0.40 s for 2, 5 and 10 statements against 0.45, 0.70 and 1.41 s as separate calls, 3 in flight ([record](spikes/connector-path.md#several-statements-in-one-request)). Through `executeDaxQueries`, one dashboard's queries as one request: 2,107 ms to 820 ms and 2,331 ms to 833 ms on two samples' first dashboards ([fusion](spikes/fusion.md#what-the-paths-allow)) |
| 2 | Physical model | [Data staging and the semantic model](architecture.md#5-data-staging-and-the-semantic-model): derived columns precomputed, narrow tables, no raw timestamps for grouping, star shape kept, V-Order Delta (sorting and row-group size are unmeasured levers) | Day from a physical column +0.1 s; from a timestamp per query +2.9 s |
| 3 | DAX forms | Only forms on the approved list below | Running total: window +0.5 s, `FILTER` +8.2 s |
| 4 | First paint and cold start | Above-the-fold first. **Tried and rejected:** a bundle split so that queries leave before the chart code has loaded. **Designed, not built:** for models with no row-level security, publish the default-state results with the app, draw from them at once, then revalidate; it is the only lever of the tool's that reaches a first visit and the idle load | The split: first query 0.29 s earlier cold, last chart no earlier, warm 0.3 s slower. Starting the first call from the HTML before the scripts load was simulated and gained nothing measurable: the head start is 0.4 s against seconds of variance |

## The tool's own cost

Not the app's speed but the migration's: a wave of 7 public workbooks without `--deploy` took
4,123 s one at a time and 1,322 s with `--jobs 4` on the same captures (outcomes identical but
for one render that stalled, since retried), 189 s a workbook. Of the steps' time, the data path
is about half (three Spark sessions per workbook, mostly their start, and the wait until the
model's tables can be read), G6 a fifth to a third (the production build the largest part, about half of it the `rayfin env` prebuild, which G6 no longer runs), the
install of the apps' dependencies once per batch or per machine. At that rate a wave of 12 small
workbooks fits in about 40 minutes on one machine. The numbers, their probes and what cuts each
step are in the [batch record](spikes/batch-run.md#where-a-waves-time-goes-and-what-cuts-it).

## Approved query forms

The emitters can only produce these. Adding a form requires a benchmark entry.

| Need | Form | Not allowed |
|---|---|---|
| Group by | `SUMMARIZECOLUMNS` over physical columns | Grouping by an expression when a physical column can exist |
| Conditional aggregate | `CALCULATE(agg, column predicates)` on physical columns | `FILTER` over a whole table; row iteration with `IF` |
| Filter on a column's range | `FILTER(ALL(column), bounds)` as a filter argument: a predicate over one column's values, not over rows | `FILTER` over the fact table |
| Filter on a run of text | The staged rank column filtered directly (the text's dense rank under the declared collation, on the same table as the text): each end's rank read once, `VAR __runEndK = CALCULATE(MIN(rank), REMOVEFILTERS(table), column == end)`, then `CALCULATETABLE(VALUES(column), REMOVEFILTERS(table), FILTER(ALL(rank), bounds))`, so no value's rank is looked up and no join is made; an end with no rank bounds nothing, so the filter keeps a superset, and the guard below raises if any row returns while an end has no rank (a variable of the query's `DEFINE`, evaluated once). A range control's slot carries the rank column, so every state the app renders takes the same form. Planned this way only under a binary collation, the one whose comparison is measured to differ from the model's; under a case-insensitive or ICU tertiary collation the run compares the text, as the range form above. Measured on the scale fixture as the planner writes it (`docs/spikes/scale.md`): at 10M, warm over the floor, 0.14 s against the text form's 2.04 s on a column of 1M members (8,000 kept, the same answer) and 0.35 s against 1.57 s on one of 10,000 | Comparing the text itself under a binary collation, which the model does without case; looking up each value's rank (`CALCULATE(MIN(rank), ALLEXCEPT(table, column))` per member: 1.39 to 1.44 times the text form at 10M on a column of 1M members); `FILTER` over the fact table |
| Measure filter | `FILTER` over the grouped result table variable, after the measures are computed | Filtering fact rows by an aggregate |
| Level-of-detail | Static: aggregate a physical column; a FIXED nested in another is one too, a sub-select of the derive step. Dynamic: iterate distinct combinations at the expression's grain, results in variables. Under a context filter: a query measure with the view's dimensions removed and the context filters put back, used through `CALCULATE(agg, KEEPFILTERS(FILTER(ALL(condition columns), condition)))` | Iterating fact rows; a window over a window in one `SELECT`, which weights each inner value by its row count |
| A worksheet of constants | `SUMMARIZECOLUMNS` with no group column: the count of the root table's rows and the constants, kept where the count is not blank | Aggregating a derived literal column; a constant measure with no existence test, which makes a row over an empty table |
| Across a relationship (behind a flag) | Group by the one side's column and aggregate the many side, over a many-to-one, single-direction relationship on integer keys | A join materialized in the derive step |
| Table calc | `ADDCOLUMNS` over the grouped result with `WINDOW`, `OFFSET`, `ROWNUMBER`, `RANK`, `ORDERBY` and `PARTITIONBY`; a calc that reads another in a later layer. A window anchored at one end of the partition (a running sum, count, average, minimum or maximum) whose order and partition cover the grain is written in blocks of 128 rows: the earlier blocks' aggregates joined once, plus a fixed-shape `WINDOW` back to the start of the row's own block. Other anchored windows (a running median or deviation, an offset end, an order that does not cover the grain) keep the direct `WINDOW` and are blocked above the rows per partition measured within budget (`tableCalcQuadraticWindow`) | The quadratic `FILTER` form; `PARTITIONBY` on a column that `ADDCOLUMNS` added (the engine rejects it); a direct anchored `WINDOW` over a large partition, which materializes a window per row (+9.3 s at 20,000 rows, no answer at 100,000) |
| Panes at different grains | One `SUMMARIZECOLUMNS` per grain and a `UNION`, each column a grain lacks padded with `CONVERT(BLANK(), <type>)`, and the grain's number on every row. A true-or-false column that some grain lacks is carried as its integer code and turned back in the final projection | A bare `BLANK()` pad against a date, date-time or true-or-false column; a typed blank true-or-false value in a union, which becomes false |
| Layer copies; Measure Values | One `SUMMARIZECOLUMNS`, then a `UNION` of one `SELECTCOLUMNS` per layer or member | Grouping once per layer or member |
| Measure Values with a control on Measure Names (**pending approval**) | One grouping for all members, widened `UNION`, then `FILTER` by the chosen Measure Names ids; no query when none are chosen | Grouping once per member; pending comparison with the guarded measure form |
| Measure Names without Measure Values | The union of grains, one branch per layer, with a literal Measure Names | Grouping once per measure |
| Table calc filter | `FILTER` over the last calc layer, before the final projection | Filtering the grouped result before a position calc |
| Guards (a full range, a calc's sort, an end of a run of text) | A variable that counts over the grouped result (distinct counts, `COUNTROWS`, a blank test), or, for a run of text, one that tests each end's rank (the same filtered lookup of the rank column the filter makes, once per query, not a scan of the fact table), then `FILTER(<result>, IF(<guard>, TRUE(), ERROR(…)))` | A guard that scans the fact table; a silently short result in place of the error |
| Top N | `TOPN` over the grouped result | Ranking fact rows |
| Parameter-dependent dimension | A physical column per value, for a domain of at most 16 values. Otherwise a computed dimension: `ADDCOLUMNS(SUMMARIZE(table, staged columns), value)`, a `GENERATE` over its distinct values, and a `TREATAS` of the matching keys as a filter argument. The additive regroup is not built | Reading a raw high-cardinality column where a staged part can exist |
| Parameter inside an aggregate's argument | `CALCULATE(agg, KEEPFILTERS(TREATAS({literal}, column)))` for an exact equality, `KEEPFILTERS(FILTER(ALL(column), condition))` otherwise, on parameter-free physical columns | `FILTER` or `SUMX` over the table's rows; a column per value for a measure |
| Output | Only the columns the sheet binds; a row cap on mark-heavy sheets | Unbounded detail results |

A computed dimension is a group-by field defined by an expression that reads a parameter; see [Calculations and queries](architecture.md#6-calculations-and-queries). What a parameter's value decides is folded when the worksheet is planned, which is no query form at all: there is one plan per value.

**Parameter forms, measured.** One sample's table copied 100 times (2.25M rows), Direct Lake on an F8 capacity, medians through the validation endpoint. The floor was 0.87 to 0.90 s in the first session and 0.96 to 0.97 s in the second, so compare within a row, not across sessions.

| Use | Column per value | Query-time form |
|---|---|---|
| First session: a measure or a filter | 915 to 957 ms | `FILTER(ALL)` over several columns 960 to 987 ms; iterator over rows 974 ms |
| First session: a dimension over about 2M distinct values, warm | about 0.96 s | Computed dimension 1.25 to 1.29 s |
| The same, cold | 0.97 s | 2.18 s |
| Second session: average of a parameter-dependent value | 1,035 ms | The form now emitted 1,061 ms; iterator over rows 1,013 ms |
| Second session: ratio of two distinct counts | 946 ms | The form now emitted 959 ms; iterator over rows 1,139 ms |
| Second session: computed dimension over 12 values of a staged date | 880 ms | 934 ms; over the raw timestamp 1,318 ms |

`FILTER(ALL(column))` on about 140,000 distinct numbers or dates took 948 to 1,002 ms, and `EXACT` on 147,000 distinct strings 1,118 ms. For a measure or a filter the emitted form is within noise of a column per value, which is why it replaced it: one design serves every value, and a measure no longer adds a column per value to the table. The iterator over rows is the slowest form for a distinct-count ratio, about 170 ms above the floor, and is not emitted. For a dimension the column is faster, most of all cold. Each column per value costs 0.1 to 0.27 MB and 0.1 to 0.25 s of write per 2.25M rows. The limit of 16 values stands on these numbers. In the samples a column per value was used with a domain of 4 values; the measurements substituted a domain of 12. Not measured: the model's memory per column (the storage functions are refused over this endpoint), and anything above 2.25M rows.

**The forms for the shape of the result, measured.** In one corpus run, the 31 worksheet queries of one sample on a 22,500-row table, through the validation endpoint, each timed once cold and once warm:

| Form | Queries | Warm, median | Warm, slowest | First call, median | First call, slowest |
|---|---:|---:|---:|---:|---:|
| One grain | 22 | 868 ms | 998 ms | 911 ms | 1,106 ms |
| Layer copies or Measure Values | 2 | 856 ms | 861 ms | 948 ms | 967 ms |
| Union of grains (2 or 3 grains) | 7 | 930 ms | 1,157 ms | 984 ms | 1,997 ms |

A union of grains costs about 60 ms over a one-grain query at this size, and the copies and the unpivot nothing measurable. One warm sample per query is thin, and the table is small: these forms are among those to re-measure on a large table. Every query form must have run on a live model with each column type in each position before it counts as approved, and every query has a time limit, past which its worksheet fails ([validation](validation.md)).

**The forms for Measure Names and the full-range guard, measured** by the pipeline's own timings, one worksheet at a time: the 4 worksheets with Measure Names and no Measure Values (two layers each) took 972 to 1,930 ms warm and 1,571 to 4,166 ms on a first call; the 2 with a full-range guard 1,045 and 1,080 ms warm and 1,469 and 4,727 ms on a first call. The warm times are within what a one-grain query takes on those models; the guard adds nothing measurable over a range of 24 members. No sample can time a table-calc filter or a calc's sort, because no worksheet that has one plans.

**True-or-false values that can be null cost nothing measurable.** Warm medians of 9 runs through the validation endpoint, against a trivial query at about 840 ms on the same model: on the 2.25M-row table, grouped by a month and a filter column, 1,061 ms with the null-safe form and 1,003 ms without; grouped by two text columns, 846 and 827 ms. On the 22,500-row table, a union with the coded key 1,056 ms against 1,092 ms for the same union without a true-or-false measure; a null-safe comparison in one grain 839 against 816 ms. Every difference is inside the run-to-run spread. The coded forms iterate a column's distinct values, never the table's rows.

**As a computed dimension's group-by key, measured.** The same comparison for a computed dimension (rule P7) whose compared field can be null, so that the key has three states, against the two-state key P7 emits: warm medians of 9 after one discarded call, two sittings 30 minutes apart, floor 800 to 960 ms. On the 10M-row scale model, a text column 20 % null: 876 and 853 ms coded, 864 and 892 ms two-state. On a 2.25M-row table, a value made null by a condition: 930 and 845 ms coded, 888 and 933 ms two-state. Both within the spread; the null group held rows in both. The same sittings measured the iterator over rows for a parameter in an aggregate's argument: at the cost of the P6 form over a predicate on a plain column, 1.2 to 1.4 times it at 10M over an expression of a column, 2.1 to 2.3 times with `ROUND` per row ([parameters spike](spikes/parameters.md)).

**The data model's later forms, measured.** Warm medians through the validation endpoint on the samples' own small tables, so each pair is dominated by the round trip and shows only that neither form is worse. A FIXED nested in another: 831 to 881 ms as a physical column, against 895 to 996 ms for the form that iterates the inner grain at query time. A FIXED value under a context filter: 931 ms as a query measure, against 856 ms for the same value as a physical column under a dimension filter, about 75 ms for the context filter. A worksheet of constants: 790 to 831 ms, against 854 to 873 ms for the earlier form, which summed a derived literal column; the folded form also drops that column from the model. A query across a relationship: 842 and 886 ms, against 855 and 963 ms on the fact table with no relationship. None of these has run on a large table.

### Measure Values with a control on Measure Names

The wider query and its limit of 27 measures are **pending approval**. The benchmark compares the
emitted form with one that guards each measure in the same grouping, both with the outer member
filter, at 5, 27 and 139 members, with all members and only two members ticked.
The single warm run at 5 members (760 ms static, 817 ms widened, 809 ms guarded; floor
723 to 882 ms) does not establish a cost or a bound.

## Query forms at scale

Every approved form, timed on a generated table of 1M and 10M rows (Direct Lake, the F8, the validation endpoint, one query at a time; [record](spikes/scale.md#verdicts), every query in its [Measurements](spikes/scale.md#measurements)). **Budget**: warm median at most about 1 s over the request floor, since a dashboard's queries leave in one wave. **Cold** is the first query after the model's columns are evicted (a `clearValues` and a `full` refresh): it is reported, not judged, because it is paid once per column after each refresh. **Warm** is the median of 9 runs, minus the floor timed in the same block (0.72 to 0.97 s).

| Form | 1M cold | 1M warm | 10M cold | 10M warm | Verdict |
|---|---:|---:|---:|---:|---|
| Group by, 5 to 120 groups | 1.2–1.5 s | +0.2 s | 1.9 s | +0.2 s | within |
| Group by, 10,000 groups | 1.5–2.3 s | +0.5 s | 2.2–3.2 s | +0.5 s | within; the cost follows the result's rows |
| Conditional aggregate | 1.1–1.4 s | 0 to +0.2 s | 1.7–1.9 s | 0 | within |
| Range filter, number or date | 1.3–1.9 s | 0 to +0.3 s | 1.9–2.5 s | 0 to +0.3 s | within |
| Range filter on text members (801 of 10,000) | 1.7 s | +0.4 s | 2.8 s | **+1.4 s** | **over at 10M**; the fix is a physical rank column (filters) |
| Member filter, null exclusion | 1.3–1.6 s | +0.1 s | 1.8–1.9 s | +0.2 s | within |
| Measure filter | 1.3 s | 0 | 1.7 s | 0 | within |
| Level of detail, static (a physical column), nested | 0.9–1.4 s | 0 to +0.3 s | 0.7–2.0 s | 0 to +0.2 s | within; the cost is the derive step's |
| Level of detail under a context filter | 2.0 s | +0.4 s | 2.6 s | +0.3 s | within |
| Table calc: moving, offset, index, rank, share (to 20,000 rows) | 0.9–2.3 s | 0 to +0.2 s | 0.9–4.2 s | 0 to +0.2 s | within |
| Table calc: anchored window, direct `WINDOW` | 1.7 s (5,000 rows); 10.5 s (20,000) | +0.6 s; +9.3 s; none at 100,000 | 4.4 s; 13.2 s | +0.6 s; +9.5 s | **over**: replaced by the blocked form |
| Table calc: anchored window, in blocks | – | 0; +0.2 s; +1.5 s (5,000; 20,000; 100,000 rows) | 4.0 s; 4.3 s; 5.5 s | +0.1 s; +0.3 s; +1.6 s | within to 20,000 rows; 100,000 is also the endpoint's row limit |
| Table calc: running median or deviation | – | +0.9 s (median, 2,000 rows) | 4.6 s | +0.9 s | blocked above 2,000 (median) and 1,000 (deviation) rows per partition |
| Union of 2 or 3 grains | 1.4–1.7 s | +0.1 to +0.3 s | 1.9–2.3 s | +0.1 to +0.3 s | within |
| Layer copies; Measure Values | 1.2 s | 0 | 1.8–2.0 s | 0 | within |
| Top N (hand-written and through the planner) | 1.1–1.2 s | 0 to +0.1 s | 1.6–2.0 s (10,000 members); 4.1–4.3 s (1M) | 0; +0.3 to +0.5 s | within |
| Parameter, equality, up to 10,000 members | 1.2–1.3 s | 0 | 1.7–2.0 s | 0 to +0.3 s | within |
| Parameter, `EXACT` on text of 1M members | 1.2 s | +0.1 s | 3.8 s | **+0.9 s** | **at the limit at 10M**; narrow with `TREATAS` first (parameters) |
| Parameter on an integer key of 1M members | 1.2 s | +0.1 s | 2.3–2.4 s | 0 | within |
| Computed dimension, 10,000 × 5 combinations | 1.2 s | +0.2 s | 2.0 s | +0.3 s | within |
| Computed dimension, 1M × 5 combinations | 2.1 s | +0.6 s | refused (memory) | refused | blocked above 1,000,000 combinations (`computedDimensionCombinations`) |
| True-or-false `MIN`, `MAX`, `ATTR` | 1.1–1.6 s | 0 to +0.1 s | 1.1–1.4 s | +0.2 to +0.4 s | within |
| `COUNTD` of 5 to 1M members | 0.9–1.1 s | 0 | 1.0–3.4 s | 0 | within |
| A worksheet of constants | 0.8–0.9 s | +0.1 to +0.2 s | 0.9–1.0 s | 0 | within |
| Across a relationship (behind a flag) | 1.2 s | 0 | 1.8 s | +0.06 s | within |
| Filter control domain (database, rows, marks), 100,000 / 1M text members | 2.2–4.5 s | +1.6, +2.1, +2.4 s | refused (row limit) | refused | **over at 1M, refused at 10M**; a listing domain needs a bound and a search control (filters) |

**Not measured:** warm medians at 100M (each planned query ran once, as a first call: 53 of 67 within 2.4 s, 9 between 3.5 and 11.3 s, all on columns of millions of members; the warm runs were stopped by the capacity's delay, below), and 300M, which is at an F8's row guardrail.

**Limits met at scale**, each an error, never a short result:

- **1 GB of memory per query on an F8.** The engine refuses a query over it ("Resource Governance: consumed memory 1043 MB, memory limit 1024 MB", HTTP 400). Met by the computed dimension over 1M × 5 combinations at 10M (1,043 MB), a running median over 20,000 result rows at 1M, and a per-row query-time year over 10M rows (1,334 MB, a form the planner never emits). The limit is 2 GB on an F16, 5 GB on an F32 and 10 GB on an F64; the rules that block these forms stand, because each form's memory grows with its result or its combinations, so a larger SKU only moves the line. The query's expressions count too, though not its bytes: a 1.28 MB query, from calculations nested through conditions (13,546 aggregate calls), met the limit on a tiny table. A text padded with a comment ran at 32 MB, and real query texts of 940 KB with about 2,700 aggregate calls ran. A flat `SWITCH` over 700 branches that each hold an aggregate (31 KB) met the limit on a 12-row table; 500 branches took 46 s and 300 took 9 s. Neither the size nor the count of aggregate calls alone predicts the limit; the shape does. An `IF` nested 700 deep is refused outright ("too complex to be evaluated as a single statement"). So a measure's body writes each subexpression it reads more than once only once, as a variable at the head of the body (`__sv<n>`, `dax.rs`), evaluated in the same filter context as each of its reads, and its text grows with the nesting's depth, not exponentially. What stays written at each read: a column reference, a number, or another variable; anything inside a row iteration (a conditional aggregate's row test) or a table-calculation cell; anything that raises an error; and a true-or-false aggregate, which is held as a table of one value. The engine evaluates a variable at the head of a body even where no branch reads it (measured: a conversion guarded by its branch raised as a variable in four of six positions, `docs/spikes/functions.md`, "Where a variable is evaluated"), so only a subexpression that cannot raise is a variable: it calls only aggregates, `CALCULATE` and its filters, `DIVIDE`, conditionals and a few total functions (`CANNOT_RAISE`, `dax.rs`); anything else, a guarded conversion included, stays written at each read. What it buys, measured on the F8 (12-17, cold, one run each) on three queries of one public inventory workbook, without and with sharing:
  - 1,278,631 to 29,509 bytes: refused at the 1 GB limit on four runs, now answered in 1.17 s (no rows, as Tableau shows none);
  - 252,085 to 23,340 bytes: 4.3 s to 1.0 s;
  - 117,540 to 11,802 bytes: 2.4 s to 0.85 s.

  Across the census of 6,190 worksheets, queries over 100 KB go from 18 to 8.
- **100,000 rows per result through the validation endpoint**, whatever the SKU. A filter control's domain over a column of 1M members is refused ("More than 100000 rows have been encountered"); so is a worksheet of 1M marks. The client reports the refusal as an error.
- **A freshly derived table could not be read through Direct Lake for minutes** (observed; [architecture](architecture.md#5-data-staging-and-the-semantic-model)): 121 s at 1M rows and 258 s at 10M on the scale fixture. The run waits it out as its own step; it is not capacity load, and it is now the largest step of a run that derives small tables.
- **The capacity's interactive delay.** At 100M, about 40 scans of 100M rows in six minutes, next to concurrent runs, used up the F8's ten-minute allowance, and every interactive request was then delayed by 20 s, with nothing in the response to say so. Runs probe a trivial query before and after their queries and report a slow probe as a warning.

### Grouping members

A query's cost and memory follow the groups it forms, so the planner bounds them from staging's statistics (each column's distinct count and the table's rows) and says so by name, `groupingMembers` (`planner/bounds.rs`, beside `computedDimensionCombinations`). The groupings of a query are:

- the view's grouping, with rank columns left out and a computed dimension counted by the columns it reads;
- the ranking of each top-N filter: every member of its column, under only the filters that apply to its ranking, whatever N the view keeps;
- each level-of-detail expression computed in the query: FIXED by its dimensions, INCLUDE by the view's and its own.

A grouping can have **at most** the product of its columns' counts (narrowed by a member, top-N or tuple filter on a column, never above the table's rows), and **at least** the count of one of its columns when nothing filters the rows (a computed dimension's reads never count for "at least"). Two lines, each a setting of the capacity (`migrate data --grouping-warn <n> --grouping-refuse <n>`; `run` and `fleet run` use the defaults):

| Line | Default | Evidence (the scale fixture's customer column) | Outcome |
|---|---:|---|---|
| **Warn** above | 100,000 groups | F8: every form over about 100,000 customers in 1M rows within 0.5 s over the floor; over about 1M customers in 10M rows a plain grouping +0.3 s, a rank, a quick table calculation or a sorted view +1.5 to +8.8 s | planned and exact; the plan's `warnings`, the offline report's `warned` and each scorecard's `warnings` name it |
| **Refuse** at | 10,000,000 groups, for certain | F16: the data model's 100M run, 12 queries grouping by about 10M customers (the fixture has one customer per ten rows) failed for the per-query memory | blocked by name |

Refusal needs evidence that the query has at least that many groups: a product of several columns' counts is an upper bound and only warns. Nothing is measured between 1M and 10M groups. On an F8 (1 GB per query, half an F16's) a plain grouping may fail lower: the computed dimension's combinations failed there at about 5M over 10M rows, a different form; lower `--grouping-refuse` for an F8 when that is measured. An F32 or larger is not measured and keeps the defaults. A filter control's domain query is not counted: its limit is the endpoint's 100,000 rows, above.

**What it cannot see: derived columns.** Staging counts the staged copy's columns, not the columns the derive step computes from them (a static row-level calculation, a bin, a date part of a calculation). Two kinds are counted exactly all the same: a derived column that reads no staged column (a literal, a parameter's value, or any expression of those) holds one value on every row and counts as one member; and a column of a related table, in a worksheet planned across relationships, counts as staging counted it in its own table (the planner bounds the worksheet while it plans it against the root, with every table's columns bound to it, and the warning is the worksheet's). Any other derived column has no count, so a grouping by it is bounded only by its other columns, from below where one of them is staged, and otherwise not at all: neither warned nor refused. On one dashboard of a public workbook, live with `--grouping-warn 1`, every one of its 13 planned worksheets groups by a derived column (a weekday, an age bin, a constant), and only the one that also groups by a staged column warned, from below. Bounding a derived column by the product of the staged columns it reads would be sound but loose (a weekday of a timestamp would count as the timestamp's values), and a false warning is worse than none. The remedy is counting the model table's derived columns after derive, as staging counts the staged ones.

**The evidence, by form** (the F8, warm median of 9 minus the floor timed in the same block; the queries are `xtask/scale/queries/pe_*.dax`, the planner's texts for worksheets added to a copy of the fixture, with a column of the same cardinality standing for a rank column the scale model lacks; a form over Customer is counted to one row):

| Form | Client (10,000), 1M / 10M | Customer, 1M (100,000) / 10M (1M) | Day (3,653), 1M / 10M |
|---|---|---|---|
| Quick difference, percent difference, moving average | +0.4 to +0.6 s / +0.8 s | 0 to +0.2 s / **+4.6 to +5.4 s** | +0.3 to +0.4 s / +0.4 to +0.8 s |
| Quick rank | +0.4 s / – | 0 / **+1.5 s** | +0.2 s / – |
| Rank column (text order under a declared collation), all and top 10 | +0.5 s, 0 / – | 0, +0.2 s / –, **+3.6 s** | – |
| Sort guard, all and top 10 | ties (the guard's refusal, correct), 0 / +1.3 s, 0 | ties, +0.4 s / ties, **+6.0 s**; the fallback that a tie runs **+8.8 s** | – |
| Totals: the view's statement, the grand total's | `AVG` +0.8 s, 0; `COUNTD` +0.4 s, 0 / `AVG` **+20 s**, 0; `COUNTD` +0.6 s, +0.1 s | – | – |

"–" is a block whose floor was raised by other load (1.9 s instead of 0.9 s), not quoted. The totals view's +20 s at 10M (10,000 clients, `AVG`) is the one result not explained by its groups: 23 to 27 s again in a second sitting with a steady floor, consistent with memory pressure on the F8; to re-time in a quiet window before it counts as a verdict.

## The request quota

`executeQueries` and `executeDaxQueries` each allow **120 requests a minute per user** ([Execute Queries](https://learn.microsoft.com/en-us/rest/api/power-bi/datasets/execute-queries), [Execute Dax Queries](https://learn.microsoft.com/en-us/rest/api/power-bi/datasets/execute-dax-queries)). The tool paces itself under the documented limit.

- **The tool's limiter, per identity and endpoint.** Every `executeQueries` request goes through one quota (`rfm_fabric::quota`) and every `executeDaxQueries` request through another: each a sliding 60-second window, 110 a minute by default (`RFM_EXECUTE_QUERIES_PER_MINUTE`; `RFM_EXECUTE_DAX_QUERIES_PER_MINUTE` for Arrow, which takes the first when unset), shared by **every process signed in as the same identity** on the machine. A 429 pauses only its endpoint's window. A process that names its **lane** (`RFM_QUOTA_LANE`) holds its rates as the lane's share of each window, and the identity's sends to one endpoint stay under 110 whatever the shares add up to; without a lane a rate is a ceiling on all the identity's sends, as before. Two lanes on one identity therefore each set half: `RFM_QUOTA_LANE=lane1` and `lane2`, 55 a minute. The windows are a small file per identity (tenant and object id from the token), `<identity>.endpoints.json`, under `%USERPROFILE%\.rayfin-migrate\quota\` (`RFM_QUOTA_DIR` moves it; `off` makes the quota per process). Binaries before the per-endpoint windows kept one window for both endpoints in `<identity>.json`, 100 a minute; this binary also writes its sends there and counts the rest of that file against both endpoints, and honours a pause written there, so an older and a newer binary under one identity count each other's sends and together stay under the larger of their limits. Each file is changed under an exclusive file lock (the older file's first) that is never held while waiting, so a crashed process blocks no one: its sends age out of the window like anyone's. A damaged file reads as empty; a token that is not a JWT falls back to a window per process. Two processes bursting 30 queries each at once through a quota of 20 a minute: 60 answered, 0 refused, 20 sends in each minute between them. A process killed with the window full held its 20 sends only until they aged out: the other started 5 s later, waited 36 s, and finished with no refusal. A request that would exceed it waits before it is sent; a 429 pauses the whole quota until its `Retry-After`. The wait is never a query's time: it is recorded apart and subtracted from the run's timings and from the worksheet's time limit. The same burst of 160 through the limiter: 160 answered in 74 s, 100 in the first minute, no refusal, 12 requests waited 269 s in all for the quota (at most 41 s each). A 429 whose `Retry-After` would pass a request's time limit ends that request as the refusal it is, not as a time-out.
- **The scorecard says so**: `throttling.quotaPerMinute`, `quotaWaitMs` and `quotaWaitedRuns`, and per refused attempt its `Retry-After` and the service's text. `corpus run` prints how long the quota made the run wait, outside the queries' times.
- **Refresh polls back off**: the interval doubles from the first poll, capped at 10 s.

The quota per identity covers the processes of one machine; it cannot see another machine under the same identity. **A portfolio run of thousands of workbooks needs**:

- where workers on several machines share one identity, a quota shared beyond the machine (a small token service); on one machine the file per identity does it;
- fewer requests per worksheet: fused requests (one request for several `EVALUATE`s), results cached by rendered text, and refresh completion read with a backed-off poll;
- timings that feed a verdict or G5 only from an identity no one else is using at that moment.

## Caveat on the evidence

In E9 the conditional-aggregate variants were indistinguishable, all at the request floor, because 1.6M rows is too small to separate them. They were re-measured at 1M and 10M rows on Direct Lake (above): still within noise of the floor.

More generally, the query forms are now measured on generated Direct Lake tables of 1M and 10M rows through the public REST endpoint, and on the samples' own small tables. The deployed connector path is measured for one whole app on a small Direct Lake model ([record](spikes/connector-path.md)). Still to measure: the forms through the connector, and warm medians at 100M rows and more, in Phase 2 ([roadmap risks](roadmap.md#risks)).

## How it is enforced

- The query benchmark grows into a pipeline step. Every generated query is timed cold and warm with the floor subtracted, against a budget (default 300 ms). The scorecard lists the slowest queries per report.
- G5 compares load and each interaction with Tableau's measured time for the same scenario ([validation.md](validation.md#gates)).
- Every app records stage timings (config ready, session ready, first query sent, first rows, first paint), so a slow load can be diagnosed in production. This is also the hook for exporting telemetry to an application monitoring service.
- Corpus timings are tracked per transpiler version, so a rule change that slows queries is caught.
