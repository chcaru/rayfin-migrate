# Blockers and omissions: what each name means and what to do

When the tool recognizes a blocker or omission, it names it. You will meet these names in four
places:

- `migrate plan` output: a worksheet's `blockers[].construct`.
- The census report: the tables **Held back, by cause** and **Blocking constructs**.
- A scorecard: **Placeholders by construct** and **Omissions by construct**.
- The portfolio: the **Work plan**.

A name with a suffix, such as `function:REGEXP_EXTRACT` or `clock:asOf`, belongs to the family
before the colon. The census report counts families. The message beside a blocker says exactly
what was found.

## What to do, in general

Each name below is marked with one or more of these actions:

| Mark | Meaning |
|---|---|
| **input** | You can remove it by giving the tool something: an option, or data it lacks. |
| **by hand** | Write it in the generated app. A worksheet's query lives in `src/queries/<name>.dax` and `<name>.ts`, with its fixture in `fixtures/<name>.json`; the chart lives in `src/sheets/`; the dashboard in `src/dashboards/`. For a worksheet the planner blocked, `src/queries/<name>.remainder.md` lists the model columns, calculations, filters and shelves its query needs. See [after-migration.md](after-migration.md). |
| **wait** | The tool may cover it later. The project raises coverage in the order the census shows causes hold workbooks back (see [plan.md](plan.md)); nothing here is a promise or a date. |
| **not supported** | The tool does not migrate this today and no change to the planner alone would ([limits.md](limits.md)). |
| **ask** | What to do is not established; report it ([reporting.md](reporting.md)). |

Most planner blockers are **wait** or **by hand**: the worksheet's query can be written in DAX by
hand, and the planner may learn the form later. Where a different action applies, it is said.

The definitions are in the code: the planner's blocker registry is `crates/plan/src/blockers.rs`,
the app's omissions are `Construct` in `crates/ir/src/app.rs`, and the reach causes are in
`crates/ir/src/reach.rs`. The registry also carries each blocker's marks, and a test keeps them
and this page in agreement.

Every name has a link of its own: `blockers.md#<name>` for a planner blocker (for example
[`#lodInExpression`](#lodInExpression)), `#omission-<name>` for an app omission and
`#reach-<name>` for a reach cause.

## Why a workbook is not wholly migrated (reach causes)

| Name | In Tableau terms | What to do |
|---|---|---|
| <a id="reach-standaloneSheet"></a>`standaloneSheet` | A worksheet a viewer reaches only as a tab of its own in the published workbook, in an app that has no page for it. Since the tree of 2026-12-15 ([changelog](../../CHANGELOG.md)) the app draws such a worksheet on a page of its own, so the name appears only for an app made by an earlier version. | Generate the app again with this version, or **by hand**: add a page for it. |
| <a id="reach-vizInTooltip"></a>`vizInTooltip` | A worksheet shown inside another sheet's tooltip. The app's tooltips draw no worksheet. | **not supported** (viz in tooltip). |
| <a id="reach-noApp"></a>`noApp` | The workbook has no app (nothing on any dashboard could be generated). | Read the run's or the census's stage errors; **ask**. |
| <a id="reach-noWorksheet"></a>`noWorksheet` | The workbook has no worksheet a viewer can reach. | Nothing to migrate. |
| <a id="reach-query"></a>`query`, <a id="reach-notPlanned"></a>`notPlanned` | A worksheet the app shows has no generated query, or is missing from the plan. | Look up its planner blocker below. |

## What the app draws without, or draws as a placeholder (app omissions)

A sheet the app cannot draw is a placeholder: it shows the sheet's name, why the app does not draw
it, and what else of the sheet is left out. Where these do not fit, scroll inside the placeholder;
in a very narrow one, letters stay cut at the right.
The tool names omissions it recognizes on drawn sheets and dashboards. See the
[known limits](limits.md) for cases it does not name.

| Name | In Tableau terms | What to do |
|---|---|---|
| <a id="omission-mark"></a>`mark` | A mark type the component library does not draw (polygon, map, density). | **by hand** in the sheet; maps: try `--experimental-maps` (**input**). |
| <a id="omission-layout"></a>`layout` | Marks with no axis, sized and several to a pane, that Tableau places with a layout of its own: a treemap, packed bubbles or a word cloud. The library computes none of these, so it would draw every mark at the pane's centre. | **wait** or **by hand**. |
| <a id="omission-measureValues"></a>`measureValues` | Measure Names and Measure Values on the view. | **wait** or **by hand**. |
| <a id="omission-shelves"></a>`shelves` | A rows and columns arrangement the chart grammar cannot express; or, on a worksheet not drawn as a map, a Gantt layer with no continuous field on rows or columns to place its bars. The app sends no query for a worksheet with this blocker. | **by hand**. |
| <a id="omission-channel"></a>`channel` | A field on a channel (color, size, shape, label, detail, tooltip) the grammar cannot bind that way. | **by hand** in the sheet's `Layer`. |
| <a id="omission-scheme"></a>`scheme` | A color, size or shape scheme the library does not support. | **by hand**. |
| <a id="omission-colorCombination"></a>`colorCombination` | Color by several fields, one color per combination of their members. | **by hand**. |
| <a id="omission-referenceLine"></a>`referenceLine` | A reference line, band, distribution or box plot. | **by hand** (`ReferenceLine`, `ReferenceBand`). A chart with a query is drawn without a line at a total, or at a date on a date axis, and says so, when nothing else is in its way, the line has no shading and is no edge of a band, and Tableau shows its stroke or its label. A line at a standard deviation, a quantile or a percentile, or one the tool cannot resolve, is an omission with or without a query if the sheet has an axis and can otherwise draw, unless the workbook turns off both its stroke and its label or the chart is a map. Tableau may show nothing of such a line when the workbook does not say whether its stroke is on; the chart says that something is missing then too. A box plot, which Tableau writes as a reference line, is an omission under the same conditions, but whatever the workbook says of a stroke and a label; the library has no component that draws one. The chart takes a constant and computes an average, median, minimum, maximum or sum of its marks. Any other value, such as a standard deviation, must come from the worksheet's query: add a field that holds it, and draw the line from that field. Draw it after the chart's other lines, which G4a compares by their place; G4a then reports it as a line the visual plan does not have, unless it is at a total or a date. Remove the chart's `omission` prop when every line its omissions name is drawn. |
| <a id="omission-sheet"></a>`sheet` | A sheet the plan marks unsupported, or that draws no layer. | Look up the worksheet's planner blocker. |
| <a id="omission-filterControl"></a>`filterControl` | A filter control on the dashboard. | **wait** or **by hand**. |
| <a id="omission-filterControlDomain"></a>`filterControlDomain` | A filter control over members (a list, a drop-down or a slider) that sets its filter but offers only the members its saved state names, because no query lists the field's members (its worksheet does not plan, its listing is not established, or it is a slider over relevant values, whose stops are not modelled). | **wait**, or **by hand** (give the control a query of its members). |
| <a id="omission-parameterControl"></a>`parameterControl` | A parameter control. | **wait** or **by hand**. |
| <a id="omission-legend"></a>`legend` | A legend the app has no usable scale for (size, shape, map, or a field without one), or whose chart the app left out together with its scales. | **by hand**. |
| <a id="omission-dashboardObject"></a>`dashboardObject` | A button, web page, extension or other dashboard object. | **by hand**; extensions are **not supported**. |
| <a id="omission-image"></a>`image` | An image the app cannot include: not packaged with the workbook, or unreadable. | **input**: save the workbook as `.twbx` with the image packaged, or **by hand**: add the image to the app. |
| <a id="omission-totals"></a>`totals` | A grand total or subtotal the drawn sheet leaves out. | **by hand**. |
| <a id="omission-markBudget"></a>`markBudget` | More marks than the library draws (10,000); the sheet draws its first rows. | **by hand**: aggregate further or page the chart. |
| <a id="omission-mapLayer"></a>`mapLayer` | A map layer other than the finest; the map component draws one layer. | **wait**. |
| <a id="omission-zoneVisibility"></a>`zoneVisibility` | A recognized parameter condition shows or hides dashboard zones in Tableau, and the app does not follow it: the zones neither take turns in one place nor float on the dashboard as panels, nothing on the dashboard sets the parameter, a panel would open and leave nothing in reach that sets it, or another part of the rule is not met ([limits.md](limits.md), item 8). Changing the parameter does not switch those zones in the app. If a button or chart that led back from a click stood in a zone hidden at opening, that way back is missing too; the app's Reset button returns to how it opened ([limits.md](limits.md), item 13). | **wait** or **by hand**. |
| <a id="omission-actions"></a>`actions` | A dashboard action the sheet does not follow: a filter action whose selection it refuses, or an action the app does not wire, named for why (on hover `activationHover`, from the tooltip menu `activationMenu` (also an action written with no activation type), a highlight `highlightAction`, URL `urlAction`, navigation `navigationAction` or set action `setAction`; a filter action whose target or source is not planned, `filterTargetUnplanned` or `filterSourceUnplanned`, whose targets the app does not draw, `filterTargetNotDrawn`, or whose fields no mark of the source carries together when a click there also sets a parameter, `selectionFieldAbsent`; a parameter action nothing reads, `parameterUnread`; an action whose source is drawn as a placeholder, `sourceNotDrawn`, listed on the placeholder after its blockers). A parameter action that repeats another is not an omission: the app wires it through the other, and the report notes it (`parameterDuplicate`). If the action was the way back from another click, the app's Reset button is the way back ([limits.md](limits.md), item 13). | **wait** or **by hand** (see "Filter actions" below). |

## Planner blockers: the view

| Name | In Tableau terms | What to do |
|---|---|---|
| <a id="layerCopies"></a>`layerCopies` | Several layers at one grain (for example, a dual axis) where it is not established whether Tableau lists each mark once or once per layer. The report names the arrangement, such as an extra marks-card dimension, a raw date header, another continuous shelf measure shared by the layers, Measure Names or Measure Values on the view, a quick percent-of-total axis, a later-card-only discrete aggregate, or circles or shapes folded with either a line or an Automatic mark that the planner does not infer as bars. | **wait**, **by hand**. |
| <a id="paneGrains"></a>`paneGrains` | Panes at different levels of detail in one view, in a form the planner does not support: for example, a sort by a constant such as `AVG(0)` that only some panes draw, a measure of one pane whose value on a coarser pane's rows is not established, a table calculation other than a percent of total, or a level-of-detail value finer than the view. Removing the sort by the constant can let the view plan. An axis that is `MIN` of a number, and that no sort reads, is supported [in one form](../evidence.md#a-constant-axis-at-a-finer-pane-grain). | **wait**, **by hand**. |
| <a id="measureNames"></a>`measureNames` | Measure Names is used. | **wait**, **by hand**. |
| <a id="measureNamesSameAxis"></a>`measureNamesSameAxis` | Measure Names on layers that draw the same axis measure. | **wait**, **by hand**. |
| <a id="measureValues"></a>`measureValues` | Measure Values is used. | **wait**, **by hand**. |
| <a id="measureValuesBesideUnnamed"></a>`measureValuesBesideUnnamed` | A layer that Measure Names does not name, beside a layer of Measure Values, that does not draw every measure. | **wait**, **by hand**. |
| <a id="measureValuesMemberNamed"></a>`measureValuesMemberNamed` | A layer that Measure Names names by a measure that is also a member of Measure Values, beside the layer of Measure Values, with every layer drawing the same mark alike: Tableau has been seen to merge its rows onto the member's. | **wait**, **by hand**. |
| <a id="forecast"></a>`forecast` | The view shows a forecast. | **not supported**. |
| <a id="showFullRange"></a>`showFullRange` | A field shows its full range ("Show missing values"), so Tableau adds rows with no data. | **wait**, **by hand**. |
| <a id="showEmpty"></a>`showEmpty` | The view shows empty rows or columns with discrete headers on both rows and columns (or a shelf crossing two fields with `*`), so Tableau adds a mark for every combination of their members, data or not. Headers on one shelf, nested or alone, plan. | **wait**, **by hand**. |
| <a id="disaggregatedView"></a>`disaggregatedView` | Aggregation is switched off for the whole worksheet (Aggregate Measures unticked): Tableau shows one mark per row of the data, which a grouped query does not return. | **wait**, **by hand**. |
| <a id="domainCompletion"></a>`domainCompletion` | A position-based table calculation over dimensions whose domain Tableau completes with empty rows, in a view of layers at different levels of detail, where the query cannot check that the completion adds no row. Elsewhere the query checks it ([`domainCompletionNeeded`](#domainCompletionNeeded)). | **wait**, **by hand**. |
| <a id="areaPadding"></a>`areaPadding` | An area chart whose series Tableau pads with empty marks along its continuous axis, combined with something the padding is not planned for (a header on a shelf, two continuous axes, a continuous field on the marks card, Measure Names, layers at different levels of detail). | **wait**, **by hand**. |
| <a id="areaPaddingNeeded"></a>`areaPaddingNeeded` | A line or area chart Tableau pads with empty marks is queried without padding, with a check that every series has a value at every point of the axis or member of the header: an area beside a table calculation, a measure filter, a computed dimension or missing values shown, or a line or area over headers with anything on the marks card but one colour field. When one does not, the query refuses rather than show an answer Tableau would not. Found at run. | **wait**, **by hand**. |
| <a id="domainCompletionNeeded"></a>`domainCompletionNeeded` | A position-based table calculation (`INDEX`, `FIRST`, `LAST`, `SIZE`, `LOOKUP`, a moving window) over dimensions whose domain Tableau completes is queried with a check that the result already holds every combination of their members. When it does not, Tableau would add empty marks that shift the positions, and the query refuses rather than show an answer Tableau would not. Found at run. | **wait**, **by hand**. |
| <a id="setMembership"></a>`setMembership` | Set membership (in/out) on a shelf. | **wait**, **by hand**. |
| <a id="incompleteGrain"></a>`incompleteGrain`, <a id="aggregateDimension"></a>`aggregateDimension`, <a id="disaggregatedMeasure"></a>`disaggregatedMeasure` | The view's level of detail could not be decided; an aggregate used as a dimension; a measure shown without aggregation. | **wait**, **by hand**. |
| <a id="nothingToQuery"></a>`nothingToQuery`, <a id="noDatasource"></a>`noDatasource` | The worksheet has no dimensions or measures, or no data source. | Nothing to query; usually text only. |
| <a id="lostField"></a>`lostField` | A field on rows, columns or the marks card that the plan would neither return nor name: the planner's guard against a construct falling through. | **ask** (report it: it is a gap in the tool). |
| <a id="totals"></a>`totals` | A grand total or subtotal in a form the planner has no rule for; it is left out. | **wait**, **by hand**. |
| <a id="orderValue"></a>`orderValue` | Not a blocker: a warning on a planned worksheet. It names why the planner did not provide a value per member for a computed sort or a sort from the toolbar: `paneGrains` (panes at several levels of detail without a returned sum, count, minimum or maximum for this sort (the field's own aggregation, not one written inside a calculation), or with the sorted field on the marks card or on a map), `measureFilter`, `topFilter` or `hiddenMembers` (the view keeps fewer rows than the sort reads), `measureNamesOnView` (Measure Names other than as one fold of Measure Values), `dimension` (sorted by another dimension; a header sorted by itself needs no value), `tableCalc` (by a table calculation), `blocks` (the value itself does not plan), `worksheet` (the worksheet does not plan with it). When the app draws a header but cannot compute its sort, it shows the members in the order of the query's rows. | **wait**, **by hand** (sort the header in the app). |

## Planner blockers: data sources and the model

| Name | In Tableau terms | What to do |
|---|---|---|
| <a id="unstagedSource"></a><a id="unstagedSource:tde"></a>`unstagedSource:tde` | The data source's extract is in the older Data Engine format (`.tde`), or is packaged under a temporary name (`*.tmp`), which in every such workbook examined held the same format. The tool reads Hyper extracts only. | **input**: open the workbook in Tableau Desktop 10.5 or later, refresh or upgrade the extract (Tableau rewrites it as a `.hyper` file) and save the packaged workbook; or refresh the extract on Tableau Server or Tableau Cloud and download the workbook again. Then run again. |
| <a id="unstagedSource:noMetadata"></a>`unstagedSource:noMetadata` | The extract is a Hyper file, but the workbook holds no metadata records saying which column of the file each field reads; older workbooks whose extract was upgraded can lack them. | **wait**: reading such an extract by the column names of the file is designed, not built. Refreshing the extract in a current version of Tableau Desktop and saving the workbook may write the records; that is not verified. |
| <a id="unstagedSource:notExtract"></a>`unstagedSource:notExtract` | The data source has no extract: a live connection or a published data source. | **not supported** today ([limits.md](limits.md)): take an extract in Tableau and package it with the workbook (`.twbx`). Binding the data source to a table already in the Lakehouse is designed, not built. |
| <a id="unstagedSource:other"></a>`unstagedSource:other` | The data source has no staged table for another reason, for example it reads several Hyper files at once; the message says what was found. | **ask**. |
| <a id="unstagedColumn"></a>`unstagedColumn` | A field has no staged column. | **ask**. |
| <a id="multipleTables"></a>`multipleTables` | Several related logical tables in forms not yet proven, or several physical tables joined into one logical table. | **wait**, **by hand**. |
| <a id="multipleTables:fanOutChain"></a>`multipleTables:fanOutChain` | A calculation across relationships follows two or more steps toward a many side. | **wait**, **by hand**. |
| <a id="multipleTables:joinContextFilter"></a>`multipleTables:joinContextFilter` | A context filter changes the rows of a calculation that joins two many sides of a bridge. | **wait**, **by hand**. |
| <a id="multipleTables:joinDataSourceFilter"></a>`multipleTables:joinDataSourceFilter` | A data-source filter changes the bridge or the opposite many side of the calculation's join. | **wait**, **by hand**. |
| <a id="multipleTables:joinDimensionOfOther"></a>`multipleTables:joinDimensionOfOther` | A view or level-of-detail dimension uses the opposite many side of the calculation's join. | **wait**, **by hand**. |
| <a id="multipleTables:joinDimensionWithNative"></a>`multipleTables:joinDimensionWithNative` | A view or level-of-detail dimension or sort uses a calculation across two many sides beside a measure that independently reads a table. | **wait**, **by hand**. |
| <a id="multipleTables:joinFilterOnOther"></a>`multipleTables:joinFilterOnOther` | A worksheet filter changes the opposite many side of the calculation's join. | **wait**, **by hand**. |
| <a id="multipleTables:joinGrainAggregate"></a>`multipleTables:joinGrainAggregate` | An unsupported aggregate uses the join calculation, or its COUNT, COUNTD or SUM with an automatic zero default shares a worksheet with a measure that reads a table independently. | **wait**, **by hand**. |
| <a id="multipleTables:joinInsideLod"></a>`multipleTables:joinInsideLod` | A level-of-detail expression aggregates the calculation that joins two many sides. | **wait**, **by hand**. |
| <a id="multipleTables:joinLodOfOwn"></a>`multipleTables:joinLodOfOwn` | The calculation includes a FIXED over its root table. | **wait**, **by hand**. |
| <a id="multipleTables:joinNullKey"></a>`multipleTables:joinNullKey` | The staged statistics found nulls in a key of the calculation's join. | **by hand**: check the relationship and its source keys. |
| <a id="multipleTables:joinRowValue"></a>`multipleTables:joinRowValue` | A value from the opposite many side is not FIXED on exactly that table's key to the bridge. | **wait**, **by hand**. |
| <a id="multipleTables:joinThreeTables"></a>`multipleTables:joinThreeTables` | A calculation that joins two many sides through a bridge also reads a third many side. | **wait**, **by hand**. |
| <a id="multipleTables:joinUnmatched"></a>`multipleTables:joinUnmatched` | The staged statistics found root or other-side rows without a bridge match, or bridge rows without a root match. The statistics cannot tell whether the latter would leave out other-side rows. | **by hand**: check the relationship and its source keys. |
| <a id="multipleTables:keyCollation"></a>`multipleTables:keyCollation` | The derive step matches relationship keys exactly. Text keys must declare `binary` or a standard ICU collation for root, German, English, French, Indonesian, Italian, Japanese, Korean, Malay, Dutch or Portuguese. ICU collation variants are not planned. If either part of a pair uses ICU, both parts must have only ASCII values. For a collation that folds case or accents, every non-null key at one end must match and neither end can have case variants or trailing spaces. These count conditions are checked during a run. Offline planning assumes a condition holds only when the counts needed to decide it are absent. | Refresh the staging statistics, or **by hand**: check the comparison required at both ends of the relationship. |
| <a id="multipleTables:keyFieldUnknown"></a>`multipleTables:keyFieldUnknown` | A key field of a relationship between tables the worksheet reads is not a field of the data source as read, so the worksheet's hand-off states no join for it. Listed after the worksheet's other blockers, and only when a hand-off is written. | **by hand**: take the relationship's condition from the workbook. |
| <a id="multipleTables:keyNotCounted"></a>`multipleTables:keyNotCounted` | The staged copy has no counts for a relationship key needed by the rule. | Refresh the staging statistics; **by hand** if the key still cannot be counted. |
| <a id="multipleTables:keyPartCounts"></a>`multipleTables:keyPartCounts` | A relationship between tables the worksheet reads has a different number of key parts at its two ends (one per equality of its condition), or none, so the worksheet's hand-off states no join for it. Listed after the worksheet's other blockers, and only when a hand-off is written. | **by hand**: take the relationship's condition from the workbook. |
| <a id="multipleTables:lookupAggregate"></a>`multipleTables:lookupAggregate` | A lookup calculation uses an aggregate other than SUM, AVG, MIN, MAX, COUNT or COUNTD. | **wait**, **by hand**. |
| <a id="multipleTables:lookupOfMixedLod"></a>`multipleTables:lookupOfMixedLod` | A lookup's FIXED input reads both sides of the relationship rather than only the one side. | **wait**, **by hand**. |
| <a id="multipleTables:manyToMany"></a>`multipleTables:manyToMany` | The lookup key is not unique on the proposed one side. | **by hand**: check the relationship and its source keys. |
| <a id="multipleTables:nullTest"></a>`multipleTables:nullTest` | A lookup calculation tests a one-side value for null, with unmatched many-side rows. | **wait**, **by hand**. |
| <a id="multipleTables:relationshipSettings"></a>`multipleTables:relationshipSettings` | The relationship has a non-default setting, or a key marked unique has duplicate or null values. | **by hand**: check the setting against the data. |
| <a id="multipleTables:unmatchedDimension"></a>`multipleTables:unmatchedDimension` | A dimension, filter or sort uses a lookup calculation with unmatched or null many-side keys, or a FIXED over a lookup partitions by a one-side dimension. | **wait**, **by hand**. |
| <a id="multipleTables:unmatchedMembers"></a>`multipleTables:unmatchedMembers` | A lookup worksheet groups by a one-side table with members not reached from the many side. | **wait**, **by hand**. |
| <a id="multipleDatasources"></a>`multipleDatasources` | The worksheet uses several data sources (blending). | **wait**, **by hand**. |
| <a id="columnType"></a>`columnType` | A staged column has a type the planner does not map. | **ask**. |
| <a id="caseVariants"></a>`caseVariants` | A text column holds values differing only in case, and Fabric would compare them differently from Tableau's collation. Found at run. | **ask**. |
| <a id="collation"></a>`collation` | A text column whose collation (the suffix names it) compares values in a way Fabric cannot match without knowing the data. `collation:accentInsensitive` applies at ICU primary strength (`S1`), including when the planner cannot read the name but it contains a separate `S1` token. It refuses offline too: without the staged copy's counts nothing says the column is plain ASCII. | **ask**. |
| <a id="statistics"></a>`statistics` | A rule needs a statistic of the staged data that is missing. Found at run. | **input**: run the command the message names. |
| <a id="timeOffGrid"></a>`timeOffGrid` | A worksheet reads a date and time field exactly (counts its distinct values, filters on a value, or computes with it) and the extract holds times finer than the model keeps (it keeps steps of 1/300 s; Tableau's extract keeps microseconds), so rounding could change a value, a mark or a filter. Found at run. | **wait**. |
| <a id="crossEngineComparison"></a>`crossEngineComparison` | A comparison between a value the query computes and one the derive step stages; the two engines can differ in the last bits. | **wait**. |
| <a id="groupingMembers"></a>`groupingMembers`, <a id="computedDimensionCombinations"></a>`computedDimensionCombinations`, <a id="tableCalcQuadraticWindow"></a>`tableCalcQuadraticWindow` | A query that would group by more members, or compute over more rows, than the capacity is measured to answer within its memory or time. | **by hand**, with a narrower query; or a larger capacity. |
| <a id="nameCollision"></a>`nameCollision` | A measure would share its name with a model column. | **ask**. |
| <a id="geocode"></a>`geocode` | A map whose places differ from Tableau's. Found at run. | **wait**; maps are experimental. |

## Planner blockers: level of detail and table calculations

| Name | In Tableau terms | What to do |
|---|---|---|
| <a id="nestedLod"></a>`nestedLod` | Nested level-of-detail expressions other than a FIXED aggregated directly inside another FIXED, or inside a row expression of another level-of-detail body: an INCLUDE or EXCLUDE inside, or a FIXED in another's dimensions. | **wait**, **by hand**. |
| <a id="lodInExpression"></a>`lodInExpression`, <a id="lodDimensionExpression"></a>`lodDimensionExpression` | An INCLUDE or EXCLUDE inside a larger expression, or with an expression as its dimension. An EXCLUDE inside an aggregate plans as a factor or divisor of a row value under `SUM` or `AVG`, or alone under `AVG`, `MIN`, `MAX` or `ATTR` (rule L-X); every other place is refused. | **wait**, **by hand**. |
| <a id="dynamicFixed"></a>`dynamicFixed` | A FIXED value that a context filter changes, in a form the planner does not cover. | **wait**, **by hand**. |
| <a id="fixedGrainAggregate"></a>`fixedGrainAggregate`, <a id="constantAggregate"></a>`constantAggregate` | An aggregation whose value depends on the number of rows, of a value that reads only FIXED values or no field, including inside a level-of-detail body that reads a nested FIXED value. | **wait**, **by hand**. |
| <a id="excludeDerivedDimension"></a>`excludeDerivedDimension` | An EXCLUDE of a field the view uses only through a date part. | **wait**, **by hand**. |
| <a id="tableCalcSort"></a>`tableCalcSort` | A table calculation runs along a sort the planner cannot reproduce: descending data source order, alphabetic order, conflicting sorts, or a measure sort or manual list it cannot rebuild. These plan: measure sorts over the whole grain, the proven nested shelf sorts at the mark, the EXCLUDE sort keys it supports across partitions, and manual ranks of listed members. | **wait**, **by hand**. |
| <a id="tableCalcOrdering"></a>`tableCalcOrdering`, <a id="tableCalcTextOrder"></a>`tableCalcTextOrder` | A table calculation whose addressing order is not total, or runs along text with no defined order. `tableCalcTextOrder:alias`: it runs, unsorted, along a field with aliases on members that are not text, or with two aliases that are the same text; Tableau orders such a field by its alias text, and how it orders those is not established. `tableCalcOrdering:discreteAggregate`: it runs along a dimension placed after a discrete aggregate on the same shelf, whose values Tableau orders the marks by first, and the calculation is partitioned, runs along several dimensions, is also sorted, or sits inside several such aggregates (one aggregate before the one dimension it runs along plans: it runs in the order of the aggregate's values, then the dimension's). | **wait**, **by hand** (sort the field explicitly, or remove the aliases). |
| <a id="tableCalcTotalTuple"></a>`tableCalcTotalTuple` | A total (TOTAL, a percent of total) that removes one column of a filter on several columns, such as an exclusion of marks, in a view with other filters. The query keeps the other filters only on the values that occur with the cell's member of the removed column, so the total would miss rows. | **wait**. |
| <a id="aliasOrderNeeded"></a>`aliasOrderNeeded` | A table calculation runs, unsorted, along a field with aliases, and two of its marks for different members show the same text (an alias equal to another member's text), whose order Tableau gives is not established; the query refuses rather than guess. Found at run. | **wait**, **by hand** (sort the field explicitly, or make the aliases distinct). |
| <a id="textExtremeUndecided"></a>`textExtremeUndecided` | A FIXED MIN or MAX of text (often a calculation that carries one label per partition) whose partition holds more than one text in the data; the query refuses rather than guess the order. Found at run. | **ask**. |
| <a id="quickTableCalc"></a>`quickTableCalc`, <a id="stackedTableCalcs"></a>`stackedTableCalcs`, <a id="tableCalcField"></a>`tableCalcField` | A quick table calculation other than running sum or percent of total; several on one field; a calculated field that is a table calculation. | **wait**, **by hand**. |
| <a id="tableCalcAfterMeasureFilter"></a>`tableCalcAfterMeasureFilter` | A total in a view with a measure filter, where whether the total sees the filter is not established. | **wait**. |

## Planner blockers: filters, parameters, sets, groups

| Name | In Tableau terms | What to do |
|---|---|---|
| <a id="filterControl"></a>`filterControl` | A filter control whose list of members or bounds has no established query. Blocks the control, not the worksheet. `filterControl:nothingTicked`: a state of a Measure Names control that ticks no measure, in which the worksheet shows nothing. A wired Measure Names control serves that state (the sheet shows nothing and sends no request); the name is raised only where no wired control serves it. | **wait**, **by hand** (write the control's domain query). |
| <a id="domainMember"></a>`domainMember` | A Measure Names control list member the planner cannot serve in every state (the suffix names why), leaving the control unwired without blocking its worksheet. | **wait**, **by hand**. |
| <a id="parameterControl"></a>`parameterControl`, <a id="parameter"></a>`parameter`, <a id="parameterFilter"></a>`parameterFilter` | A parameter control, or a use of a parameter, in a form the planner has no rule for. | **wait**, **by hand**. |
| <a id="topNFilter"></a>`topNFilter` | A top-N or bottom-N filter in a form the planner has no rule for. `topNFilter:alias`: the filtered field has aliases, so which member wins a tie at the cut depends on an order the model does not carry. | **wait**, **by hand**. |
| <a id="conditionFilter"></a>`conditionFilter` | A condition filter (the Condition tab of a filter) in a form the planner has no rule for. A condition that reads only the filtered field, compared with numbers or dates, is planned; the rest block by form: `:parameter` (it reads a parameter) and `:text` (it reads text), until a capture judges them, `:aggregate` (it reads an aggregate, a level-of-detail value or a table calculation), `:field` (it reads another field), `:derivation` (the filter is on a date part or another derivation of the field), `:members` (the condition is tested on a selection that is not every member), `:action` (an action sets it), `:dataSourceParameter` (a data source filter whose condition reads a parameter), `:type` (the condition is not true or false), `:unresolved`. | **wait**, **by hand** (write the condition as a filter in the worksheet's query). |
| <a id="contextFilter"></a>`contextFilter`, <a id="datasourceFilter"></a>`datasourceFilter`, <a id="measureFilter"></a>`measureFilter`, <a id="tableCalcFilter"></a>`tableCalcFilter`, <a id="rangeFilter"></a>`rangeFilter`, <a id="memberRangeFilter"></a>`memberRangeFilter`, <a id="memberFilterStage"></a>`memberFilterStage`, <a id="relativeDateFilter"></a>`relativeDateFilter`, <a id="measureFilterAcrossGrains"></a>`measureFilterAcrossGrains`, <a id="undecidedFilter"></a>`undecidedFilter` | A filter of that kind or stage in a form the planner has no rule for. | **wait**, **by hand**. |
| <a id="filterMember"></a>`filterMember` | A filter member that cannot be read as a value of the column's type (the message quotes it). | **by hand**: write the member as a literal of the column's type in the worksheet's query. The worksheet is finished only when its query's check against Tableau's rows (gate G1) passes; a query that runs is not enough. |
| <a id="selectionFilter"></a>`selectionFilter`, <a id="quotedMember"></a>`quotedMember` | A filter selection or member the planner cannot read exactly. | **ask**. |
| `selectionFilter:topNSet`, `:conditionSet`, `:set`, `:markGroup`, `:actionGroup`, `:group`, `:setControl`, `:dataSource` | A set or group on the Filters shelf with nothing selected, other than a set listing members of one field (which is planned): a top-N set, a condition set, another kind of set, a group made by selecting marks in a view, the group a filter action creates, any other group, a set shown as an In/Out control, or a set in a data source filter. | **wait**, **by hand** (a top-N set on the Filters shelf keeps what a top-N filter on the set's field keeps). |
| <a id="nullMember"></a>`nullMember` | A saved selection of marks with a null value in a mark: what Tableau keeps for it is not established. | **ask**. |
| <a id="set"></a>`set`, <a id="inSet"></a>`inSet` | A set used other than as a true/false value in a calculation, a computed set, or IN against a set in a form not covered. | **wait**, **by hand**. |
| <a id="group"></a>`group`, <a id="bin"></a>`bin` | A group or bin the derive step cannot write exactly. | **wait**, **by hand**. |
| <a id="combinedField"></a>`combinedField` | A combined field. | **wait**, **by hand**. |
| <a id="clock"></a>`clock` | `TODAY()` or `NOW()`. `clock:asOf` means the plan was made without a reading of the clock. | **input**: pass `--as-of <instant>[<zone>]`, for example `--as-of "2026-01-31T09:00:00Z[America/Los_Angeles]"`. Other `clock:` forms: **wait**. |

## Planner blockers: filter actions

| Name | In Tableau terms | What to do |
|---|---|---|
| <a id="unservedAction"></a>`unservedAction` | A selection of an on-select filter action that the plan does not apply to its target. The target's query module leaves those states unserved, and the scorecard names each one (a failed check of the modules gate). | **wait**, **by hand**. |
| <a id="actionFilter"></a>`actionFilter`, <a id="actionFilterField"></a>`actionFilterField`, <a id="staleActionField"></a>`staleActionField`, <a id="selectionFieldAbsent"></a>`selectionFieldAbsent` | An action filter whose state is not read, or whose generated field is used. | **wait**. |

## Planner blockers: functions and expressions

| Name | In Tableau terms | What to do |
|---|---|---|
| <a id="function"></a>`function` | A function with no verified mapping to Fabric (the suffix names it), a table-calculation or volatile function, or one not reproduced by design. On a data source Tableau does not read from a Hyper file (no enabled Hyper extract and no connection to a Hyper file), `function:STR(date, live)`, `function:STR(real, live)`, `function:DATEPARSE(live)` and `function:INT(text, live)` name `STR` of a date column, `STR` of a real, `DATEPARSE` and `INT` of text: each mapping follows Hyper's results, which were not observed on such a data source. On such a data source, `function:FLOAT(text, live)`, `function:DATENAME(live)` and `function:PERCENTILE(live)` name `FLOAT` of text, the month or weekday name of `DATENAME`, and `PERCENTILE`: each mapping assumes Hyper's results, which were not observed on any data source. `function:REGEXP_MATCH(live)`, `function:REGEXP_EXTRACT(live)`, `function:REGEXP_EXTRACT_NTH(live)` and `function:REGEXP_REPLACE(live)` name those functions on such a data source: the mapping assumes ICU's regular expressions, which Tableau documents for its extracts; Tableau's results were not observed on any data source, and on a live connection the database's own regular-expression dialect decides the result. `function:STR(real)` also refuses offline: without the staged copy's statistics nothing says how many decimal places a real column's values have. | **wait**, **by hand**. |
| <a id="aggregate"></a>`aggregate`, <a id="operator"></a>`operator` | An aggregation, or an operator for its operand types, with no verified mapping. | **wait**, **by hand**. |
| <a id="dax"></a>`dax`, <a id="spark"></a>`spark` | An expression without a verified DAX or Spark SQL form (the suffix names it). | **wait**, **by hand**. |
| <a id="datePart"></a>`datePart` | A date part that depends on date settings the planner cannot honour (start of week, fiscal year, ISO quarters). | **wait**, **by hand**. |
| <a id="derivation"></a>`derivation`, <a id="measureDerivation"></a>`measureDerivation`, <a id="measureRole"></a>`measureRole` | A field derivation the planner does not apply. | **wait**, **by hand**. |
| <a id="generated"></a>`generated` | A field Tableau generates: latitude, longitude, geometry, forecast indicator, number of records. | Maps: **input** `--experimental-maps`; forecast: **not supported**; otherwise **wait**. |
| <a id="literal"></a>`literal`, <a id="untypedNull"></a>`untypedNull`, <a id="ifBranchTypes"></a>`ifBranchTypes`, <a id="ifCondition"></a>`ifCondition`, <a id="rowValueInAggregate"></a>`rowValueInAggregate`, <a id="aggregateInRowExpression"></a>`aggregateInRowExpression`, <a id="booleanAcrossGrains"></a>`booleanAcrossGrains`, <a id="calcDepth"></a>`calcDepth` | An expression the planner cannot type or read exactly. | **wait**, **by hand**. |
| <a id="invalidExpression"></a>`invalidExpression`, <a id="unresolvedCalc"></a>`unresolvedCalc`, <a id="unresolvedReference"></a>`unresolvedReference`, <a id="unresolvedField"></a>`unresolvedField`, <a id="unresolvedFilterField"></a>`unresolvedFilterField`, <a id="unresolvedInstance"></a>`unresolvedInstance` | A calculation with a syntax error or a reference that does not resolve. Often already broken in Tableau. | Check the workbook in Tableau first; then **ask**. |

## Names to ask about

Every name marked **ask** above: its remedy is not established. Report them with counts
([reporting.md](reporting.md)).
