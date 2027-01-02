# Limits

What the tool does not do today, and the platform limits you will meet when you run it. The
[README's Status](../../README.md#status) has the latest measured census counts.
The tool's figures below are as of the merge of 2026-12-15 (a census of 300 public workbooks and
a batch of the 8 samples, on the tree as merged), unless a line gives another date.

## What the tool does not support

1. **Capture from Tableau Server or Tableau Cloud with a sign-in.** It is designed, not built.
   Capture works signed-out on Tableau Public only. Without a capture the tool plans and generates
   an app, but cannot check the app against Tableau.
2. **Data that is not an extract inside the workbook**: published data sources and live
   connections (`unstagedSource:notExtract`). No workbook of the census has one as the only
   source of a worksheet, so the census cannot measure how often it blocks. The census's 128
   worksheets in 25 of 300 workbooks blocked by `unstagedSource` all have an extract the tool
   cannot read: 112 worksheets in 22 workbooks an extract in the older `.tde` format, which
   refreshing the extract in a current version of Tableau upgrades, and 16 in 3 a Hyper extract
   without the metadata records that map its fields ([blockers.md](blockers.md)).
3. **Row-level security and user filters.** They are not migrated. The app's connector queries
   the semantic model as the viewer, so row-level security defined on the model applies once
   someone defines it.
4. **Maps** only behind `--experimental-maps`. The bundled gazetteer lacks small places outside
   the US. A map takes the clicks inside its drawing area, also where another zone that is not a
   map lies on top of it: a filter or other control there does not answer a pointer, nor does one
   in a panel that a button or a parameter's value opens there. The marks of the map are also
   drawn over that panel. When the app decides whether a viewer can close a panel again (item 8),
   it does not ask whether a map takes the click.
5. **A worksheet inside a tooltip, stories, forecasts, extensions.**
6. **Automatically finishing what is left.** The tool writes bounded briefs and rechecks edits,
   but does not drive an agent ([Finishing with an agent](finishing-with-an-agent.md)).
7. **Two workspaces in one live batch** is unit-tested only. Several site time zones is a
   setting in the manifest (`time_zones`); the tool does not discover them.
8. **Zones that Tableau shows or hides by a value (dynamic zone visibility)** follow that value
   in the app in two cases: they take turns with each other, or they are panels that float on the
   dashboard itself, outside every container, and open over it. The value must be a yes/no
   parameter, or one with a list of at most 100 whole numbers or texts, that a viewer can set on
   that dashboard. A click on a chart counts as a way to set it only when the app answers the
   action that sets it and refuses no other action of that chart. An on-select action counts here
   also when only zones read the parameter that it sets. Where a dashboard follows that parameter
   and the app refuses the action, the whole click of a drawn chart whose marks carry the action's
   field is refused, also what it did without that parameter, and a panel that only this click
   could close stays as saved: in the census of 300 public workbooks (2026-12-31) this stopped no
   click or panel that worked before. Where no dashboard follows that parameter, the action is only
   left out, but it can keep the app from following another parameter that only zones read and only
   this chart sets. The app does not foresee every refusal. It still counts a click with a
   value that the parameter does not allow. It can also miss the refusal of an action that filters
   a chart closed at opening or the list of values of a filter control. Zones that take turns with
   each other must stand in the same container at the same rectangle, with one exception, and each
   value must show exactly one zone in each such place. The exception is two worksheets that take
   turns by a yes/no parameter: they may be saved at different rectangles, and the app then draws
   the one that is closed at opening in the place of the other. Tableau did so in all 12 such places
   of the census, which are on four dashboards of one workbook (2027-01-01). For this the two must
   be alone in a horizontal or vertical container that the app draws at its saved size and that
   floats or lies in one that floats, the open one must fill that container, and the closed one must
   not have a fixed size. In the 12 places it is a horizontal container that lies in a floating one;
   the other forms were not seen in Tableau. Only a place of floating panels may also stand empty.
   Where some value leaves a place empty, the app follows the parameter only when, at each value
   that shows one of its zones, the viewer can set it again: with its control, or with a click that
   the app answers on a chart whose query is planned in every state. That control or chart must be
   on the dashboard at that value, or come up with a show/hide button that is, and nothing that the
   value shows may lie over it or over that button. The app asks this for each parameter alone. It
   does not ask what else lies there: what is always open, or what a button or another parameter
   opens. Nor does it check that a mark stands there, or that the click sets the value that closes
   the panel. Where every value fills each place, the app asks only that a control of the
   parameter, or a click that the app answers, is there at opening or behind a show/hide button: it
   can then go with the zone that holds it, and the chart may lack a query. The conditions must be
   plain tests of the parameter and agree with the saved visibility. No other condition that reads
   a parameter, and no show/hide button, may act on these zones, on a zone inside them or on a
   container around them.
   What the app draws inside a panel that opens closed comes up with that panel, also when it was
   hidden on its own. The app follows a parameter on a dashboard for all its zones or for none.
   Every other such zone stays as it opens: changing the value does not reveal a zone hidden at
   opening or hide a zone shown at opening. That includes a panel inside a container that opens
   where nothing else takes its place, and zones that move others. The app names this omission
   (`zoneVisibility`) when it matches the driver of a drawable zone to a parameter or a calculation
   that reads one. It does not name a zone driven by a calculation that reads no parameter or by
   a field it cannot match. If a button or chart that led back from a click stood in a zone hidden
   at opening, that way back is missing too: see item 13.
   The app draws a panel at the rectangles that the workbook stores. Tableau can lay a closed
   panel out again when it opens, and parts of it can then differ in height: so it did in two of
   three panels of one dashboard (2026-12-29).
   Ordinary show/hide buttons are a separate control. The app draws one only when the zones it
   switches float, open in the same state and have no other button. Else its place shows a notice.
   If the button is itself hidden when the dashboard opens, its place shows nothing, or a notice
   once a parameter's value opens the panel around it. Whether a second click on the mark that
   opened a panel closes it again depends on that mark: see item 12.
9. **Sideways scrolling.** Where a chart with many repeated columns is too wide for its zone, the
   app draws narrower columns, also where Tableau would let you scroll sideways. Its column headers
   can then be cut short, down to a single "…". Some charts stay wider than their zone: a chart
   with one column, a chart whose long labels need more room than the zone has, and some charts
   whose columns are still wide, which the app does not narrow.
   A table whose row headers leave too little room stays wider than its zone too, and you cannot
   scroll it sideways where Tableau would let you. If its rows scroll, it is cut at the edge of its
   zone; if not, it runs on past that edge, into what lies beside it or off the page. No check
   reports a header that is cut. The drawing check (G4a) fails a chart whose plot area runs more
   than 2 px past the left or right edge of the room inside its zone, also when its row headers
   push it there. It does not judge column headers, axis text, or the upper and lower edges. Row
   headers that show their field's name count with the plot area, so a table without rows can fail
   by its row headers alone. A worksheet's own tab is drawn at the size of Tableau's window when
   the data capture lists it as a tab of the published view, or when the rendered view given to
   the run read it by itself: as a tab of the published view or, in a view taken with
   `oracle evidence --whole-workbook`, at its own address or at that of a dashboard that shows it.
   Otherwise it is drawn at 1000 by 800 pixels, and a wide table can fail there though it would
   fit in Tableau's window. At the size of Tableau's window a chart can still run past its zone.
   A chart that stays inside its zone can still be drawn wrong.
10. **Labels that appear on selection.** Where the author set the labels of a marks card, other
    than a text card, to show only on selected or highlighted marks, the app does not draw them.
    Selecting or highlighting a mark does not bring them up. Neither the app nor the scorecard
    says so; `rayfin-migrate visual <workbook>` lists each such card (`VIS0703`, "the card draws no
    labels").
11. **Custom shape images.** The app does not draw the images a workbook uses as marks. In a chart
    whose card uses one image for all its marks, it draws a circle in the image's place and names
    the image (`ASM0110`). If every pixel of that image is fully transparent, it paints nothing, as
    Tableau does, and does not name the image; the label, the tooltip and the actions stay. Without
    a label, such marks do not show which one is selected. The area that answers a pointer is that
    of the app's own mark and can be smaller than the image.
12. **A click that clears a selection instead of making one.** Clicking the one selected mark of a
    worksheet clears the selection, and a further click selects the mark again. This is so even when
    the parameter that the mark set has changed since. The click that clears leaves each parameter
    as it is unless the workbook sets a value on clearing. If the app refuses a click, for example
    because the parameter does not allow the value, the selections and the parameters stay as they
    are. The app clears the selection for you when all that the worksheet's marks do is set
    parameters that keep their value on clearing, and you select a mark that sets one of them on
    another worksheet of the same dashboard. A worksheet of that kind also keeps no selection
    after a click on it that leaves it shown nowhere on the dashboard, when the app shows or
    hides each of its places there by a parameter and its marks set one of those. In other
    cases the selection can stay, for example when the worksheet also filters or starts a
    highlight, or when you change the parameter in its control. Reset (item 13)
    clears every selection. A worksheet that stands on several dashboards has one selection for all
    of them. A mark can look different after a click and still be the selected one, for example
    when only a measure on its size has changed.
    Tableau itself varies here. In one of the two Tableau views measured (2026-12-29), a second
    click on a button whose look had changed only cleared the selection, and the parameter kept
    its value. In the other, the same two clicks did that in one run, and in another run the
    second click set the parameter again.
    Some marks let go as soon as they are clicked, as in Tableau: the workbook filters the clicked
    chart from one constant to another so that no mark stays selected. The click runs the chart's
    actions and then clears each one: a filter or a parameter as the workbook says, while a
    highlight has no such setting in the app and ends with the click that starts it. Another click
    on the same mark runs them again. In three Tableau views (2026-12-30) no mark of the clicked
    chart was selected after such a click and its filter was open again; in one of them the rows
    were read too. A click that also filters by a real value or starts a highlight was not seen
    there. If the app refuses one of the actions, it refuses the click and nothing changes. On a
    chart where it has left out all of the click's actions, the mark stays selected.
13. **A way back that is missing, and Reset.** A click can change a parameter or a filter that
    nothing else in the app changes back, because the author's way back stood in a zone the app
    does not show or in an action it leaves out, or stands on a chart that the click itself leaves
    without a query. Such a click can lead to a chart the app has no query for.
    While a parameter, a filter or a selection is away from the state the app opened in,
    the app shows a button, "Reset", at the top right of the page, above the dashboard. It is the
    app's own, not the author's. A selection counts also while its worksheet is hidden or on another
    dashboard. A click that hides its own worksheet can leave no selection (item 12). When such a
    click sets the parameters back, the button goes, if nothing else is away. When the way back is
    on a worksheet that stays shown, its own mark can stay selected, and then the button stays. A
    press returns every parameter, filter, selection and highlight
    on all dashboards, puts panels back as they opened and takes tables back to their first rows.
    The dashboard shown stays. On a page taller than the window, the button scrolls away with the
    top of the page.
    Reset returns the state, not the data of that moment. Charts and filter lists are drawn from
    the answers the app has kept. Where it has kept none for a query it can send, it asks the model
    again, so that chart or list can show newer data. A chart the app has no query for in the state
    it opened in shows what it showed then and asks nothing. To read everything again, reload the
    page. If a new day has begun, queries that read today's date use it after a press. A parameter
    that opens on a field's value returns to the workbook's saved value if you changed it before
    that value arrived; if the value could not be read, the message shown at opening returns.
    A panel opened with its own button, a mark selected on a chart without an action and a scrolled
    table do not bring the button up. Close the panel with its own button.
14. **A chart that cannot be drawn.** When a worksheet's rows arrive and its chart then fails, the
    app shows in the chart's place "This chart could not be drawn." and the reason the component
    library gives. The chart is still missing: the text only says why. A worksheet whose query has
    not been written says that instead. One that uses a Gantt layer with no continuous field on rows
    or columns, and is not drawn as a map, is a placeholder that gives its own reason.
    The library's reason is technical, in English, and can name a field.
    In a small zone the text scrolls. The text goes when the chart is next drawn without an error.
    An error that first occurs when a mark is selected or highlighted is not shown, and a map can
    leave out its labels without saying so. To hide the text, add
    `[data-rfm-failure] { display: none !important; }` to `packages/frontend/src/global.css`: the
    chart's place is then empty, except for its title.

## What is not verified

- **Interactions.** The interaction gate (G3) cannot be evaluated on most of the 8 samples; the
  [README's Status](../../README.md#status) has the latest count. Parameter and filter controls are
  generated. Filter actions
  are mostly not served: on the 8 samples, 160 interaction states on 36 worksheets in 2 workbooks
  are refused, each by name.
- **Visual identity.** No sample passes every gate. The [README's Status](../../README.md#status)
  has the latest results of the strict visual comparison (G4c) and of layout (G4b). See
  [reading-results.md](reading-results.md). G4a checks whether a filled bar or Gantt mark has
  extent, not whether it has the correct dimensions. A mark a fraction of a pixel wide passes if
  its other side is not zero. A mark whose size value is zero, and the bars and cells of a total,
  are not checked for extent. A border gives a bar a nonzero box even when its fill has collapsed,
  and a bar on a logarithmic axis with a fixed range can have a box and still be painted without
  length. A bar can also have no length in Tableau and still be counted as hidden: when its value
   is exactly where a logarithmic axis starts or, for a bar that a discrete field splits with
   stacking switched off, where a fixed range above zero starts, or is only rounding noise beside
   the range of its axis (1e-11 on an axis that reaches 1,000,000).
- **Fixed chart ranges.** On a linear number axis fixed to a range entirely on one side of zero,
  the chart hides what lies past its pane, in both directions. The drawing check still counts a
   mark hidden this way as drawn. A label at the edge can be cut, or lost when it lies wholly
   past the edge; even a card title can lose half its text. With both bounds below zero, a chart
   whose bars or areas have stacking switched off and are split by a discrete field still draws
   from zero. Equal, reversed and one-sided bounds, date and log axes and ranges that contain or
   touch zero draw as before unless the pane's other axis hides what lies past it; on a range
   containing zero, marks beyond the ends can still squeeze the pane. Hiding marks past a fixed
   range was not compared with Tableau.
- **Saved map views on charts.** Where a worksheet is drawn as a chart, an authored latitude or
  longitude axis fixed at both ends with a bound beyond 360 is taken for a saved map view in
  metres and drawn with an automatic range, also when the author typed that range. The test reads
  one axis at a time: it misses a saved view if both bounds on that axis are at most 360 m from
  the equator or zero meridian, or if only one end is fixed.
- **Fields in worksheet titles.** For a field the chart does not query, a title shows the state
  of the filter the worksheet saved on it. When exactly one filter input of the app sets that
  filter, and it lists text or whole-number members, the title shows them and changes with it;
  a second saved filter on the field that no input sets is not counted. Without an input it
  shows `All`, and only when the saved filters on the field keep every member and no sheet
  filter is empty from an action. When an action filters the field in a filter input of its
  own, beside the filter the worksheet saved, the title leaves the field out, also where the app
  leaves that action out. Of the fields the
  chart does not query, a part of a date other than the year (month, quarter, week, weekday,
  day) is left out when the app has a filter input for it, because the app would print its
  number. Any other field value the app does not have is left out; a placeholder the app has no
  value for, such as `<Page Name>`, is drawn as written; both are reported. For exactly three
  members, `A, B, C` is the app's own form; it was not compared with Tableau. A field reference
  that the author split across runs of different style, in a title or a text object, is still
  drawn as written, and the report may not say so; none of 300 public workbooks has one. A
  label or tooltip line with a field the workbook no longer has is not drawn. A Text mark shows
  no text when every line of its own text has such a field; its marks stay. No capture shows
  what Tableau draws in that case. A field reference written in one style is not drawn as its
  raw spelling in a title, a text object, a label or a tooltip.
- **Labels of circles and shapes.** Outside maps, a label stands on, to the left or to the right of
  its mark where the author set that side. A label to the left or the right is moved sideways to
  stay inside its pane, and can then cover its mark; only the label of a mark outside a fixed range
  is not moved. A label wider than its pane starts at the pane's left edge and runs past the right
  one, or is cut there. A label that stands on its mark is not moved, so it can run past the pane or
  be cut on either side. The app draws a circle in place of a custom image, and a circle or shape at
  its own size where neither a field nor the width of the column sets it (`ASM0110`). A label on its
  mark can then hide a mark that Tableau draws larger. No label is moved up or down, so one at a
  pane's top or bottom can be cut.
  The distance is taken from one mark size for the whole card, which is not the author's; where a
  field or the width of the column sets the size, the label can start on a large mark. A label set
  above or below its mark stays at the app's own place, and a side set with it is left out;
  `rayfin-migrate visual <workbook>` lists it (`VIS0704`), but neither the app nor the scorecard
  says so. A label with Tableau's automatic side stays at the app's own place too, without a
  report. A map places labels by its own rule: a side set there is left out without a report, and
  so is above or below on the coordinates Tableau generates. On the author's own coordinates,
  above or below is listed (`VIS0704`).
- **Tooltips.** Tooltips are compared with Tableau's, worksheet by worksheet, on the marks
  Tableau's evidence capture hovered over, and a tooltip that differs fails the worksheet even when
  its numbers are right
  ([reading-results.md](reading-results.md#tooltips-why-a-worksheet-with-the-right-numbers-can-fail)).
  As of the merge of 2026-12-15, on the 8 samples 565 of 592 compared tooltips agree. By
  worksheet: 68 agreeing, 3 differing, none where the app shows none, 13 switched off on both
  sides, and 32 not evaluated (12 where the hover missed, 11 not drawn, 9 without evidence). Each
  of the 3 that differ fails its worksheet with its numbers right. A worksheet published only as a
  tab is compared on its own page, from the hovers the capture made on that tab, like one on a
  dashboard.
- **The edges of a text range under a case-insensitive collation.** Whether Tableau keeps a member
  beside an end of a text range ("Alabama to Wyoming") where its collation and the model's
  comparison weigh punctuation or accents differently is not measured; a run with Tableau's data
  catches a difference in the value gate, and a run without it reads `passed, not fully
  evaluated`.
- **A FIXED MIN or MAX of text answers only where each partition holds one text.** Elsewhere the
  query refuses and the worksheet is blocked at run (`textExtremeUndecided`). The check reads the
  whole staged table, not the rows the view keeps, so a partition the view filters out can refuse
  the query; evaluating the check under the query's filters would narrow it, and is not built.
- **`DATEPARSE` reads text as Tableau's extract engine (Hyper) does.** Its rules were measured on
  Hyper itself, in English (United States) and English (United Kingdom); names in another workbook
  locale block (`function:DATEPARSE(locale)`). A workbook on a live connection has Tableau hand
  `DATEPARSE` to its database, whose reading is not measured. Month names, quarter names and the
  12-hour clock are not yet compared with Tableau's view; a year below 1900 (DAX) or below 1 (Spark),
  which Hyper reads, is null.
- **An area chart beside a table calculation is not padded.** Tableau adds an empty mark where a
  series lacks a point of the axis; whether a table calculation, a measure filter, a computed
  dimension or missing values shown sees those marks is not measured. So the query is not
  padded, and it checks that every series has a value at every point of the axis; where one does
  not, the query refuses and the worksheet is blocked at run (`areaPaddingNeeded`). A line or
  area chart over headers (or lines and areas together) is padded along its innermost header when
  its marks card holds one colour field and nothing else; with more on the card, or beside such a
  calculation, it is checked the same way.
- **A position-based table calculation over a grid Tableau completes is not padded.** Before
  `INDEX`, `FIRST`, `LAST`, `SIZE`, `LOOKUP` or a moving window over discrete dimensions on the
  shelves, Tableau adds an empty mark for every combination of their members that has no data,
  and those marks count for positions. The query adds none: it checks that every combination
  already has its row, and where one does not, the query refuses and the worksheet is blocked at
  run (`domainCompletionNeeded`).
- **Speed at your scale.** Load speed is measured on two dashboards. It is not measured across
  many apps or at your data sizes.
- **Your portfolio.** Every number in this repository is measured on public workbooks. Nobody
  knows yet whether yours is easier or harder.

## Platform limits you will meet

These are limits of Microsoft Fabric and its APIs, as its public documentation states them or as
observed from outside while running the tool. This project does not speak for the platform.

| Limit | What it means for you | Source |
|---|---|---|
| A workspace holds at most 1,000 items. | Observed while running the tool: a deployed workbook leaves 3 items (the semantic model, the app backend and the connector). So one workspace holds at most 332 deployed workbooks, and 5,000 workbooks need at least 16 workspaces. | Public documentation: the "Workspaces" article, section "Considerations and limitations" ([learn.microsoft.com](https://learn.microsoft.com/en-us/fabric/fundamentals/workspaces)). The 3 items per workbook are observed. |
| Deleted items stay in the workspace's recycle bin for a retention period (3 to 90 days, set by the tenant's administrator) and count toward the 1,000. | With soft deletes and one run a week, a workspace holds about 166 workbooks. | Public documentation: the "Workspaces" article, section "Workspace recycle bin" ([learn.microsoft.com](https://learn.microsoft.com/en-us/fabric/fundamentals/workspaces)); [Items - Delete Item](https://learn.microsoft.com/en-us/rest/api/fabric/core/items/delete-item). The 166 is computed from the observed 3 items per workbook. |
| Only workspace admins can delete items permanently. | The tool deletes its job notebooks permanently (`hardDelete`) and `fabric clean` deletes permanently. Give the account that runs the tool the workspace **Admin** role, or deleted notebooks fill the recycle bin. | Public documentation: the "Workspaces" article, section "Workspace recycle bin" ([learn.microsoft.com](https://learn.microsoft.com/en-us/fabric/fundamentals/workspaces)). |
| 120 query requests per minute per user on the Execute Queries API. | A gate run, which reads the model through that API, can be throttled when it sends many queries. The tool paces itself under the documented limit. | [Datasets - Execute Queries: limitations](https://learn.microsoft.com/en-us/rest/api/power-bi/datasets/execute-queries) |
| A result of 1,000,000 rows or more is treated as possibly incomplete. | The tool reports such a query as failed rather than compare it. | The tool's own guard (`MAX_STATEMENT_ROWS`). With no `resultSetRowCountLimit` the connector returns every row ([Semantic models](https://rayfin.ai/docs/connectors/semantic-models)). |
| The first load after an idle pause can take several seconds. | The first viewer after a quiet period waits. | Observed while running the tool; not documented. |

## Capacity and time

Measured before the merge of 2026-12-15; not remeasured since.

- Runs were made on F8 and F16 capacities.
- About 5 minutes per workbook in a wave of 12 (59.8 minutes for 12 workbooks); about 11 minutes
  for one workbook from scratch; seconds when run again unchanged. Capturing the evidence for the
  visual comparison takes 1.5 to 3.5 minutes per workbook.
- On 100 million rows on an F16: of 103 query forms, 67 were within budget, 14 at the edge, 9 over
  and 13 failed (12 of the 13 group by about ten million members). The planner now refuses such
  queries by name (`groupingMembers`).

## Open problems in the tool

- On a fresh clone, `npm run build` builds the component library before anything that needs it.
  Building one example app alone (`npm run build -w <its package>`) does not: run
  `npm run build:kit` first (see [getting-started.md](getting-started.md)).
- The census over your own folder is one command (`census run --from`). What remains rough: its
  default time limit of 180 seconds per stage is close to what the largest workbooks need (in the
  census of the merge of 2026-12-15 the slowest plan took 159.5 seconds; before that merge one
  public workbook's plan took 5 minutes), so pass `--timeout 1200` on a portfolio; and
  `report.json` holds the id of every workbook that ran, taken from your file names, so share the
  tables of `report.md` rather than the JSON.
- Without an evidence capture (`oracle evidence`, passed to `run` with `--evidence`), the strict
  visual comparison G4c is not evaluable: the run reads `passed, not fully evaluated` (exit code
  5) at best, never `passed`. See [getting-started.md](getting-started.md#6-end-to-end-on-microsoft-fabric).

Licensing and notices still open (see [THIRD-PARTY-NOTICES.md](../../THIRD-PARTY-NOTICES.md)):

- A binary release would need generated notices for the Rust dependencies it links (including the
  `webpki-roots` and `unicode-ident` licence texts); none are generated yet.