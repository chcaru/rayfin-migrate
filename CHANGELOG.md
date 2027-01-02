# Changelog

Entries dated before this repository's first commit describe merges in a private tree, whose
history is not published.

What each merge to `main` changes for someone who runs the tool, newest first. Read the entry
before you rerun a workbook: it says which results can move and why. Tableau numbers are measured on
public workbooks; the README's [Status](README.md#status) section defines each of them,
and [reading a result](docs/user/reading-results.md) explains the terms. In every entry, a census
count of worksheets that plan or convert is of worksheets planned without the data: a run with
the data can refuse some of them when a key repeats or text differs only in case.

## 2027-01-02: Show what a chart lacks with a mark instead of a line of words

After you rerun a workbook, a chart that lacks a reference line, a band or a box plot has a small
mark at the top right of its plot, the letter i in a circle. Point at the mark, tap it or reach it
with the Tab key, and it shows the sentence that stood at the top of the chart before: "A line, band
or label is missing; the scale may differ." The cost: a glance, a screenshot and a printed page
show the mark and not the words. The mark also covers what the chart draws in that corner, and a
data mark under it cannot be pointed at or clicked there; while they are open, the words cover the
plot below the mark. A chart with the mark has one more stop for the Tab key.

The sentence took a line of 16 pixels from the plot; the mark takes none, so the plot has the size
and the place it would have without the notice. A scrolling table no longer budgets a line for
the notice when it decides which rows fit. In the offline census of 300 public workbooks, 35
worksheets in 15 workbooks have this omission, on 46 zones and worksheet tabs. Ten of the
worksheets have no written query (14 placements): in the finished app they show neither the line
nor the mark. On two pages of one workbook the old line moved a chart's rows down against others
that share its row headers; the mark removes that shift, not other differences. On one of those
pages the chart has no written query. In browser checks with saved data, the old line was cut in
three zones with positive width; the mark showed the whole sentence there, wrapping it as needed.
The chart in one of the three has no written query. Six zones have no width and still show nothing.

A screen reader gets the sentence in the chart's description as before, and now also as the name of
the mark. The report and the migration records say what they said. No plan, query, omission or
assembly outcome changes: in each app only the copied library does.

This closes two limits: that the sentence takes a line of the plot's space, and that a narrow zone
cuts its end. The sentences that stated them are removed from the entries "Leave out a box plot by
name instead of drawing an average line" and "Say when a chart lacks a reference line the tool
leaves out".

## 2027-01-02: Show a placeholder for a Gantt chart that has nothing to place its bars

After you rerun a workbook, a worksheet that uses a Gantt layer with no continuous field on rows or
columns, and is not drawn as a map, shows a placeholder: "Not migrated", the worksheet's name, and
"Shelf layout: no continuous field places the Gantt bars". The component library needs such a field
to place the bars, so these charts never drew, whatever their data. Before, the app showed "This
chart could not be drawn." once rows arrived or, where the query was not written, a notice that said
so. The app now sends no query for such a worksheet. If its query was never written, the app keeps
the `.remainder.md` file that asks for it, but a query alone does not draw the chart. The report
counts the worksheet as a `shelves` placeholder and no longer as drawn. The placeholder does not
recreate the Tableau view. The generated page tests no longer ask such a worksheet to draw: a test
that failed on it can pass with nothing more drawn.

The app drops these charts and their scales, so the colour and size legends that read them become
`legend` placeholders. Such a placeholder says "Not migrated" and names the legend's field as the
workbook stores it, which can be an internal name. A legend that showed its colours or sizes
although its chart was not drawn no longer shows them. The placeholder of a worksheet with dashboard
actions lists those that start from it as left out. The charts had no marks to select in the earlier
app. Where a worksheet's placeholder is small, it begins with the name, and the rest is reached by
scrolling inside it, with the wheel or from the keyboard. Where another object of the page lies over
it, only the keyboard scrolls it.

In the offline census of 300 public workbooks, 13 worksheets in five workbooks become placeholders,
with and without `--experimental-maps`: the 13 that "A chart that cannot be drawn says so", below,
counts. Seven had written queries that the apps no longer send. Eleven of the worksheets appear when
a page opens; two are in panels that buttons open. Four legends in one workbook become placeholders.
Three of them showed colours or a size in the finished app: two beside a worksheet with a written
query, and the colour legend beside one without. In one other workbook, nine dashboard actions are
no longer wired. No chart that drew is lost: the other 348 worksheets with a Gantt layer that the
report counted as drawn still count. The counts of worksheets that plan and apps that are complete
stay the same. With `--experimental-maps`, 216 of 690 dashboards have a written query behind every
worksheet they show at opening, down from 217. Without it, 196 of 690 still do.

## 2027-01-02: Begin a worksheet's placeholder with its name

After you rerun a workbook, the placeholder of a worksheet begins at the top of its box when its
words do not fit: first the worksheet's name, then why the app does not draw it, then what else is
left out. Scroll inside the box to read the rest. A word wider than its line goes on in the next,
so the words of a narrow placeholder can take more lines and then scroll. Before, the words were
centred and cut at the box's edges, so a long list of left-out actions could push the name and the
reason out of view, and nothing said so. The name and the scroll bar take room, so a placeholder
can show fewer words of the reason at once than before. A box too small for a line of text still
shows none, or a part of one, and in a very narrow box letters stay cut at the right. A placeholder
whose words fit in height and width is drawn as before. So is that of a legend, an image, a control
or another dashboard object, which has a name and lists no reasons: where its name does not fit, it
is still cut.

In the offline census of 300 public workbooks with maps off, worksheets have 611 placeholders on
the pages of the apps, dashboards and worksheet tabs, in 148 workbooks (a worksheet on two pages
counts twice). The words of 144, in 34 workbooks, do not fit; of these, 118 in 26 workbooks had the
name wholly above the box. With
`--experimental-maps` there are 408 in 99 workbooks; 104 in 23 do not fit, and 85 in 16 had the name
above the box. These figures are computed from the sizes of the zones and the widths of Segoe UI at
a browser's default font size; they are not a count of pages looked at. On 16 pages of nine of these
workbooks, looked at in Microsoft Edge, each placeholder that scrolls could be reached with the Tab
key and scrolled to its end; other browsers were not tried. No plan, query or assembly outcome
changes. In each app with a placeholder (179 with maps off, 144 with maps on), only the file
`components/Unsupported.tsx` changes.

## 2027-01-02: Leave out a box plot by name instead of drawing an average line

After you rerun a workbook, a chart no longer draws an average line where Tableau shows a box plot.
Tableau writes a box plot as a reference line at an average; the tool read it as one, so the app
drew a line that Tableau does not show and did not say that the boxes were missing. Now the chart
keeps its marks and its other lines and bands, and says at its top: "A line, band or label is
missing; the scale may differ." Box plots are not drawn.

An app that counted as complete can stop counting. In the offline census of 300 public workbooks,
complete apps go from 53 to 52, and from 61 to 60 with `--experimental-maps`: in one workbook the
only thing missing was a box plot that the app did not name.

An automatic axis over whole numbers can end at a whole number again where the average had
prevented it, so its marks can shift a little.

The box plot counts as a `referenceLine` omission, with a note `ASM0119` that names it, with or
without a written query and whatever the workbook says of a line's stroke and label. A chart without
a query shows a notice instead of the plot in the finished app. A map with a box plot stays a
placeholder, and its reason now names the box plot. The drawing check (G4a) does not report the
missing box plot, because the plan leaves it out too.

In the census, nine worksheets in six workbooks gain the omission, with and without
`--experimental-maps`; five of the nine have a written query. None is a map, so only a test covers
that case. No worksheet becomes a placeholder and no query changes.

## 2027-01-01: Draw a worksheet in the place of the one it takes turns with

After you rerun a workbook, two worksheets that take turns by a yes/no parameter can follow it also
when the workbook saved them at different rectangles. In 12 places of one workbook, seen in the
public Tableau view, the second worksheet takes the place of the first. The app now does the same
where the two are alone in a layout container, under the conditions in
[limits](docs/user/limits.md), item 8. Before, the app kept the first worksheet, whatever the value,
and left the second out by name. The layout plan keeps the saved rectangles.

In the offline census of 300 public workbooks, the pages of one app change, with maps off and on: 12
places on four dashboards. They are the 12 places of which the entry "Read an action that starts
from every sheet" said that the app does not draw the mark that switches back. This change closes
that limit, and the two sentences that stated it are removed from that entry: after a rerun the app
draws that mark in all 16 places, also for the switch that had none on any
page. One more planned worksheet has a sheet module (3,762 of 3,861 with maps off). What is
drawn at opening does not change, nor does any worksheet's planned query text or any workbook's
outcome. The app is still incomplete, for other reasons. In 18 apps the generated page test now also
checks where the zones that a parameter opens stand on the page. With maps off, 18 dashboards in ten
workbooks now have a switch whose mark is released when it hides its own worksheet, up from 17.

On 2027-01-01 the 12 places were clicked in the public Tableau view. Each time the second worksheet
stood in the place of the first, no other visible object moved, and a click on it brought the first
back. In a browser with prepared answers, all 16 places of the app did the same in both modes.
After the second click the page was as it opened, without Reset. Three of the 12 places did so only
with the answers of one capture. With those of the other captures, a message stands in the place of
the second worksheet, and only Reset leads back. No app on live data was tried. Seven charts on one
dashboard had no prepared answer in three away states, with and without the change, so what those
charts draw then was not seen. The automated layout check still skips rectangle comparisons for
worksheets hidden at opening.

## 2027-01-01: Say when a chart lacks a reference line the tool leaves out

After you rerun a workbook, a drawn chart says when the tool leaves out a reference line it cannot
plan, such as a standard deviation, a quantile, a percentile or a line whose field or value cannot
be resolved: "A line, band or label is missing; the scale may differ." Charts that lack a line at a
total or at a date already said this without the word "band", which is new because Tableau shows
some of these lines as a shaded band; they say the new sentence after a rerun. A chart says it once,
at the top, under its title if it has one. No line is drawn in place of the missing one and no value
is supplied for it. The drawing check (G4a) compares the app's references with the plan, which
leaves this line out: it does not report the line as missing, and it reports the line as a
difference if you draw it by hand.

The line counts as a `referenceLine` omission, with a note `ASM0119` that names it, with or without
a written query. An app with an omission does not count as complete. A chart without a query
shows a notice instead of the plot in the finished app. If the workbook turns off both the stroke
and the label of such a line, or the chart is a map, the worksheet becomes a placeholder instead.

In the offline census of 300 public workbooks, nine worksheets in six workbooks gain an omission,
with and without `--experimental-maps`; two of the nine have a written query. No worksheet becomes
a placeholder: the case does not arise in the 300, so only tests cover it. No query changes, and as
many apps are complete as before.

## 2027-01-01: Read an action that starts from every sheet

After you rerun a workbook, an action whose source is every worksheet of the workbook (it names no
dashboard, worksheet or data source) starts from each of them except the ones the workbook leaves
out. Before, the tool read no worksheet for such an action, and the app neither wired it nor named
it. Where a worksheet of the app can start such an action, the app wires it, refuses it or names why
it leaves it out, as for any other action ([interaction](docs/interaction.md)). Where one sets a
parameter that shows or hides zones, the dashboard can now follow that parameter by the same rules
as before ([limits](docs/user/limits.md), item 8).
A navigation action written as a `nav-action` element is the exception: the tool does not read it,
whatever its source, and no worksheet of the app names it. One in the census starts from every sheet
and is not counted below.

In the offline census of 300 public workbooks, nine apps change. Of 26 such actions, 14 are now
wired, two are refused by name and seven are left out by name; for three, no worksheet of the app
can start them, and the app does not name them. Five dashboards in two workbooks now follow a
parameter for their zones, and four worksheets in those zones can draw when the parameter changes.
No worksheet is added or lost at opening. The two refused actions are setters of one parameter on
one worksheet, where no action was wired before. Their app was counted complete while they went
unnamed, and its offline assembly now ends as incomplete with exit code 1; no other workbook's
assembly outcome changes. Complete apps fall from 54 to 53 with maps off and from 62 to 61 with maps
on. No worksheet's planned query text changes. Existing placeholders name an action they did not
name before at 13 placements with maps off and 12 with maps on. With maps off, 17 dashboards in ten
workbooks have a switch whose mark is released when it hides its own worksheet, up from 12
dashboards in eight workbooks. In four workbooks, the remainder files of 34 worksheets also list
what these actions read.

In a browser with prepared answers, three pairs of marks switched and returned across three pages,
and a panel opened and closed on both its pages. Full returns left the page as it opened, without
Reset; the two switches on one page worked together, but seven charts had no prepared answer while
both were switched, so what those charts draw then was not seen (the app has a query for each of
them in that state). The switches are in one workbook, where four of them stand on four pages, in 16
places. In another workbook four setters can leave a tile without its number and have no clear
mark in the app. The app's Reset button returns each of these pages to its opening state. In the app
the switches lack the colour that shows their state in Tableau, and the mark that closes the panel
is a small ring instead of an X. Separately, native clicks in two public Tableau workbooks confirmed
nine of the 14 newly wired actions, including the two setters that opened and closed the panel. The
app walks used captured rows, not a live comparison with Tableau.

## 2027-01-01: Reset goes when the author's own way back has been taken

Some authors build a switch from two worksheets. A click on the first sets a parameter that shows
the second and can hide the first, and a click on the second sets it back and hides the second.
Since Reset came (2027-01-01), the button stayed after that way back, although every parameter and
filter was as the app had opened: the clicked mark was still held as selected, on a worksheet that
its own click had hidden. Reset now goes there, under the conditions below.

A click now leaves its own worksheet without a selected mark when four things hold. All that the
worksheet's marks do in the app is set parameters that keep their value on clearing. Every place
the dashboard draws the worksheet is one that the app shows or hides by a parameter. The
worksheet's marks set at least one of those parameters. And after the click none of those places
is shown. The click sets the parameters as before, and Reset shows while one of them is away from
its opening value. The clicked mark stays selected as before, and Reset with it, on a worksheet
that stays shown anywhere on the dashboard, that the dashboard also draws in a panel with its own
button, open or closed, or that also filters, starts a highlight or sets a value on clearing. A
worksheet has one selection for all dashboards, so after such a click it has none on another
dashboard either, also where that one still shows it.

No query, plan or app input changes. The page's file now says when such a worksheet is shown, so
an app gets this when it is converted again with this version. In the offline census of 300 public
workbooks the page's file changes for 12 dashboards in 8 workbooks. Reset does not go on each of
them: on at least one, the switch opens from a worksheet that stays shown and also starts a
highlight, and that mark stays selected.

## 2027-01-01: A chart that cannot be drawn says so

When a worksheet's rows arrive and its chart then fails, the app now shows in the chart's place
"This chart could not be drawn." and the reason the component library gives. Before, the place was
empty or half drawn, without a word. The text goes when the chart is next drawn without an error. It
is the component library's own, not the workbook's author's. A query that fails is reported as
before.

In the offline census of 300 public workbooks, 13 worksheets in five workbooks have a chart that
fails whatever its data, with and without `--experimental-maps`: each has a Gantt mark without a
continuous field on rows or columns. None of the 13 is drawn after this change either. Seven of
them have a query the app can send, and the app shows the text there once the query has answered:
five are shown when their page opens, four of them on one dashboard, and two stand in panels that a
button opens. The other six have no query, and the app says that there, as before. Charts that fail
only on some rows are not counted.
[Limits](docs/user/limits.md), item 14, has the details.

The text does not make a failed draw count as drawn. When the layout and rendering check (G4b)
checks the chart, it still records the render error, unless that error is the message of a failed
query that it has already recorded. The drawing check (G4a) still compares the marks of drawn charts
only, and the generated page tests still require a successful draw of every chart shown when the
page opens. No plan, page or query changes: an app gets this when it is built with this version of
the library. In the page tests written when you rerun a workbook, a failed draw assertion now names
the charts that failed and gives their errors, and the wait before it takes a chart's own state
for final, not this text.

## 2027-01-01: A Reset button returns an app to how it opened

An app now shows a button, "Reset", at the top right of the page while a parameter or a filter is
away from the value the app opened with, or a mark that starts an action is held selected. A click
whose action lets go of the mark at once and leaves no value changed does not bring it up. The
button is not there when the app opens, and it goes when the app is back where it opened. A press
returns every parameter, filter, selection and highlight on all dashboards, puts panels back as
they opened, and takes tables back to their first rows. The dashboard shown stays.

The button is the component library's own. The workbook's author did not make it, and it stands
above the dashboard, not in it. It helps most where a click leads to a chart the app has no query
for and the author's way back is missing, because it stood in a zone the app does not show
(`zoneVisibility`) or in an action it leaves out (`actions`).

Reset returns the state, not the data of that moment. Charts and filter lists are drawn from the
answers the app has kept. Where it has kept none for a query it can send, it asks the model again,
so that chart or list can show newer data. A chart the app has no query for in the state it opened
in shows what it showed then and asks nothing. If a new day has begun, queries that read today's
date use it after a press. A parameter that opens on a field's value returns to its saved value if
a viewer changed it before that value arrived. Opening a panel with its own button, selecting a
mark that starts nothing or scrolling a table does not bring the button up.
[Limits](docs/user/limits.md), item 13, has the details.

No plan or generated file changes: an app gets this when it is built with this version of the
library.

## 2027-01-01: Draw a chart without a reference line it cannot place, and say so

After you rerun a workbook, a worksheet that was a placeholder only because of a reference line can
be drawn with its marks. That holds for a line at a total, or at a date on a date axis, on a
worksheet with a query and nothing else in the way. The line must have no shading, must not be the
edge of a band and must show a stroke or a label in Tableau: one that shows neither only sets how
far the axis goes, and its worksheet stays a placeholder. The line, its label and its number are
not drawn, and no value is put in their place. The chart says so at its top, under its title if it
has one: "A line or label is missing; the scale may differ." The line still counts as a
`referenceLine` omission, with a note `ASM0119` that names it, so the app is not complete. The
drawing check (G4a) reports the missing line as a difference, and can name lines drawn beside it
too, because it compares them in order. An action that starts on such a chart is no longer left out
because the chart is a placeholder; it can still be left out for another reason.

In the offline census of 300 public workbooks, 18 worksheets in five workbooks change from a
placeholder to a chart, with and without `--experimental-maps`: 12 with a line at a total and six
with a line at a date. Six of the 12 stand in zones 1 px wide, as their author saved them, and are
not seen. Three legends that belong to such worksheets are drawn with them. On three more
dashboards every worksheet has a query when the dashboard opens. No app becomes complete.
A worksheet with such a line and no query stays a placeholder.

## 2027-01-01: Send a request's statements apart when they cannot be combined

An app can send the queries of charts that ask at the same moment as one request. When two
statements define the same measure differently, the combined request cannot be written. Until
now none of the charts waiting for it got its rows: each stayed on "Loading", including charts
that had no part in the conflict. Now the app splits such a request in halves until each part can
be written, so the conflict no longer keeps the charts from getting their rows. In a test with 42
statements, two of them in conflict, the split made two to seven calls instead of one. The app
neither omits a statement nor shows a message about the split. A chart that joins a waiting call
which is then dropped, because the charts that first asked for it have moved on, now asks again;
before, it showed an error.

An offline analysis of the app inputs of 300 public workbooks, each in its saved state, found no
such request when a dashboard opens, with or without `--experimental-maps`; one appears once one
particular worksheet, a placeholder today, is drawn. What a click or another parameter value does
to a request was not measured. No plan or generated file changes: an app gets this when it is
built with this version of the library.

## 2026-12-31: Count saved dashboards with a query behind every worksheet

`cargo xtask census report` now says how many saved dashboards open with a query behind every
worksheet, for all workbooks in `report.md` and for each in `report.json`. It counts the dashboards
that show a worksheet when they open, and only the worksheets shown then; it gives the same for
those with four or more, and how many also have nothing marked unfinished. A query behind a
worksheet means that the tool wrote one for a chart of the app: the app was not built, no query
ran, and no number was compared with Tableau
([reading a result](docs/user/reading-results.md#the-census-report)). The report also says how many
worksheets an extract in the old `.tde` format blocks, and what to do about it.

In the offline census of 300 public workbooks made on 2026-12-31, 193 of 690 such dashboards have a
query behind every worksheet, and 50 of the 385 with four or more; 147 of the 690 also have nothing
marked unfinished. With `--experimental-maps` these are 214, 58 and 158.

No generated app, plan or gate outcome changes, and what the report said before it still says. Run
`census report` again on a census you have; a new census is not needed. `report.json` now holds the
id of every workbook that ran, and the ids come from your file names: do not send it as it is.

## 2026-12-31: Open panels whose Tableau parameter only the panels use

After you rerun a workbook, a panel that a parameter opens can open in the app also when nothing
else in the app reads that parameter: no query, text, control, reference line or band. Before, the
app did not hold such a parameter: the click that sets it was left out (`parameterUnread`) and the
panel stayed as the workbook saved it; both were named. The conditions are those for every other
parameter ([limits](docs/user/limits.md), item 8). If no dashboard follows it, the app leaves it
out. If a dashboard follows it, a refused on-select action to set it stops the whole click on
a drawn chart whose marks carry the action's field. So does a filter action onto a chart in a
panel that can now open, if the app refuses that action. In the census below no click or panel
that worked before stops for either.

In the offline census of 300 public workbooks, five apps change: nine dashboards follow 13 such
parameters. The apps gain 100 worksheets, 62 with a query and 38 as notices in the finished app;
with `--experimental-maps`, 66 and 34. Another 27 such parameters in nine workbooks stay as they
were: ten decide only about blank spaces, for one nothing in reach could close the panel again,
and the other 16 do not meet the conditions. The picture checks judge dashboards as they open,
not opened panels.

In a browser, with prepared answers in place of a data source, clicks opened or closed panels
on eight dashboards; a ninth showed the shared panel open and closed as the same parameter
changed. For 34 of the 38 notices, such a build draws a chart. With `--experimental-maps`, the
marks of a map under an open panel can be drawn over it, as seen on one dashboard.

Of the 40 show/hide buttons that the apps do not draw, 33 now show a notice and 7 are left out.
Before, these were 30 and 10: three stand in panels that can now open.

## 2026-12-31: Count charts from captured rows alone apart

After you rerun a workbook, its scorecard page says for each chart whether it has a query or is
drawn from captured rows alone. For a worksheet it wrote no query for, the converter can still draw
the chart in a run on fixtures, from the rows captured from Tableau, and G4a, G4b and G4c judge it
like any other. The finished app shows a notice in its place, so a pass there is not a chart that a
viewer gets. The page now counts both kinds under its gates, with the failed checks in the places of
the second, and `fleet run --fixture-only` prints the same counts over its workbooks
([reading a result](docs/user/reading-results.md)).

No generated app, gate outcome or failed check changes, and `scorecard.json` has no new field. The
page of a run made before this change is not rewritten. The gates' own report files, the portfolio
and `pull-request.md` do not name the kind yet.

Of the 112 worksheets drawn in the eight sample workbooks, 106 have a query and 6 are from captured
rows alone. On fixtures, the only failed G4a check is on one of those 6, and 16 of the 105 failed
G4c checks are in their places; in the run on Fabric of 2026-12-23 it was 4 of 94. None of the
failed G4b checks is. That the finished app shows the notice is held by tests; it was not watched in
a browser for this entry.

## 2026-12-31: Open floating panels controlled by a Tableau parameter

After you rerun a workbook, a panel that floats directly on a dashboard can open over the page when
a parameter shows it, also when no other zone takes turns with it. Before, the app kept such a panel
as the workbook saved it and named the omission: a closed one was left out, an open one stayed open.
The panel now comes and goes with the parameter, however the viewer sets it, and lies over the page
in the workbook's order. Where it has a fill or content, even if translucent, the page behind it
does not answer the pointer, except a map ([limits](docs/user/limits.md), item 4).

Where some value leaves such a place empty, the app follows the parameter only if the viewer can set
it again while a panel is open: either its control or a chart with a planned query and a wired
action must remain in reach. The app does not check that the chart shows a mark at that value, or
that the action sets a closing value. If nothing remains in reach, the panel stays as saved and the
omission is named. None of the 300 public workbooks has a panel held back by this check; that
behavior was tested on made-up dashboards.

In the offline census of 300 public workbooks, four dashboards follow six more parameters.
The apps gain 58 worksheets, 33 with a query and 25 as notices in the finished app.
The same four inputs change with or without maps. The picture checks judge dashboards as they
open, not opened panels. In a browser, on one of the four with prepared answers in place of a data
source, clicks opened and closed three panels. With the first open, a click on its content and one
on its translucent rim did not reach the page behind it.

The app uses the saved rectangles. In full captures of three panels of one dashboard, Tableau laid
out parts of two differently when they opened. Panels inside containers that open where nothing else
takes their place, and zones that move others, are still not followed.

A parameter with a list of more than 100 values is no longer followed, also where its zones take
turns in one place. Before, such zones were followed with a list of any length; now they stay as
saved and the omission is named. None of the 300 public workbooks loses a zone by this.

Of the 13 hidden show/hide buttons left out in [Open floating show/hide panels that contain
charts](#2026-12-31-open-floating-showhide-panels-that-contain-charts), three now show a notice
when their parameter-controlled panel opens. Of the 40 buttons still not drawn, 30 show notices
and 10 are left out; the 159 drawn buttons are unchanged.

This closes, for panels that float on the dashboard itself, the limit listed in the entry "Follow a
parameter that chooses between zones in one place" that a panel stays as saved when it opens where
nothing else takes its place. That entry now says it only of panels inside a container.

## 2026-12-31: Let Enter select marks on layered charts with no dimensions

In generated Tableau apps, pressing Enter or Space on a chart with several layers can select a
mark without identifying its pane. If none of the panes has a dimension, the filter action now
sets nothing and does not refuse the selection for missing fields. Other actions, such as setting
a parameter, can still run. An offline count over 300 public workbooks finds four such charts
with a filter action, all in one workbook; none of the four sets a parameter.

## 2026-12-31: Let a clicked mark go where the workbook filters it away

Some dashboards have buttons whose mark must not stay selected. Their authors add a filter action
that sends one constant to a field of the same chart that always holds another, most often TRUE to
FALSE. The app applied it as a filter: after the click the chart was empty, and in some workbooks
another chart went empty with it. On the one tried in a browser, with prepared answers in place of
a data source, neither a click nor Escape brought the rows back.

On rerun, the click runs the chart's actions, and then each is cleared: this filter opens again, a
parameter keeps the value it was given unless the workbook says otherwise, a highlight ends, and
another click on the same mark works again. If the app refuses one of the actions, it refuses the
click as before, and nothing changes. After such clicks in three Tableau views (2026-12-30) no
mark of the clicked chart was selected and its filter was open again.

In the files of 300 public workbooks, 89 charts in 18 have such an action. The app registers a
click on 73 of them in 16. It answers 64 in 14, of which 58 in 11 went empty before by the app
inputs, and refuses the other 9. On 6 more in 4 workbooks it draws the chart but runs none of the
click's actions, so the mark stays selected. It does not draw the other 10. No query and no
opening page changes.

This closes the limit, listed in the entry "Open floating show/hide panels that contain charts",
that a click on a newly drawn year chart leaves that chart and the page's tab bar without rows; it
is removed from that entry.

**Regenerate saved assembly input.** This assembler accepts only app input version 23. `rayfin-migrate run` regenerates
it and rebuilds the app. If you kept an `app-input.json` to assemble later, regenerate it from the workbook or with
`rayfin-migrate power-bi app-input` from the Power BI project, then assemble and build again. Already-built apps do not
need to be redeployed unless you want these changes in them.

## 2026-12-31: Open floating show/hide panels that contain charts

On rerun, a show/hide button over floating zones is drawn even when the panel contains a chart
not shown anywhere else. Before, the button showed a grey notice and the panel stayed out of the
app. The panel starts closed. A chart in it asks for rows when it is first opened, unless another
chart that shares its query asked before: that request brings the rows of both.
A chart the tool refuses appears in the panel as a notice.

Of 300 public workbooks, 18 gain 44 buttons and 62 worksheets, 48 of them with a query with maps
off. Complete apps rise from 53 to 54. Forty buttons are still not drawn: 27 show a notice, and
13 that are themselves hidden when the dashboard opens are left out. The picture checks judge
only the dashboard as it opens, not the opened panel.
G3 no longer expects a query from a closed chart shown only by a press:
before, it could treat that chart as always visible when a scenario changed a value it reads.

If a click on a chart sets a parameter but none of its marks can answer a filter action of the
same click, the app leaves that filter out on this chart and names it (`selectionFieldAbsent`), so
the parameter is still set. Some clicks that did nothing can now show a refusal, select marks or
filter a chart in a newly drawn panel. The drawn buttons and some other zones change DOM IDs.
In one workbook another zone lies over three of the new buttons, as in the workbook itself: they
answer the keyboard, and a pointer hardly or not at all.
With experimental maps on, a map can take the pointer from a control in an opened panel over its
drawing area ([limits](docs/user/limits.md), item 4).

## 2026-12-30: Ask the app's actions whether a click can set a parameter

The app follows a parameter that chooses between zones only on a dashboard where a viewer can
set it. A click on a chart counted as such a way even when the app refuses that click, for example
for an aggregation it does not know. Where nothing else on that dashboard set the parameter,
nothing there changed the zones, and the app had no note on them. Now the tool asks the app's own
actions: a click counts only when one of them sets the parameter from that chart and none of that
chart's actions is refused, because a click applies all its actions or none. On rerun, a dashboard
where nothing else sets the parameter keeps its zones as saved, also when another dashboard sets
it, and names them again (`zoneVisibility`, `ASM0206`). [Limits](docs/user/limits.md), item 8,
names refusals that this can still miss.

No app of the 300 public workbooks changes. The app input version stays 22.

## 2026-12-30: Wait two frames before capturing isolated marks

The picture check now waits for two animation frames after isolating the app's marks and setting a
transparent background, before capturing the marks-only picture. A 500 ms timer lets capture
proceed if the callbacks do not finish. The ordinary picture is taken before the wait.

On one machine with Edge 159.0.4402.78, a script repeated these steps on two pages of public
workbooks. Without the wait the marks-only picture came out in two versions: 35 and 5 of 40 runs on
a dashboard, 14 and 6 of 20 runs on a worksheet tab. With it, all 40 and all 20 runs gave one
version. The picture check's own capture code then gave that version in 20 of 20 runs of each page,
and its ordinary pictures were byte for byte those the script took without the wait. The wait took a
median of 21.3 ms per marks-only picture on the dashboard and 22.7 ms on the worksheet tab. The
cause inside the browser is not established. On a rerun the check's counts of mark pixels can change
slightly. On these two pages no verdict or reason changed: the check scored 4 of the dashboard's 20
runs with the wait and 1 of the worksheet tab's 20, and the other runs gave the same pictures and
page measurements.

## 2026-12-30: Follow a parameter that chooses between zones in one place

On rerun, a dashboard on which a parameter chooses which of several zones to show now follows
that parameter. Before, the app kept the zone open in the saved workbook and did not draw the
others. Zones that take turns with each other must stand in the same container at the same
rectangle. Each value must show exactly one zone in each such place, and a viewer must be able to
set the parameter on that dashboard by its control or a click. The parameter must be a yes/no value
or have a list of whole numbers or texts. Each zone's condition must be the parameter itself or its
comparison with one value. The whole rule is in [limits](docs/user/limits.md), item 8.

A parameter is followed on a dashboard for all its zones or for none. Panels inside a container
that open where nothing else takes their place, zones that move others, and other zones that do
not meet the rule stay as saved. The app still names recognized omissions (`zoneVisibility`,
`ASM0206`). Whether a second click on the mark that opened a panel closes it again depends on that
mark ([limits](docs/user/limits.md), item 12).

The new charts are drawn and ask for rows when their zone opens. If a new chart shares its query
with a chart already open, the page fetches the rows with the first request. The picture checks
judge only the dashboard as it opens; no changed page was compared with Tableau's picture. The live
data check does not count a query that only charts closed at opening use, unless the app sent it.
An interaction check can now fail where it had no result before, because a worksheet that was
missing is now judged.

A click on a mark now works when it filters by a yes/no field, or sets a yes/no parameter from one,
whose value reaches the app as the text `True` or `False`. Before, the app refused the whole click
with an error on the chart. A click is still refused when the app refuses another of its actions.

Across 300 public workbooks, 10 dashboards in 10 workbooks follow a parameter this way.
85 worksheets get a chart they did not have, 73 on one dashboard. Ten more, which the tool
cannot plan, show a notice with the reason. On three dashboards only images, legends, notices
or a chart the app already had change. The app removes 26 of 254 notes on these conditions.
No worksheet's own query changes, and none newly plans. In two workbooks, charts that were already
open (three in all) now share their query with a chart that opens closed. Complete apps rise from
51 to 53; workbooks wholly migrated as planned rise from 26 to 27. These are counts from planning
and assembly without the data, not a check of the new charts' values or pictures.

**Regenerate saved assembly input.** This assembler accepts only app input version 22.
`rayfin-migrate run` regenerates it and rebuilds the app. If you kept an `app-input.json` to
assemble later, regenerate it from the workbook or with `rayfin-migrate power-bi app-input`
from the Power BI project, then assemble and build again. Already-built apps do not need to be
redeployed unless you want these changes in them.

## 2026-12-29: Let every click count when two worksheets set one parameter in turn

On a rerun, going back and forth between two worksheets of a dashboard that set the same parameter
no longer takes an extra click, within the limits of the next paragraph. Before, the first of two
such worksheets kept its selection when you clicked the second, unless a filter action of the second
cleared it. The next click on the first could then only clear that selection, so that setting its
parameter again took one more click. Now selecting a mark that sets a parameter also clears the
selection of another worksheet of the dashboard that had set it. The marks of that other worksheet
no longer look selected, unless a highlight falls on them.

This holds when the actions of the other worksheet only set parameters that keep their value on
clearing, or start highlights that the clicked worksheet starts too. A worksheet that also filters,
starts a highlight the clicked worksheet does not start, or sets a value when its selection is
cleared keeps its selection, unless a filter action of the clicked worksheet clears it, as before.
The next click on its selected mark can then still only clear the selection
([limits](docs/user/limits.md), item 12).

Across 300 public workbooks, 23 dashboards in 18 workbooks have worksheets this can act on; how
often a viewer met the extra click is not known. On 11 other dashboards every worksheet that shares
a parameter and can be clicked also filters or sets a value on clearing, and nothing changes. No
query changes and no worksheet changes whether it plans.

## 2026-12-29: Read the side of Tableau circle and shape labels

On rerun, the label of a circle or a shape outside maps stands on its mark, to the left or to the
right of it where the marks card sets that side. A label to the left or the right is moved sideways
to stay inside its pane, and can then cover its mark; only the label of a mark outside a fixed range
is not moved. A label wider than its pane starts at the pane's left edge and runs past the right
one. A label on its mark is not moved. So a label can now be cut
where it was whole. A label set above or below its mark stays at the app's own place, with any side
set for it left out; `rayfin-migrate visual <workbook>` lists it (`VIS0704`), except where the
worksheet uses the coordinates Tableau generates for a map. A label with Tableau's automatic side
stays as it was. A map keeps its own rule and leaves a side out without a report.

The drawing can take more or less room, so checks for drawings outside their zones can change even
when planning and query results do not.
A label's own pixels count in the picture check's mark colours, and a label can hide part of a mark,
so the verdicts on mark colours, guide colours and mark geometry can change too. The picture check
does not compare the label's side or its distance from the mark with Tableau.

In two comparisons of app input over 300 public workbooks, one without and one with experimental
maps, a drawn card gains a label side on 530 of 5,707 worksheets in 98 workbooks (344 worksheets
with a data query in 73 workbooks). Another 75 worksheets in 27 workbooks gain a side only in the
copied visual plan; with experimental maps, 10 of them, in 4 workbooks, are drawn as maps.
`VIS0704` appears on 53 worksheets in 23 workbooks, 21 of them with a data query in 12 workbooks.
`rayfin-migrate visual --summary` now calls 39 of the 53 approximate, in 19 workbooks (18 of the 39
with a data query, in 11 workbooks); it called them exact before. In both comparisons the same
worksheets have a data query and every query text is the same.
These are counts of app input, not of drawings.

A drawn card on 387 worksheets in 82 workbooks (251 worksheets with a data query) has a label whose
place can change: one set to the left or the right, or one set on its mark in a chart with a number
or date axis. How many labels move when drawn was not counted.

The picture check ran before and after this change on the 51 of those workbooks that have a saved
Tableau picture. Five zones newly pass, some because a label that was cut is now whole. One zone no
longer passes. Its worksheet has no data query; a label now covers part of the small circles that
the app draws in place of the author's larger pictures. In three zones of two worksheets with a data
query, a word now covers such a circle: the colour that shows which button is chosen is harder to
see, and the circle's shape, which failed its check before, is no longer measured. In one more zone,
which failed before, the mark colours now fail too. Its worksheet has no data query, and the
captured rows this check draws it from hold each bar two times, so its bars come out at twice their
length. The label, now on the side the author set, lies on them. So a rerun can show a failing check
where there was none.

**Regenerate old assembly input.** The app input format moves from version 20 to 21, and this
assembler accepts only version 21. `run` writes the new input and builds the app again by itself;
regenerate an `app-input.json` kept for later from the workbook, or from the Power BI project with
`power-bi app-input`, then assemble and build the app with the matching kit. The version check
applies to assembly input, not to a built app. Redeploy an existing app only if you want it to use
the newly generated drawing. Query texts are unchanged, so kept query results stay valid. The gate
rules for Tableau workbooks are unchanged. The new app is judged again; on live data its pages send
their queries again.

Both Power BI rule prints change, because one listed source file names the new setting. What the
tool draws and compares for Power BI does not change. On an offline rerun, the scorecard of a
Power BI report gets a new `rulesPrint` and build commit only.

## 2026-12-29: Press a show/hide button in a capture

A scenario for `oracle capture` or `oracle evidence` can use `pressButton` to click the middle of
a show/hide button once. It names the button, the dashboard zone it should change, and whether
that zone should be shown afterwards. The step holds only if Tableau lists the zone and the page
shows it in the opposite state before the click, then in the requested state within about a minute,
and still so when read again at least 300 ms later, on the same sheet. A failed step says why.
Tableau's flag does not decide the outcome: `visible` in a capture may still reflect the opening
state. Once the button has been clicked, the view reloads before the next scenario, even if the
step failed. The step was tried on one public dashboard with two such buttons.

Two limits of evidence are older than this step and apply to it. After a press or a selection by
click, evidence can lack tooltips, the lists of drop-down filters and slider stops, and says so.
Once a step has shown or hidden a zone, its mark colours and its marks-only picture can include
marks that a viewer does not see, even where the colours are called complete. Nothing
presses a button in the generated app: `migrate data` stops when it is asked to replay a scenario
with this step, and names the step; `run` and `assemble` go on, and G3 reports the scenario as not
evaluable. Existing scenarios, captures and generated apps do not change.

## 2026-12-29: Take dashboard pictures to the last row

When the links above a dashboard wrap onto several lines, they can push its bottom below the
browser window. The dashboard and marks-only pictures kept their size, but their bottom rows
were blank. The window is now made longer for the two pictures, and both show the whole dashboard.
A dashboard that still does not fit is not pictured: its mark colours, guide colours and mark
geometry are then not evaluable, and it gets no similarity score. On a new run, these three checks
and the similarity scores can change in either direction for zones that reach the bottom of an
affected page. The page's own score, the order in which a reviewer sees its zones and whether a
zone is marked for a reviewer can change with them. Other pages are pictured as before. The
generated app and the saved Tableau captures do not change.

## 2026-12-28: Paint nothing for a fully transparent custom shape

On a rerun, a chart no longer draws a small ring for marks whose custom shape image is fully
transparent. Tableau shows nothing there; authors use such an image to show only a label, or to
give an action a place to click. The label, the tooltip and the actions stay. A label keeps its
distance to its mark. Where a ring reached over the edge of its pane, the chart no longer keeps room
for it, so its marks and labels can move by a few pixels, and by more in a chart with many panes.

This holds for a card that uses one image for all its marks; where a field chooses the image, and
for an image with any visible pixel or one that cannot be decoded, nothing changes. Maps do not
change.

Across 300 public workbooks, 176 worksheets in 25 workbooks change their drawing, 129 of them
planned, with and without experimental maps. The note that the shape is not carried (`ASM0110`) no
longer appears for 290 marks cards on 195 worksheets, or for 270 on 188 with experimental maps.
Seven of these worksheets had their marks transparent already and look the same. Twelve, or five
with experimental maps, are drawn as placeholders before and after, with the reason still given
(`ASM0102`). No query changes and no worksheet changes whether it plans.

The drawing check counts these marks as drawn. In the picture check, 126 zones that show a changed
chart, in 15 workbooks, were compared before and after. `markColours` goes from fail to pass on 44.
On 32 of them the ring had a colour that Tableau does not show. On the other twelve, all in one
workbook, the zone looks no more like Tableau's: the ring covered the small ring that the app draws
for another, visible image of the chart, and that one has the colour that was missing. These twelve
still fail as a whole.

`markGeometry` is judged for the first time on 19 zones: 18 pass and one fails. **A rerun can
therefore show a failing check that was not judged before.** That failure is in a label whose
letters measure differently from Tableau's; they are the same as before this change. On two zones
`guideColours` goes from pass to fail: it had matched only pixels of the ring. Taken as a whole,
seven zones go from fail to pass. One of them still has small rings where Tableau shows filled
shapes; its `markGeometry` goes from fail to pass only because too few pixels of the ring's colour
are left to measure. Another 23 go from fail to not evaluable: the saved Tableau evidence has no
tooltip to compare there, or no mark colour has a shape measured on both sides. No zone that passed
is lost. These comparisons use saved Tableau pictures, not new Tableau runs.

**Regenerate old assembly input.** The app input format moves from version 19 to 20, and this
assembler accepts only version 20. `run` writes the new input and builds the app again by itself;
regenerate an `app-input.json` kept for later from the workbook, or from the Power BI project with
`power-bi app-input`, then assemble and build the app with the matching kit. The version check
applies to assembly input, not to a built app. Query texts are unchanged, so kept query results
stay valid. The new app is judged again; on live data its pages send their queries again. The
rules print of a Tableau run does not cover the drawing check and is unchanged, so earlier
verdicts are not listed as stale. They are judged again only when the workbook is run again.

Both Power BI rule prints change, because one listed source file names the new setting. What the
tool draws and compares for Power BI does not change. On an offline rerun, the scorecard of a
Power BI report gets a new `rulesPrint` and build commit only.

## 2026-12-28: Say how many rows of a tile chart have no tile

A row whose value is not a finite number above zero (zero, negative or missing, for example) has no
tile. A chart of tiles now says how many such rows it has, on a line below the tiles, and draws the
tiles in the height that is left, 16 px less, which can also arrange them differently and cut or
drop a name. A chart with less than about 35 px below its title is too low for both, and the line
covers tiles there. If every row has a tile, the chart does not change. In a Power BI treemap these
rows are, for example, the groups whose value is zero or negative; a group whose value is blank is
not in the query's result and is not counted.

This closes the limit, listed in the entry "Draw a one-group, one-value Power BI treemap as tiles",
that the page does not say that a group whose value is zero or negative has no tile; it is removed
from that entry. The scorecard still does not say it. An app generated before this change says
nothing until its library is updated and the app is built again.

## 2026-12-28: Draw a one-group, one-value Power BI treemap as tiles

On a rerun, a treemap with one plain column in Group and one measure or supported aggregate in
Values can be drawn as tiles. Before, it was refused with `typeNotMapped`. The arrangement and
colours are ours, and the record names `tileLayout`. A second group, details or tooltips still
prevent drawing. A treemap that another rule refuses stays not produced, with that rule's reason.
`power-bi inventory` now reads a treemap's fields and formatting, so its list of diagnostics changes
for a report that has one. The Power BI source now produces the `tile` mark, so the limit "No source
produces the mark" is removed from the entry "Add a tile mark to the component library".

In the public projects the tests read, 44 of 377 zones are drawn (42 before) and 333 are
placeholders (335 before). The two new drawings are one design in two reports. No page and no
report becomes complete. The values of these two treemaps have not been compared with Power BI.
A group whose value is zero or negative has no tile.
The published sample's result remains **1 of 7 visuals, not fully compared**.

On an offline rerun, a treemap that is now drawn moves from not produced to produced and not
compared. Both comparison rule prints change; the offline scorecard of a report without a treemap
gets a new `rulesPrint` and build commit only. An offline rerun sends no requests. In an opt-in live
comparison of the published sample, the treemap adds four requests, two of them DAX queries, without
a capture or with an older one that recorded it as an unknown shape, and eight, four of them DAX
queries, if the capture shows it. These are estimates from the code, not counts from a run.

## 2026-12-28: Add a tile mark to the component library

A `tile` layer fills the pane with rectangles. Each rectangle's area is its row's share of the
sum of the finite sizes above zero. The layer refuses a missing, fixed, scaled or discrete size,
a field on rows or columns, a second layer, or a label template. A row with a size of zero or
below, or a size that is not a finite number, has no tile and is counted in a warning. A label is
one line, cut at its tile's right edge, and left out where the tile's width or height less 8 px is
below the label's font size.

## 2026-12-28: Test the part of a clipped mark that its pane shows

On a rerun, the tooltip and cover checks can change on charts with a fixed range on one side of
zero. The tooltip check tests the centre of the part of a mark's box that the pane shows; the
cover check tests nine points over that part. A mark wholly outside its pane still counts as
drawn. Drawings, app inputs and queries do not change. An app generated before this change keeps
the earlier reader. To check it with the new one, run the workbook again in the same output
directory; on live data the app's pages send their queries again. In a fleet that holds a copy of
the library, updating that copy gives every app the new reader. No rule print changes, so earlier
verdicts are not listed as stale and are judged again only when the workbook is run again.

Of the 376 pages of 26 apps, generated again from inputs kept from earlier runs, the 66 with a clipped pane were
compared in a browser window of 1,700 by 1,200 px, with the same inputs before and after. The others have no clipped
pane; for all but five of them that was read from their inputs, not seen in the browser. The 66 pages hold 381 charts.
The tooltip test point moved on
2,301 marks in 16 charts, including 605 marks in 11 query-planned ones. No tooltip list changed, and no mark went from
reached by a pointer to not reached, or back. In one chart, 29 marks whose old point lay outside the window were not
tried before and are now tried and not reached (309 marks at the window size of the checks). The tooltip check leaves
such a mark out, where it kept one that was not tried; this chart's tooltips are blank before and after. No mark was
covered before or after, so the cover check's change is shown by the library's tests and not by these pages. No kept
result was corrected. In the same chart 56 marks lie wholly outside the pane: the earlier drawing check passed at 389
of 389, the new evidence holds the same 389 marks, and the check was not run on it again. Of the 44 pages of ten
samples two have a clipped pane; on them the test point moved on ten marks in two charts, by about 1.4 px, with no other
change in the evidence. Across the eight pinned samples, no fixture gate or check outcome changed.

The probe stays at version 19: no field is added, removed or renamed, and no app has to be
generated again for `access form-gates`. A run made with the earlier reader is told from a
later one by the kit's source hash in its scorecard (`packages.kit`); `packages.commit` beside it
names the revision the library was read from. A workbook's scorecard without `packages` was
written before this change. An evidence file on its own has no version.

## 2026-12-28: Show filter state in Tableau worksheet titles

On rerun, a worksheet title can show the state of the filter saved on the field it names,
following the control or action that sets that filter. A title leaves out a field value the app
does not have; a mark label and a tooltip leave out the whole line of a field the workbook no
longer has. The text and drawing checks may therefore change even when planning and query results
do not.

Across 300 public workbooks, emitted chart text changes in 53 places on 46 worksheets in
30 workbooks (18 planned, 28 refused). With experimental maps on, it changes in 55 places on
48 worksheets in 30 workbooks (20 planned, 28 refused). Another 23 worksheets without maps
and 22 with maps change only in the copied visual plan; none changes whether it plans.

A title that gets shorter takes fewer lines, and its chart gets the room. In one workbook two
horizontal bar charts that passed the mark thickness check now fail it: their bars are 19.5 px
thick where Tableau's are 10.0 px, because the app gives the axis and the row field label less
height than Tableau does. The long title had hidden this; two other charts of that workbook
already failed the same check for the same reason. In the 15 workbooks rendered before and after,
seven title checks, three tooltip checks and one drawing check that failed now pass, and these two
mark thickness checks that passed now fail. No worksheet or workbook among the 15 goes from pass
to fail.

**Regenerate old assembly input.** The app input format moves from version 18 to 19, and this
assembler accepts only version 19. `run` writes the new input and builds the app again by itself;
regenerate an `app-input.json` kept for later from the workbook, then assemble and build the app
with the matching kit. The version check applies to assembly input, not to a built app. Query
texts and both rule prints are unchanged, so kept query results stay valid. The new app is judged
again; on live data its pages send their queries again.

## 2026-12-28: Hide Tableau mark labels reserved for selection or highlight

On a rerun, a non-text marks card that Tableau labels only on selection or highlight no
longer labels every mark at opening. The plan hides the labels and reports why (`VIS0703`),
even on a card with no label content. Bound label fields stay bound. The app does not
show those labels when a viewer selects or highlights a mark.

The assembly input's version and the gate rules are unchanged. To see the change, run the workbook
again in the same output directory: it is planned again without `--force`. A saved app input used
as it is still labels every mark. On live data the app's pages send their queries again. An app
that is already deployed changes only when it is deployed again.

In 300 public workbooks, 27 worksheets in 14 workbooks change: 5 of them plan with maps off, 6 with
maps on. On 10, the app drew such labels on every mark and no longer does; 3 of the 10 plan in both modes.
One more loses only labels that lay outside its chart, so its picture is the same. The other 16 drew no
such labels. Where labels had taken room beside a chart, the chart now uses it and its marks move.

The pages of 25 of the 27, in 13 workbooks, were drawn from captured rows with maps off, before and
after. They show the loss on 9 of the 10; the tenth has no captured page. No check that passed now
fails, and no worksheet's verdict changes. Four checks of the picture (G4c) change, on two
worksheets of one workbook. Two mark colour checks go from fail to pass, because the labels had
painted a colour that Tableau does not have. Two mark shape checks could not be judged before and
now are: one passes and one fails. It fails on the thickness of the marks. The chart's first pane
is 20 pixels tall where Tableau's is 61, before and after, so its marks were already too thin.
These are counts, not a rate.

The chart plan now calls all 27 worksheets approximate; it called 11 of them exact before.

## 2026-12-28: Draw a Power BI bar at its first category level

On a rerun, a one-value horizontal bar chart that saves two different category columns, the first
explicitly shown and the second explicitly not shown and not hidden, can now be drawn at the first.
Before, it was refused with `drillState`. The app has no drill, so the record names
`drillInteraction`. If another rule still refuses such a bar, the record now names that rule. Bars
with another saved level state, a third category field, tooltips or a series are still refused.

On an offline scorecard, a bar that is now drawn moves from not produced to produced and not
compared. A bar saved this way that another rule still refuses stays not produced, with that rule's
reason. Both rule prints change. On an offline rerun, the scorecard of a report without a bar saved
this way gets a new `rulesPrint` and build commit only.

A hidden first level or value still prevents drawing. So do a plain column as the value, showing
items with no data, and a saved sort on the closed column.

In the public projects the tests read, 42 of 377 zones are drawn (40 before) and 335 are
placeholders (337 before).
Both new bars have the same design: stacked, with a measure as the value and no filter.
No page and no report becomes complete. The values of these two bars have not been compared with
Power BI. The published sample's result remains **1 of 7 visuals, not fully compared**.
Power BI was not observed drawing such a bar when it is clustered, has an aggregate value or has a
filter on the closed level.

The live comparison of the published sample now also asks for the values of such a bar. With a
capture that shows it this adds eight requests, four of them DAX queries. With an older capture that
recorded it as an unknown shape, or without a capture, it adds four, two of them DAX queries, and the
bar is held (`unknownShape` or `noRecord`).

Only an opt-in live comparison sends requests; an offline `rayfin-migrate power-bi run` sends none.
The request counts are estimates from the code, not counts from a run.

## 2026-12-28: Size worksheet tabs from whole-workbook views

In a run, a worksheet's own tab is now planned at the size at which the rendered view read the
worksheet by itself, also when it was read outside the published view: at its own address or at that
of a dashboard that shows it (`oracle evidence --whole-workbook`). Before, such a tab had the size
of the data capture's window when the capture listed it as a tab, and 1000 by 800 pixels otherwise,
and failed the layout check (G4b) where the view's size differed. A tab that neither the view nor
the capture shows by itself stays at 1000 by 800 pixels.

The tab is now compared with the view its size came from. So the layout check cannot find a wrong
page size, and where the worksheet is all there is on the tab, its rectangle agrees by
construction. The check still judges cards, legends, headers and text.

110 of 752 worksheet tabs change size, all from 1000 by 800 to 1600 by 1073 pixels and all in five
workbooks. This is a forecast from the newest kept runs of 151 public workbooks, not a rate. The
five were drawn from their captured rows, with maps off, before and after. On the 110 tabs:

- Layout (G4b): none passed before, 32 do now and none is lost. On 29 of the 32 the worksheet's own
  rectangle is the only one compared.
- Drawing (G4a): 2 go from fail to not evaluable and none turns red. Both charts now fit the width
  of their zone. One cannot be judged because Tableau's values were not captured, the other because
  Tableau orders its rows by a field the check does not reproduce.
- Picture (G4c): the 2 that passed now fail, and 1 goes from fail to not evaluable. At Tableau's
  size the app labels their date axis every half year where Tableau labels each year. On one of
  them the check also reports a thicker line and point markers. That report is false: it takes the
  soft edge of Tableau's line for a line of its own.

This overtakes a sentence of the entry "2026-12-27: Report chart panes drawn outside their zone": of
its three worksheet tabs drawn at 1000 by 800 pixels, the two that would fit at the size of
Tableau's window now do. The third is still 36 pixels too wide and still fails.

To see the change, take a view with `oracle evidence <view> --whole-workbook --out <file>`, which
opens the workbook's sheets on Tableau Public, and run the workbook again in the same output
directory with `--evidence <file>`. The app is drawn again without `--force`. On live data its pages
send their queries again. A run with `--fixture-only` into a new directory sends nothing to Fabric.
No query changes, and the rule print is unchanged.

## 2026-12-28: Keep fixed number ranges on one side of zero

On a rerun, a linear number axis with both bounds above or both below zero keeps its
fixed range. The chart clips marks, labels and reference lines at the pane's edges. With
both bounds below zero, a chart whose bars or areas have stacking switched off and are split
by a discrete field still draws from zero. An authored latitude or longitude range recognized
as a saved map view is dropped with a finding when it would otherwise be applied to a chart:
the saved bounds are in metres and the chart's coordinates are in degrees. Across 300
workbooks per map mode, this changed the input of 13 worksheets with maps off and none with
maps on; no query text changed. An app generated before this change keeps its drawing. To see
the new one, run the workbook again in the same output directory; on live data the app's
pages send their queries again.

In paired browser replays of 91 opening chart drawings per map mode on the same
fixture inputs, 85 drawings changed in each mode. Of the 90 with measurable panes,
47 grew by more than 2 px (36 query-planned); one shrank by 1 px. Drawings more than
2 px wider than their zone went from 23 to none; counting fractions of a pixel they
went from 73 to 79, with the largest overrun 1.92 px. These are widths of the whole drawing;
the drawing check (G4a) judges the plot area, and none of its results moved: 83 pass, 2 fail
and 11 not evaluable before and after, in 96 opening worksheets per map mode. In a separate
guarded chart replay with maps off, the pane grew from 605 to 622 px and all 3,292 marks fit.
The configurations are not additive.

A label at the edge of a fixed range can be cut, or not painted at all when it lies wholly past
the edge. In the 91 drawings, the clip cut text by more than 1 px on 14 (9 query-planned),
including four card titles that lost about half their width. On 2 of the 14, neither
query-planned, some labels are not painted at all: 756 of 3,200 and 48 of 768. G4a still counts
a bound mark that is wholly clipped as drawn: one query-planned drawing no longer shows 56 of
its 389 marks, which were painted outside the pane before, and passes. G4a counts as hidden a
bar without a border that a discrete field splits with stacking switched off and whose value is
exactly the low end of a fixed range above zero, because it now has no length; no replayed
result moved for this reason.
Picture checks can change as marks and labels change size or move. The eight pinned browser
fixtures kept the same drawing and picture check outcomes. Clipping of out-of-range marks was
not compared with Tableau.

## 2026-12-27: Plan dimension-only Tableau worksheets on the many side

On a rerun, a one-pane worksheet without measures that reads a related table only in
filters can now plan; before, it was refused with `multipleTables`. It must group by fields
of the many-side table or by literals, and the relationship must use one physical field at
each end.
The same rule applies to a viewer's selections: a sheet that already planned can now also
answer a combination of selections that was refused because it filters both tables.

Without the data, saved column estimates determine whether one end qualifies as the
many side. A stale estimate can mislead that check; with the data, exact counts decide.
With the data, the planner refuses the worksheet unless the counts show that every row
of the many-side table has a related row. Without the data, rows that have no related row
are not counted, and the worksheet can show a group that Tableau leaves out.

Of 6,190 worksheets in 300 public workbooks, 3,861 are planned without the data with
maps off (3,842 before), and 3,995 with maps on (3,976 before). All 19 are in one workbook.
Six buttons and one month switcher are drawn when their two dashboards open. The six buttons
target panels that Tableau shows or hides by a parameter. In the app, three set a parameter
and three have no action; none opens a panel. The other 12 worksheets plan but are not shown:
their panels are closed at opening and the app keeps them closed. Assembly names those panels
under `zoneVisibility`.

## 2026-12-27: Report chart panes drawn outside their zone

The drawing check (G4a) now fails a worksheet when the plot area of its chart runs more than 2 px
past the left or right edge of the room inside its dashboard zone (`chartOutsideZone`). A worksheet
that passed or was not evaluable can now fail when you rerun, and with it the check for the whole
workbook. Its chart has not changed and its marks can still agree. The same is checked on the
landed app. The check does not judge the upper and lower edges, column headers or axis text. Row
headers that show their field's name are measured with the panes, so a table without rows can fail
by its row headers alone.

The counts are a forecast from the newest kept run of each of 155 of the 300 public workbooks,
3,895 worksheets in all. The other 145 were not counted, so this is not a rate. Only one of the 155
was run again on this version. On fixtures 3 worksheets go from pass to fail (2 with a query, 1
without), 3 go from not evaluable to fail, and 4 that already failed gain a reason; one workbook's
fixture check as a whole goes from pass to fail. The 3 that go from not evaluable to fail are
worksheet tabs drawn at 1000 by 800 pixels; 2 of them would fit at the size of Tableau's window.
No live run was made. Projected from the fixture pages, on live data 2 go from pass to fail, 3
from not evaluable to fail, and 1 gains a reason; the live check of one workbook as a whole goes
from pass to fail and that of another from not evaluable to fail. None goes from fail to pass.

No query, plan or drawing changes, and the rule print is unchanged. To see the new verdict, run the
workbook again in the same output directory: the new program judges the drawing again without
`--force`. On live data the app's pages send their queries again. A run with `--fixture-only` into a
new directory sends nothing to Fabric and judges the fixtures only.

## 2026-12-27: Count bars and Gantt marks without extent as hidden

The mark check G4a now counts a bar, a Gantt mark or a filled heat map cell as hidden, not drawn,
when it has no thickness, or no length for a value that is not zero. A worksheet that passed can now
fail when you rerun: its chart has not changed, but a reader could not see the mark.
A worksheet that failed only because the app drew one such mark too many can now pass; none did in
the runs below. A bar of value zero that has a thickness, a mark whose size value is zero and a
card authored transparent do not fail for this.

In 14 capture runs of 13 workbooks, 8 of 831 worksheet results go from pass to fail; 5 of the 8
worksheets have a planned query. In these runs one workbook's fixture drawing check as a whole goes
from not evaluable to fail. No worksheet goes from fail to pass. Six results that already failed
now report hidden marks. The runs were chosen after a wider screen of kept runs, so this is not a
rate. The same 5 worksheets passed in kept live runs and have such a mark when drawn today from
kept rows; those live runs were not judged again.

The probe, the app input, the query text and the drawing are unchanged. Kept query results stay
valid. To see the new verdict, run the workbook again in the same output directory: the new program
judges the drawing again without `--force`. On live data the app's pages send their queries again.

## 2026-12-27: Record a Power BI comparison

The tool is unchanged. The [Power BI guide](docs/sources/power-bi.md#2026-12-27-published-sample)
records the comparison. For one bar chart, the tool's query returned the five values that Power BI
sent to the page; 1 of 7 visuals, not fully compared.

## 2026-12-27: Size Tableau Gantt ticks to their band or cell

A Gantt mark without a size field draws a tick. Its length is now half the mark size the
workbook writes, as a share of the band step, or of the cell where nothing crosses the
value axis; where the workbook writes no size it is three quarters. In a faceted chart
whose value axis is hidden and has no grid lines, such a tick could have no length, and a
bar no thickness, so that it could not be seen; it has one now. A bar in the same band as
such a tick, or in a faceted chart where nothing crosses its value axis, now has its
written thickness too. Across a continuous field the tick stays 5 px.

The app-input format and query text are unchanged. In the census 60 of 300 app inputs
change: 58 gain `band` on 270 Gantt layers, and two only lose the note that a mark size is
not carried. `band` is the tick's share of the band step or cell, so that note goes; it
stays for a tick across a continuous field. Version 18 already defines
[`LayerSpec.band`](crates/ir/tests/snapshots/app_schema__app_input.snap). An input kept
from before draws these ticks at three quarters with the updated kit until it is
regenerated.

## 2026-12-27: Fit repeated Tableau chart columns inside their zones

A chart with several columns that is still more than 1 px wider than its zone at 20 px per
column is now made to fit where that is possible, also where Tableau would scroll sideways. The
spacing between its columns goes, the columns share the width that is left, and a column header
that no longer fits can be cut short, down to a single "…". The checks read the full header and do
not report the cut. Bars get thinner with their columns, so on a rerun the mark geometry check
can change as well as the picture. If no width fits, the chart keeps its original drawing. A chart
whose columns end wider than 20 px is not changed and can stay wider than its zone. The app-input
format and query text are unchanged.

## 2026-12-27: Draw the innermost column headers below a chart with a value axis on rows

In some charts the kit draws the innermost column field's headers as a band of its own: where
some combinations of the column fields have no rows, or where that field is ordered within each
outer member. It drew that band above the panes. If the rows have a value axis, the band is now
below the panes, as Tableau draws it by default; the outer bands and the column field label stay
above, and row headers stay beside their rows. With no value axis on rows, every column band
stays above.
The axes check now reads the side of each label in a column header band from where it lies against
the panes, so its result can change in both directions when you rerun. No query, plan or app-input
changes.
Tableau's option that keeps the innermost level above such a plot (`hnaxis='false'`) is not in
the app input and no run names it: a promoted header there was drawn above before and is drawn
below now. The panes move up, or become shorter, to make room; chart width, tick size and header
colours are as before.

## 2026-12-27: Draw faceted charts with a repeated size signal

Rerunning can now draw charts that Vega refused because two axes in a cell declared the
same `width` or `height` signal. The kit keeps one declaration and drops only exact
repeats in that cell. Both axes remain. This only lets such a chart draw; it still has to
meet its other checks. Different expressions under one name and other parser errors
are still refused. Charts that did not have the duplicate receive the same
compiled specification. No query, plan or app-input changes.

## 2026-12-26: Use the Tableau parameter's type on marks cards

On a marks card, a Tableau parameter is now continuous when its type in the workbook is
quantitative; before, the app wrote every parameter as discrete there. Nominal and ordinal
parameters, and parameters with no type, stay discrete. A parameter on Rows or Columns remains
a discrete header.

If you rerun a report, the drawing check (G4a), which compares continuity, can stop naming such
a parameter; whatever else differs still fails. The worksheet's structural fingerprint changes
when the parameter is on Label, Color, Size, Shape, Path or Angle; on Detail or Tooltip it
usually stays. A worksheet that was drawn can now be refused, because the app draws no
continuous color by a date, no color by several fields with a continuous one among them, and no
treemap, packed bubbles or word cloud. No worksheet in 300 public workbooks is refused for it.

## 2026-12-26: Use the row check's number tolerance in the drawing check

When the drawing check (G4a) finds different points but counts the same number on both
sides, it now tries pairing the points one to one. In that pairing a measure's numbers
agree within G1's default tolerance (1e-9, absolute or relative) if their column has a
fraction on either side. Columns that are whole on both sides, dimensions, dates, text
and blanks must still be equal. Reference lines and bands can agree at a rounding edge
by the same rule. The first comparison still decides what already agrees, so no
worksheet goes from pass to fail. A layer that still differs keeps the first comparison's
lists, which can name rounding pairs too. No query text, plan or app changes.

Rerunning with the new tool judges the app again, because the gate's cache key includes
the program. The rule print is unchanged.

In an offline comparison over 1,392 kept live reports, 44 of 536 failed data layers and
12 of 105 failed reference lines or bands differed only by rounding and now agree; the
other 492 layers did not. Fourteen reports lose their last failed worksheet and become
not evaluable, not passing. In 2,730 fixture reports kept as of December 26, 2026 at
15:43 PST, 27 of 427 failed reference lines or bands now agree, and none of 1,443 failed
data layers. This describes the kept reports, not what today's build would draw.

## 2026-12-26: Name Tableau zones kept in their opening state

The app still does not switch a dashboard zone when its Tableau visibility parameter changes.
Assembly warnings name this omission (`zoneVisibility`) for drawable zones with a recognized
parameter condition. The scorecard and repair list also report it. No worksheets, query text,
requests, interactive inputs, actions or drawings change. The app-input format is version 18;
use the matching assembler. Reassembly refuses a saved version 17 input.
A run of an app with such a zone now ends `failed`, its catalog entry is not `validated`, and
the failure cannot be accepted as a deviation. Among the 300 workbooks below this can change
the result of one: a run of each of the other 28 would fail without this change too, for
worksheets without a query or for actions that the app leaves out.

In a paired offline replay of the same 300 public Tableau workbooks and saved plans with
maps off, 254 conditions are now reported on 52 dashboards in 29 workbooks.
They drive 385 of the 433 zones counted in the entry on zones that stay in their opening
state; the other 48 follow a constant (7) or a parameter or field that the workbook no longer
has (24), or would draw nothing (17).
Complete apps fall from 53 to 51 and workbooks wholly migrated as planned from 27 to 26.
The 3,842 of 6,190 worksheets planned without the data do not change.

## 2026-12-26: Keep more Tableau measure sorts across levels of detail

When a worksheet draws marks at several levels of detail, a header can now
sort by a sum, count, minimum or maximum that its query already returns.
This can put a chart's rows in the same order as a separately sorted list
of names. Averages, ratios, distinct counts, calculations with their own
aggregate (even a sum), and measures the query does not return still leave
the header in the query's order in these views.

Rerun a workbook to get the order. In an offline replay of 300 Tableau
workbooks, 15 planned worksheets in 10 of them gained one.

No query text changed in an offline comparison of 300 Tableau workbooks
in each mode, with maps on or off.

## 2026-12-26: Document Tableau zones that stay in their opening state

The app does not follow a value that shows or hides a Tableau dashboard zone.
Such a zone stays as it is at opening: if hidden, it is never shown; if shown,
it is never hidden and may cover what Tableau would show in its place. The tool
does not yet name this omission in the result.

In the offline census of 300 public Tableau workbooks, 433 zones on 54 dashboards
in 30 workbooks are bound to such a value: 307 start hidden and 126 start shown.
The workbook has a control or an action that changes the value for 396 of them.
In those 300 workbooks, 240 of the 3,842 worksheets planned without the data
are nowhere in the app for this cause alone, in 24 workbooks. With maps on,
247 of the 3,976 planned worksheets are absent for this cause, also in 24
workbooks. By the saved controls and actions, a Tableau viewer can change the
value that shows 216 of the 240, or 220 of the 247 with maps on. Whether the
data holds each value needed was not checked.

This corrects the completeness definitions in the 2026-12-19 grand totals
entry, in the README and in the user guide. Of the same 300 workbooks with maps
off, two of the 53 counted as complete apps and one of the 27 counted as wholly
migrated did not meet those definitions as published before, for this reason.
No published figure changes here: the counts follow the rule as built.

## 2026-12-26: Keep Tableau member labels in worksheet text

When a worksheet uses a parameter as a field, or defines a column of its own,
its labels and tooltips now show the label saved for a value instead of the
raw value. Rerun a workbook to get them.

A source column's own aliases still come first, and a source with aliases
switched off still shows raw values. A parameter value saved with two
different labels keeps its old text. Filter lists are unchanged. The label wins
over the field's own number format; a label or tooltip with a different number
format still shows that format.

In an offline replay of 300 Tableau workbooks, 73 worksheets gained labels:
61 from a parameter and 12 from a column only the worksheet defines. Opening
text changed on 22 drawn worksheets in 11 of those workbooks, all of them
parameter labels. The 12 are refused without the data, as before, so only
synthetic tests cover them. No query text changed, and the count of
worksheets planned without the data stayed at 3,842.

## 2026-12-25: Check the package for an Access forms source record

`export.ps1 -FormsSources` writes a version 2 record for the exact bytes of
the cleaned package. `access forms` refuses a record for a different package,
an incomplete record, or an older record. A byte-for-byte copy under the app's
name still works. If you change your regional settings, export again and use
the new record; the package does not store those settings.

This also corrects the privacy claim in the exporter's README and the guide:
a query that reads a crosstab without fixed headings has values from your
data as field names.

## 2026-12-25: Use the clicked point for line and area actions

On a rerun, clicking a line or area can filter by the date or other field of a drawn point.
Before, the click sent only the series' fields and a filter that needed the point's field
refused. The tooltip shows the point between vertices too. Inside a filled polygon it shows the
first corner. Points within half a pixel of the nearest drawn point tie. The click sends only
the values they agree on; an action that needs another field still refuses. A series-only action
now stays on when you click a distinct point on the same line, and a Shift-click there adds a
mark instead of removing one. Clicking the same point again clears the selection. In the 300
public workbooks, one line is too dense to identify its dates by pointer. In another workbook,
picking a month now leaves all 14 sheets it filters without a result, because their queries are
planned only without that filter; before, the refused click left them as they were. App inputs
and generated worksheet query text are unchanged.

## 2026-12-25: Name unread sources in Access forms

`export.ps1 -FormsSources` writes the saved-query field metadata and regional settings that
`access forms` needs, without writing rows to that record.

`access forms` names each source of a form that the engine record marks as not read,
instead of saying that its bound fields are missing. `access inventory`, `access data`, and
`access datasheet` ignore a root `forms-sources.json` file when opening an export bundle.

## 2026-12-25: Keep a place for an unshared Access picture

`access forms` keeps the name, position and size of an Image control whose picture it cannot
carry because it is not shared. It reports `ACC0601` and leaves a slot rather than refusing the
form for that picture. It reads no linked file and carries no bytes for that image. A missing
or malformed shared picture is still an error. So is an Image control with no picture at
all. Button pictures are unchanged.

## 2026-12-25: Keep picks distinct on continuous axes

On a rerun, picking a single mark at another date or number on a continuous axis, by
pointer or keyboard, replaces the filter or sets the parameter instead of treating the pick
as a repeat. Clicking another date of a selected member now keeps the member selected;
before, it cleared the filter. An action that reads only the series stays on when the same
series is picked at another date. Picking the same mark again clears its selection, and
adding or removing a mark keeps the others, even after the sheet reloads its data. Parameter
actions can still refuse a pick with multiple distinct values. App inputs and pointer clicks
on line and area paths are unchanged.

## 2026-12-25: Check definitions for one more pinned Power BI project

The live command also accepts one public sample, named in the
[Power BI guide](docs/sources/power-bi.md#report-scorecard). It checks the parts the tool reads,
and requires the exact bytes of twelve more parts that the service returns. If Power BI changes
its base theme, the comparison stops. Being accepted is not a result. On a comparison rerun of the
invented project, the scorecard gets a new `rulesPrint` and build commit only. The offline rule
print and offline results do not change.

## 2026-12-25: Refuse a Tableau sort by a constant drawn on only some panes

On a rerun, a worksheet that sorts by a constant such as `AVG(0)`, drawn by only some of its
panes at different levels of detail, is now refused with `paneGrains`. The app says in its place
that it is not migrated yet, even if the chart looked right before. Tableau can fill the
constant on rows where the app left it blank: a saved summary showed that for one worksheet, and
an earlier live run failed its value check there. The tool refuses rather than guessing which
rows to fill. A sort through another calculation that uses the constant is not covered.

Of 6,190 worksheets in 300 public workbooks, 3,842 are planned without the data with
maps off (3,843 before), and 3,976 with maps on (3,977 before). A run with the data can
refuse some of them when a key repeats or text differs only in case.

## 2026-12-25: Use one Power BI definition recipe for both reads

On a comparison rerun of the invented project, the scorecard gets a new `rulesPrint` and
build commit only. The folders, parts and saved binding that the comparison checks now come
from one recipe, used before and after the queries. The checks are the same, and the command
still accepts only that project. The offline rule print is unchanged.

## 2026-12-25: Correct what the Access exporter's cap refuses

No command and no result changes. The entry
[Raise the limits for saved Access joins](#2026-12-25-raise-the-limits-for-saved-access-joins)
says that the exporter can refuse a table long before the join limits. It refuses the whole export,
and there is no complete bundle to use. The [guide](docs/sources/access.md#known-limits) now says so.

## 2026-12-25: Compare Power BI groups with a default sort

On a comparison rerun, a drawn chart with one group and one value can compare
by group without requiring its saved default order.
It also no longer holds the other charts on its page, even if it is itself held.
The capture must report fewer detail rows than its retained request limit, and a
separately read count must agree with both sides. The order of the groups is not
checked. A missing limit or row count, or rows at or above the limit, cannot pass.
A drawn card with a default sort still holds its page. Explicit sort and the capture
format are unchanged.
Both rule prints change; on an offline rerun, the scorecard gets a new
`rulesPrint` and build commit only.

## 2026-12-25: Leave default sort out of Power BI state for an undrawn visual

On a comparison rerun, a visual with no produced query no longer holds the other
charts on its page just for having a default sort. It is still not drawn or compared.
Explicit sort stays in the expected state. A default sort on a produced chart or an
ambiguous binding still holds the page. Both rule prints change. On an offline rerun
the scorecard gets a new `rulesPrint` and build commit only.

## 2026-12-25: Compare Power BI values beside a closed bar level

On a comparison rerun, a readable bar with one active category, one explicitly closed
category and one value no longer holds the other charts on its page if the capture observes
empty drill state. The closed bar is still not drawn. A bar with two active category levels
now holds its neighbours. Any refused file in the model, or in the report other than a
page, visual or bookmark, now holds every page. A plain slicer with an empty filter
entry no longer holds; a saved condition or refused filter still does.
Default sort, explicit sort, drawing and report admission do not change. Both rule prints
change; on an offline rerun, the scorecard gets a new `rulesPrint` and build commit only.

## 2026-12-25: Check Power BI saved state without guessing drill

On a comparison rerun, a readable culture with only Q&A linguistic metadata no longer
holds a page on its own. Nor does a plain slicer in any display mode; before, only a list
slicer could pass. The slicer must have no saved selection and no entry in its own filter
list, and the capture must still observe an empty slicer state. Three cases now hold a
page that could pass before: a list slicer with an entry in its own filter list, with or
without a condition, and a capture that describes empty drill state from the definition
rather than observing it. The live result in #114 used the latter kind of capture: this
build would hold the two charts that matched then, and the copy with one changed value
would end with exit 5 instead of 1. We have not repeated that run. Offline scorecards
get a new build commit and `rulesPrint`; both rule prints change. What the tool draws
and which reports the command can compare are unchanged.

## 2026-12-25: Keep a Tableau constant axis on its own pane's rows

Where only the finer of two nested panes draws an axis that is `MIN` of a number, the
planner now computes that constant on the finer pane's rows and leaves it blank on the
coarser pane's rows. The
[bounded rule](docs/evidence.md#a-constant-axis-at-a-finer-pane-grain) comes from saved
Tableau summaries, not Tableau documentation. The worksheets it decides were refused
before. It does not admit a constant `SUM`, a constant that a sort reads, or a calculation
drawn only on the finer pane's marks card.

With maps off, over 300 public workbooks, 35 worksheets newly plan offline (3,808 to
3,843), and **at most 16** of them can plan with their data: the other 19 need a
relationship whose one-side key repeats there, and a run refuses it. No worksheet lost its
plan, and no existing plan changed its own query. Another 15 worksheets lose this refusal
and stay refused for other reasons; three are refused with a different explanation.

On a rerun, the saved requests of nine dashboards gain one statement for each new
worksheet (three go from one request to two), and one more dashboard's requests are
renumbered. In one workbook, the new worksheet joins the click actions and the highlighting
of its page: it and the page's other charts clear each other's selection, and it takes part
in one highlight. A click on it also sets three filters, but the app draws the worksheets
they filter as placeholders, so nothing shown is filtered. In the other apps, filter
controls, click actions and highlighting do not change. Shared models gain the columns and
the one relationship that the new plans read, and lose one hidden column that nothing read.

Three live windows ran. The live evidence is one window with maps off: both builds on
seven workbooks, then two controls, each a deliberate fault that must be caught. The 16
worksheets that can plan with their data matched their saved rows: 12 also matched in the
built apps, and four were judged by query rows only. The other 19 were refused on both
builds. The 268 existing worksheets compared returned the same rows on both builds; a
run refuses two more on both, because a key repeats in their data. Of 148 existing charts
drawn at opening with a query, 146 matched; two were not judged. Each control filled one
cell this change leaves blank, in a different worksheet. Both were caught on null
handling only, with all other cells and keys unchanged. Neither filled a zero. The
other three axis constants that are blank in the first control's coarse row come from
an older rule and were not tested. The actions and selections of the built apps were
compared, but no click was made, and nothing is claimed about appearance or hovering.

## 2026-12-25: Cover more source files in the Power BI rule prints

On an offline rerun of `power-bi run`, the scorecard has a new `rulesPrint` and a new build commit. Nothing else in
it changes: on the 39 pinned public inputs the 30 scorecards differ only there, and the nine refusals are the same.
The offline print now covers 50 source files, up from 21. Before, a change to how a report is read or drawn could
alter an offline scorecard and leave its print as it was. The print of a live comparison changes too. It covers the
same 86 files as before.

## 2026-12-25: Draw Power BI stacked bars with one value and no series

On a rerun of `power-bi app-input` or `power-bi run`, a stacked bar with one value and no series can now be
drawn, as a clustered bar. The `app-input` record says so (`substitutedFrom`); the page and the scorecard do not.
On the scorecard such a bar moves from not produced to produced and not compared. A stacked bar that still cannot
be drawn now gives its own reason instead of `typeNotMapped`. On the 39 pinned public inputs eight bars are drawn
(40 of 236 visuals, up from 32) and ten change their reason. Eight of the 30 scorecards change apart from the
build commit and the offline rule print. No page or report becomes complete, and nothing is
compared with Power BI that was not compared before. The rule prints of the offline and the live comparison change.

## 2026-12-25: Record the observed Power BI comparison

The [Power BI guide](docs/sources/power-bi.md#observed-comparison-results) now gives the results of three comparisons against the service. No command and no result changes.
[Compare one invented Power BI project (Windows only)](#2026-12-24-compare-one-invented-power-bi-project-windows-only) was merged on 2026-12-25, not on 2026-12-24 as its heading says.

## 2026-12-25: Leave out filter action targets the app does not draw

A filter action no longer sets a filter that nothing in the app reads. An action left with no
target is not wired and is named in the report (`filterTargetNotDrawn`). Before, such an action
could refuse a click or stop a neighbouring chart's selection from clearing, for a filter that
changed nothing. In the offline census of 300 workbooks with maps off, six generated app inputs
change and 229 writes go: five apps have shorter actions in `src/state/actions.ts`, and one
leaves out an action whose only target it does not draw. An offline port of the component
library's selection code over the generated app inputs found no click that answers differently
in the six; for two apps the exhaustive comparison stopped at six clicks. No app was run for
this check, and no pinned capture records a click in them. In the one app that loses its action,
a table's selected rows no longer persist when the viewer changes page or changes the filter the table reads, because the action that kept them
filtered nothing the app draws. No query changes. The census now counts 1,227 worksheets in 176
workbooks with an action left out, up from 1,226 in 175.

## 2026-12-25: Raise the limits for saved Access joins

On a rerun of `access data`, a saved join that was refused for its size can become a view. The tables of one join can
hold up to 500,000 rows together, and each step can give up to 250,000; the [guide](docs/sources/access.md#queries)
lists every limit. A join over a limit is still refused alone, but its cause is now `joinRows`, `joinMatches`,
`joinSize` or `joinShared`. `joinLimit` is left for too many tables or levels of parentheses. A join with no result
rows can open too; its view has no rows to check. Views carried before keep their SQL. But if the rows of a newly
carried join differ from Access's, all query views are withheld and the command exits nonzero, on an export that passed
before. The exporter has its own cap and can refuse a table long before these limits.

## 2026-12-24: Compare one invented Power BI project (Windows only)

With `--workspace`, `--report` and `--model`, `power-bi run` compares the invented project in this repository with its published copy. It works on Windows only and refuses any other project. Without the three flags nothing changes. No result is a full pass.

## 2026-12-24: List the rows once for more Tableau dual axes

The planner now shares one row set for more folded dual axes whose two layers draw different
measures at the same grain. The shelves must already hold every marks-card dimension and have
plain or grouped headers, or continuous date parts without a header. A raw date header, another
continuous shelf measure shared by both layers, Measure Names or Measure Values on the view,
and a discrete aggregate on the later card alone prevent a shared listing. The new rule also
refuses quick percent of total on either axis and any fold that pairs circles or shapes
with either a line or an Automatic mark that the planner does not infer as bars.
Established older listings and specific refusals take precedence.

The older line-and-symbol hold for a repeated axis now also covers a discrete date-part
header. The offline probe found no additional real worksheet refused.

The rule comes from saved summaries, not Tableau's documentation. Before the percent and
raw-date holds, the planner's shape check matched 83 worksheets with saved summaries: 69 listed
once, including 25 in eight workbooks that depend on the new rule; 13 did not distinguish the
cases, and one with quick percent of total listed twice.
In the offline census with maps off, 3,808 of 6,190 worksheets plan, up from 3,786. There
are 22 gains in seven workbooks and none lost. In a live run, 20 of the 22 returned the saved
rows. Guards on the sort of a table calculation refused the other two, which show a query
error ([evidence](docs/evidence.md#layercopies)). The 3,786 already planned worksheets keep
their own query text. On a rerun, seven saved requests change and two are added; one fused
statement gains a grain. Eighty-four refused worksheets change only their explanation, and
five lose `layerCopies` but stay refused for other reasons. Complete apps stay at 53, and
wholly migrated workbooks stay at 27.

## 2026-12-24: Bound Power BI comparison retries and follow-ups

The comparison limits repeated metadata and query reads separately and checks that definition
reads have settled. No command uses these limits.

## 2026-12-24: Carry nested Access inner joins and column aliases

On a rerun of `access data`, a saved SELECT that joins two to five carried tables can
become a view. Each inner join must use one equality of stored Long Integer fields,
and one that is an operand of another must be in parentheses. A named field in such
a join can have an alias. Chains without parentheses, outer joins, table aliases and
aliases in one-table queries stay refused; the [guide](docs/sources/access.md#queries)
gives the limits. Views carried before keep their SQL. But if the rows of a newly
carried join differ from Access's, all query views are withheld and the command exits
nonzero. The converter compares the rows with its own evaluation; it runs no SQL.

## 2026-12-24: Test Power BI comparison card decisions

Loopback tests cover authority, counts and replay. No command reaches the comparison.

## 2026-12-24: Test more Power BI comparison reads

Loopback tests cover definition names and waits, late or non-object replies, and
query replies marked as partial (HTTP 206). No command changes.

## 2026-12-24: Refuse three uncertain Tableau dual-axis arrangements

Three previously planned worksheets now refuse as `layerCopies`; the census's private list
names them. One folds different measures beside a header and a raw continuous dimension
(722 rows, 361 distinct; the wrong result recorded below). The other two fold a line and
circles on the same measure under a raw discrete header: one has no marks-card dimension
(12 rows, 6 distinct), and the other has a colour dimension (24 rows, 12 distinct).
Each saved summary lists each row twice where the planner listed it once. The dashboard
with the colour-dimension fold loses that worksheet's statement from its shared saved request.
On a rerun, that worksheet's own standalone dashboard legend goes from one entry to none.

The evidence is thin. At the view's grain, with different measures, a header, and continuous
shelf dimensions, the planner requires those continuous dimensions to be date truncations.
It also holds the older once-listing for a line and circles or shapes at the view's grain
when both folded axes draw the same measure, the opposite shelf has a raw discrete header,
and neither shelf has a date part, truncation or continuous dimension. The repository's
pinned-sample test stopped a broader hold: in `drill`, a fold over a raw continuous date
with Detail on the marks cards and no header lists once (four distinct rows) and keeps its
plan. A fold over a raw continuous date-time also keeps its plan; it has no header or saved
summary.
A fold of two different measures with quick percent of total on either axis also holds an
older once-listing. Six already refused worksheets gain the percent cause; four have no saved
summary. Holding a single percent of total is caution, not an observed double listing.
Four other already refused worksheets gain a `layerCopies` cause: three from the
continuous-dimension hold and one from the line-and-symbol hold. No previously refused
worksheet is now planned.

## 2026-12-24: Carry two-table Access inner joins

On a rerun of `access data`, a saved SELECT can become a view if it joins two carried
tables with one `INNER JOIN` on stored Long Integer equality. Named fields and `table.*`
can be mixed. The full report names each output column's table and field. Offline, the
converter compares its own evaluation with Access's rows without running SQL. An
over-limit join is refused alone; exports without joins are unchanged.

## 2026-12-24: Test the Access datasheet's proof and text edge cases

Tests cover an export changed between passes or replaced after proof, damaged attachments,
differing table proofs, inventory disagreement, unsuitable keys and exact exported text.
The guide identifies which outputs hold private rows. No command result changes.

## 2026-12-24: Test paired Power BI definition waits

Loopback tests cover unequal waits, immediate and pending replies in the same pair, and
duplicate operation IDs. Local contributor checks now include the two extra Rustfmt commands.
The Power BI command stays offline.

## 2026-12-24: Plan a read-only Access datasheet from exported rows

`access datasheet` plans one generated page over a verified export: its selected table's
Long Integer primary key and one persisted Short Text column, ordered by key. The fixture
build reads the export's rows and reads no Fabric. It refuses hidden or unproved sources,
unsupported projections, more than 500 rows, and missing or mismatched proof.
Existing commands and their output are unchanged.

## 2026-12-24: Bound the Power BI comparison bracket

The test-only comparison bracket uses one bounded session for metadata, definitions and Arrow
queries. It checks the pinned project before the token lookup and starts both definitions before
waiting. The dev-only Fabric feature `test-read-session` supplies a test clock and invented
token through `ReadSession::stand_in`. A date paired with a date-time or a nontext filter sends
no count and stays undecided. No command uses the bounded comparison.

## 2026-12-23: Carry whole-table stars and calculated-field reads from Access

On a rerun of `access data`, a sole `*` or `table.*` over one carried table
expands to the complete checked column list in table order. A star that would
include an attachment or a calculated field is refused by name. A named Short
Text calculation already carried by the table can be read through the view
without repeating the calculation. The full report marks these cases with
`expandedColumns` or `readsCalculatedField`; `starDeferred` and
`computedFieldDeferred` are no longer reported. The view stays unordered, and
expressions in the SELECT list are still refused. The proofs compare against the
exported query results offline; that does not run the view on SQL.

## 2026-12-24: Test and tighten the bounded Power BI read controls

The opt-in library path honours request bounds and expires stale quota markers. A completed
read reports its retries and quota waits. Local stand-ins check read admission, query
deadlines and reply classification. No command uses the path. Nothing has run against the service.

## 2026-12-24: Bound the library reads for a Power BI comparison

The opt-in read path shares one comparison deadline across token lookup, quota waits and
responses, and keeps an HTTP error status when the reply body cannot be read. No command
uses the new path.

## 2026-12-24: Bracket Power BI comparisons in tests

The test-only comparison checks definitions and refresh evidence around bound app and count
requests, then discards verdicts if that evidence is lost. No command uses this path.

## 2026-12-23: Read and match Power BI definitions in the libraries

The libraries add bounded definition reads and an exact revision match for the invented
comparison project. These checks are built and tested with local stand-ins, not used by a command.

## 2026-12-23: Carry four measured Tableau colour ramps

Rerunning a workbook can change its mark colours and colour legends if it
names `blue_10_0`, `orange_blue_diverging_10_0`, `red_black_10_0` or
`tableau-blue` without defining the ramp. The app carries colours measured
from rendered legends instead of the default blue ramp. The fallback
diagnostic goes away where the name is resolved. Inline and workbook-defined
ramps still take precedence within a layer. Automatic and other unknown names,
planning, queries, served data, null colours and the experimental map switch's
default are unchanged.
When a worksheet gains a ramp, other colour scales in the workbook may get
new generated identifiers, even on a different field, but their colours and
settings stay the same.

## 2026-12-23: Harden saved Access query reporting

When rerunning `access data`, a recorded action query reports ACC0711 `kind` and
ACC0712 `actionNotRun`, or the earlier reason the exporter recorded for it, such as
`externalSourceNotRun` or `engineNotSandboxed`. ACC0711 `action` is for SQL with `INTO`
that the engine lists as a select.
Unsafe source or field names parsed from SQL are omitted from refusal details.
Field lookups and retained sort keys count against the query budget; exhaustion
while binding or reading a saved sort is reported as `bindingLimit`. An unreadable
active saved sort reports `savedOrderByUnresolved` without ordering the view. When only
the query proof fails, stderr again prints count-only attachment re-export hints
unless `--summary` is set. Its failure message says the table project staged for
the table proof was published without being re-proved.

## 2026-12-23: Check Power BI revision inputs in the libraries

The libraries add checked IDs, read-only metadata requests, and a definition revision
recipe. Tests use invented replies. No command uses the new code or changes its output.

## 2026-12-23: Build the independent Power BI group count

The test-only comparison bridge can send a separate count of displayed groups with at least
one nonblank measure. It uses the comparison's certified filters and the bounded Arrow path.
Scalar visuals do not send a count. No command uses the query; offline results are unchanged.

## 2026-12-23: Write proved SQL views for direct Access queries

`access data` writes unordered views for saved SELECTs that name persisted columns of one
carried table and have a matching DAO export. It reports refusals and sorts left behind. A
saved sort key can use the query's own name for a projected field. Any active saved filter
refuses the query, even if its text cannot be read. Other refusals include `alias`,
`orderByUnsupported`, `externalSourceNotRun`, `engineNotSandboxed`, `valueTooLarge`, and
`rowTooLarge`. The offline proof counts duplicate rows and checks the staged views against
exported results without running a SQL database. If it fails, the command withholds all query
views, publishes the tables and load script staged for the table proof without rewriting or
re-proving them, and exits 1. Without exposing data, stderr names `queryProof` for a view that
does not match, or `bundleChanged`, `queryProofLimit`, `queryProofOverflow`, or
`queryProofUnreadable` if the proof could not finish. The live checker reads the query hash
views and checks the view catalog across schemas, excluding only views the service marks as
shipped. Case files for exports with saved queries, including existing ones, now need
`expectedQueries` and `expectedQueryRows`, and the exact `expectedQueryIds` when views are
expected.

## 2026-12-23: Bound Power BI Arrow queries in the library

The bounded Arrow library transport is tested against a local stand-in, with a test-only
typed app-result adapter. No command uses the transport. There is no independent group-count query.
The offline Power BI command still sends no query; its outputs and rule print are unchanged.

## 2026-12-23: Experimental filled maps account for omitted rows

The map counts each outline once by its ID, even when loaded both inline and
on demand. A name shared by different IDs is still ambiguous, and conflicting
outlines for one ID are not drawn. Beside the geographic unknown count, an
expandable list names returned rows with missing fills and explains why.
Where part of a territory has no boundary, the rest is still filled. No
colour is assigned to missing colour values. The switch stays off by default.

## 2026-12-23: Test Power BI report scorecard mapping

Invented typed results exercise report values, evidence holds, request order and roll-ups.
These are tests only. The offline command still sends no query and its outputs are unchanged.

## 2026-12-23: Write an offline Power BI report scorecard

`power-bi run <project> --out <dir> [--capture <file>]` is the first registered report command.
It writes version 9 JSON and HTML with the project's declared scope, conversion refusals, capture
coverage and the exact input digests. It executes no query and therefore cannot match or fail
visual values. Invented typed replies in tests exercise matches, mismatches, query failures and
window diagnostics through the card adapter. A finished card exits 5 (`notFullyCompared`).
Excluded pages retain their declared kind when present; binding-only tooltips show `Tooltip`
and untyped hidden pages show `page`.
The Power BI inventory and app-input commands and the Tableau run path are unchanged.

## 2026-12-23: Access attachment fields become SQL child tables

`access data` writes one child table per supported attachment field. It carries
the original bytes, filename, type and DAO metadata, including repeated files.
The child links back to the parent's primary key. Version 2 exports include the
original byte length and SHA-256, and the SQL proof checks the exporter's hashes.
The limits are 512 KiB per file, 16 MiB and 10,000 occurrences per source table,
and 4 MiB per encoded parent record. Re-export old count-only bundles; they still
refuse the parent table with `ACC0702`, as do fields that cannot be carried in full.
A Fabric round trip on 2026-12-23 matched 3 parent rows in 1 parent table and
7 attachment rows in 2 child tables for an invented export, including one parent
with no attachments. The pinned template matched 233 parent rows in 9 parent
tables and 9 attachment rows in 1 child table. No unexpected table or view was
found. Both scratch databases were hard-deleted (HTTP 200) and verified absent.
The round trip was repeated after the final cleanup correction, with the same
counts and two hard deletes. Plain-delete fallbacks were tested only with
stand-ins. Maximum-size live publishing and compressed storage inside Access
were not shown. Non-null flags, timestamps and URLs were covered with stand-ins only.

## 2026-12-23: Access exports write bundle format 2

The exporter emits format 2 with per-occurrence attachment evidence. Version 1
bundles without attachments still work. Missing or damaged indexed parts are
diagnosed, and converter refusals name the affected field and cause.

## 2026-12-23: Access readback requests permanent cleanup

The readback runner requests permanent deletion of its scratch databases first.
It reports a recoverable fallback when the caller lacks that right. When the
service reports that hard delete is unavailable for the feature, item type, or
tenant, the runner uses plain delete and reports it as permanent.

## 2026-12-23: Access readback cleanup survives a console write failure

A console write during stop cannot interrupt cleanup or replace its result.
The Access exporter also identifies the temporary-macro inventory fix in its
stamp.

## 2026-12-23: Record scope and evidence on report scorecards

The shared report scorecard records the declared pages and visuals, exclusions, capture coverage
and aggregate comparison counts. All-null matches count as compared, not substantive. The page
and stderr distinguish complete substantive comparison from incomplete coverage; neither is a
pass because other gates did not run. On unusable pages the writer clears row counts, measure
statistics and window checks. The reader rejects cards that retain row counts or window checks
there, whose counts contradict each other, or that carry app-gate failures or accepted deviations.
A claimed key-only match with conflicting row counts is refused on usable evidence and withheld
on unusable evidence. Errors name the offending page, visual or measure, and failed visual IDs
are quoted. The version stays at 9 and the Tableau card is unchanged. No report comparator is
registered yet.

## 2026-12-23: Bind Power BI project visuals for offline comparison

The Power BI library joins exact technical visual names to the emitted static
query, checks saved state against independent settings, and binds typed query
answers for the existing value matcher. Visible group members stay in scope.
Missing or failed capture evidence remains distinct from an unproved saved state.
A proved column mismatch fails even for windowed evidence; two complete empty
tables whose column IDs and roles agree hold. A separate group count checks
completeness; its failures stay separate from app query failures. No command,
service call, or conversion result changes.

## 2026-12-23: Check the outlines painted for filled maps

With the experimental maps switch, the mark gate reports whether each visible fill paints the
bundled outline for its captured country or state and contains Tableau's point. This checks place
and containment, not equality with Tableau's boundary. An otherwise passing, unheld fill fails
on a wrong outline and is not evaluable if the check cannot decide: duplicate
captured keys and partial points are undecided, not evidence of a wrong paint, and a separately
proven wrong mark still fails. County and metro fills, maps of several layers without a grain column,
a fill whose captured places are all unknown and a chart layer without a map layer are not
checked and keep their verdict. Live generated coordinates stay held, but fixture G4a judges the
fill unheld: a wrong or undecided fixture outline can fail the run (exit 1 instead of 5). The maps
switch and all three rule digests are unchanged.

## 2026-12-23: Read Power BI capture records and compare native values

The Power BI library reads version 1 capture records and compares one bound visual
with a caller-supplied table. It checks saved state, displayed grain, native types and
completeness before offering a value verdict. Reals and wall-clock date-times have one
record spelling. A proved difference still fails if matching reaches its budget; the
comparison counts rows omitted from its statistics. This adds no command and does not
change offline Power BI assembly inputs or Tableau rules.

## 2026-12-23: Hold report visuals when matching cannot finish

When the matching budget runs out without a decisive mismatch, the report scorecard records
`matchingUndecided` and leaves the visual uncompared. A mismatch the matcher established still
fails. Once the budget is spent, later groups with several real measures are not decided, so a
plain difference there is held too. Tableau's value gate still fails in this case; whether it
should is a separate decision. The scorecard stays at version 9. No report comparator is
registered, so no result changes today.

## 2026-12-23: Short Text calculations in Access SQL projects

`access data` writes supported Short Text calculations as SQL computed columns, not
stored export values. It supports simple text literals and same-row Short Text
references, alone or joined with `&`, when the result fits the size Access reports.
Other calculations still refuse the table by field with `ACC0701`.

## 2026-12-23: Stop Access readback without interrupting cleanup

The opt-in runner stops in-flight work and finishes cleanup by recorded database
id even if stop signaling fails. It reports creates that were in flight at stop
and any still unconfirmed after cleanup. It bounds the wait for a blocked DACPAC
publish without replaying it. Synthetic checks retain the first error if rollback
also fails. The exporter and offline `access data` are unchanged.

## 2026-12-23: Preserve Fabric's form of the invented Power BI model

The invented comparison fixture keeps Fabric's returned PBISM and TMDL. Its source
content key and generated app package suffix change; all other generated app input
bytes stay the same. No reader, report definition, or comparison rule changes.

## 2026-12-22: report comparison evidence

Report scorecards keep all visual mismatch classes as fixed reason codes and record a separate
digest of their comparison and verdict rules. The published scorecard schema rejects files naming
both a report and a workbook, as the reader does. The report matcher refuses unreadable dates rather
than matching identical invalid values. The scorecard stays at version 9 because no report scorecard
was published. No Tableau result changes.

## 2026-12-22: Generated coordinates on outline-only fills

With the experimental maps switch, the live data and mark checks report generated
coordinate numbers as not compared for an outline-only fill whose geographic check
passed by outline. Fills with visible mark labels still compare those coordinates. A worksheet
that failed on the generated numbers alone can become not evaluable (exit 5 when nothing else
fails without an accepted deviation). This is not a pass and does not verify the painted outlines.
Coordinate availability and the other fields are still checked. The rule print is unchanged.

## 2026-12-22: Verify Access table rows in Fabric

The Access exporter now skips temporary macro names beginning with `~`, as it
already does for tables and queries. The pinned Northwind Starter sample can
now pass the inventory check and produce a project with eight tables and 223
proved rows. One table with ten rows is still refused for unsupported fields.
The default export refuses this sample because it contains `AutoExec`; the
documented full export of the pinned sample requires `-AllowAutoExec`. The
inventory comparison is unchanged, and engine-only exports still cannot feed
`access data`.

The standalone Fabric readback script publishes a generated project to a scratch
workspace and checks counts and every row-hash occurrence over SQL. It records
scrubbed request failures, bounds transient read retries and removes database
items by recorded id. Press Ctrl+C to stop the readback and let the runner verify
cleanup; its receipt records the stop and any earlier failure. It never blindly
repeats a write. Follow-up URLs must be
documented HTTPS routes at the Fabric API host or at a host under
`fabric.microsoft.com` or `analysis.windows.net` returned by the API to this run.
`-Observe` creates and removes one scratch database without publishing or opening
a SQL connection. The complete run matched 13 counts and 25 hash occurrences
across six fixtures, plus eight counts and 223 hash occurrences for the pinned
sample. `access data` itself stays offline.

## 2026-12-22: shared report value comparison

The run library can take a source-supplied report comparison without a Tableau workbook or view URL.
Scorecard version 9 records report comparison evidence separately. A report that did not fail
exits 5, whether some visuals were not compared or all matched but other gates were not run.
No source registers a report comparator yet; the `run` command still takes Tableau workbooks.
Tableau keeps the same fields and comparison rules, and batch comparisons read versions 8
and 9 together.

## 2026-12-22: Power BI producer binding view

The offline producer exposes exact PBIR page and visual names alongside the emitted
sheets, query modules and semantic result columns. Duplicate names do not bind.
The assembly input format and bytes are unchanged. An invented PBIR and TMDL
project exercises the binding without comparing values.

## 2026-12-22: stacked Power BI bars and the new Card

The Power BI inventory reads `barChart` and `cardVisual`, including their saved
query roles. Neither is drawn. For non-slicer query visuals, an unhandled formatting
object is named once at its own pointer; fields inside it are not bound. On existing
visual types in the public projects, 320 findings move from `/visual/objects` to the
object's own pointer, including 250 on visuals already read. None is lost. A tooltip
without a type no longer reports a missing member; saved `show` and `section` are
named as unhandled. A `Canvas` tooltip still yields its action when `sentenceTemplate`
is named as unhandled. A chart missing its category names `query.queryState.Category`
in the producer's shape refusal.

On the 38 public projects, 56 more visuals are read and 48 more saved queries are
ready: their fields and filters are bound, but that does not mean the query can run.
Nothing more is drawn or run. Eight are blocked by a slicer whose saved selection
the reader cannot read or rule out. The 32 drawings, 345 placeholders and 32
generated DAX queries are unchanged.

## 2026-12-22: Power BI visual and group files labelled 2.14.0

Visual and group files labelled `visualContainer` 2.14.0 were refused with `PBI0002`,
so their visuals were not read. They are now read as 2.13.0, assuming nothing the
reader reads changed, with `PBI0008` at `/$schema`, including files later refused
for another reason. Few are drawn: most are on pages that are not produced, and most
of the others become placeholders. The inventory, full producer record and summary
count those files. Affected reports and their produced pages are
`producedFromUnpublishedRevision`, not compared with Power BI. A visual with an
unknown root or `/position` member is not drawn, whatever its revision. Other unlisted
revisions, including 2.15.0, stay refused. The public sample inventories, producer
records and app inputs are byte-identical.

## 2026-12-22: check generated Access SQL over a Fabric SQL connection

Six synthetic SQL projects published to Fabric with 13 table counts and 25 row hashes matching
the Access exports. Eight deliberate changes were reported: six by key, two by row hash. The
[receipt](docs/sources/access-sql-evidence.md) also records repeat deployment, the next AutoNumber,
and a 255-field table. Tests pin the existing `ACC0707` refusals of SQLCMD substitutions in
column names and of field names that differ only by trailing ASCII spaces. No output behavior
changed.

## 2026-12-22: Measure Values takes its saved cell format

Where the app draws no totals, a Measure Values member shown in the saved view with no number
format of its own takes the saved cell format of Measure Values. A saved Automatic setting (`N`)
does not supply a format. If none is saved, the member uses grouped integers only when its value
labels a mark and every folded source field and result is known to be integer.
Rerunning changes member formats on 46 sheets from 24 of 300 workbooks: 31 sheets take the saved
format and 15 take grouped integers. On five of the 31 sheets, 46 members a viewer can switch on
stay automatic. On three of the 15 sheets, only one of two members labels a mark: the other keeps
its text, so a whole number can appear without a decimal beside one with a decimal. On saved
tooltip observations the match rose from 410 to 507 of 542, with none of the earlier matches lost.
These are tooltips, not labels; only 11 of the 46 sheets have any. The integer rule rests on 14
gains from one workbook and is not validated on another sample. 28 texts still lack a currency sign.
Seven more matches on two pairs are left out because the sheet draws totals. Totals, axes, legends,
queries and the outermost-row scrolling exception for automatic text are unchanged.

## 2026-12-22: saved Power BI number formats

The offline producer applies supported saved numeric formats, including grouping,
currency text, percents, scaling commas, and negative and zero sections.
Number patterns keep whole digits for whole-number results and unknown types,
format declared fixed decimals as received, and round known doubles to 15 significant
digits before applying the pattern exactly. The producer refuses an unlisted or general element
format that scales or cannot be read. An unscaled general element format is named
unless ignoring it would leave a scaling field format in use, which is refused.
Without a declared type, a whole value of more than 15 digits can differ from
`FORMAT`, even where the app without formats drew it right beside a fractional
row. From `1e21` it can be written with an exponent.
Chart data-label formats are only named: the app draws no data labels. An unlisted
readable, unscaled format such as `#,0.##` is also named. A readable list slicer without
a saved selection no longer blocks its page unless a saved sync selection blocks it.
App input is published only after the new file is complete.
In the record, `formatScale` is now `formatNotApplied`, `displayUnits` and
`logarithmicAxis` are new, and the `fixture` key is gone.

On the public samples, 12 visuals that were refused for their formats are drawn.
Thirty-two zones are drawn on 14 of 76 pages, up from 20 on 12 pages. Twenty-five
of those zones apply a saved format. The 20 retained DAX queries are unchanged.
The record is now `power-bi-record/1`; app input is format 17. The output is
produced, not compared with Power BI. No generated query has been run against a model.

## 2026-12-22: Power BI number format answers

The kit tests now check its number formatter against en-US Power BI `FORMAT` answers for
synthetic values. Callers can opt in to retaining whole or fixed-decimal digits, or to
rounding a double once to 15 significant digits before applying a number pattern exactly.
Output without the option is unchanged.
The test data records the engine's answers; it is not a comparison with Power BI visuals.
Assembly input is now version 17, with optional precision beside the number pattern.
An older assembler rejects version 17. Sources that don't set precision keep the same formatting.

## 2026-12-22: decimals, colour and size no longer follow a table's scroll; axis ranges still do

In a scrolling table, automatic decimals in number labels and tooltips, and continuous mark colour
and size ranges, now come from the whole filtered view.
A scrolling table with Measure Names as its outermost row header keeps the earlier rule for
automatic decimals: there a window can hold one measure alone, and its decimals were then that
measure's own.
**Most tables that changed on scrolling still change:** automatic axis ranges follow the rows in sight,
so the same bar length can stand for another value. Of 62 sheets seen changing, 52 have such an axis;
10 should now be steady. **The first screen can
change too:** on made-up rows, 38 of 495 scrolling tables open differently, 23 with fewer decimals and
18 with another colour or size range (three both). The fewer decimals agree with Tableau's image on
five sampled sheets; the colour and size ranges are not verified against Tableau.
Authored formats, reference values, discrete colour, size and shape, and row and width fitting
keep their existing rules.

## 2026-12-22: write Access tables as a SQL database project

`rayfin-migrate access data <BUNDLE> --out <DIR>` writes an offline SQL database project
and checks its written rows against the exporter's hashes before publishing. It names
tables it cannot carry and reports what it leaves behind, including relationships and every
index except the primary key. A table the exporter could not describe is named and prevents
publication. `--summary` prints counts and codes only. The command does not deploy to Fabric
or prove the rows as stored by SQL. No Tableau result changes.

## 2026-12-22: nested row labels, and the end of a table's scroll

With nested row headers under a visible column axis, values were drawn below their row label:
14 to 16 px on three captured public worksheets. They are now level; with two levels of column
headings, still 4 px off in test tables.
At the end of a scroll, where the last row was cut, rows are drawn closer, down to one line of
their text. On made-up rows, of 371 measured tables from 300 public workbooks, 97 cut the last
row before and 19 do now; one of those is a table of bordered marks, which is not yet drawn
closer. Elsewhere, a label whose values are below the edge is now out of view with them.

## 2026-12-22: offline Power BI assembly input

`rayfin-migrate power-bi app-input <path> --out <new-file>` writes format-16 assembly input
for supported shapes in enhanced PBIR reports with local model definitions. It translates
supported cards, clustered column and bar charts, and lines (a line with a series has no legend);
other visible containers get named placeholders. The inventory now blocks otherwise-ready queries
on a page if an unsupported filter visual carries a saved selection or its selection cannot be
ruled out, and follows saved sync groups. It also refuses a visual in a group whose own parent
is missing. No public sample is affected.
`--summary` prints counts, reason codes, and the outcome without names or query text; the assembly
input remains as sensitive as the report.

On the public samples on 2026-12-22, the producer emitted 76 pages with 377 zones:
20 drawn on 12 pages and 357 placeholders. A format that scales a number refuses the
visual (12); a saved format that is not applied is named on 15 of the 20 drawn visuals.
Every produced page is **produced, not compared with Power BI**. No query from these
apps has been run against a model, and no page has been compared with Power BI. The
closed list and its limits are in the
[Power BI source page](docs/sources/power-bi.md#current-offline-producer).

## 2026-12-22: empty pages type-check

Fixed: The assembler no longer imports `Zone` on a page with no zones. TypeScript rejects the
unused import. It was found in unfinished work on Power BI reports. Two of 300 public Tableau
workbooks have a page with no zones; both apps now type-check. Across those 300 inputs, only
the two empty page modules changed, each losing the unused import. All 2,039 pages with zones
and every other file stayed byte-identical. The app-input format stays at version 16.

## 2026-12-21: more interaction states behind an experiment

**No result changes unless you pass the new flag.** `migrate data` and `migrate plan` accept
`--experimental-partial-bound`, off by default. Where a worksheet needs more than 16 query
texts, it keeps the saved one and the 15 with the fewest changed selecting inputs instead of
the saved one alone; other states are still refused with `parameter:variants`. On 300 public
workbooks, 0 of 6,190 worksheets change with the flag off; with it on, 63 go from 63 to 1,008
served texts. None of the new texts has been compared with Tableau.

## 2026-12-21: pages without a layout plan

**Assembly inputs can carry a page without a layout plan.** A page supplies its kind and pixel
size in a `page` descriptor when it omits `plan`; the assembler refuses a page with both or
neither. Checks that need the absent page or worksheet plan say `noLayoutPlan`, not a pass;
any other reason, such as a failed render, an unsettled page, missing evidence or a failed
reference, comes first.
An unrecognized zone kind now draws an unsupported-content placeholder that names the kind.
In the `AppInput` schema, `plan` is no longer required on a page or a sheet, and a page may
carry `page` (`PageSpec`: `kind`, `size`). Six of the gate report schemas change. Five gain one
value, `noLayoutPlan`, in the not-evaluable reason, and nothing else: G3, G4a, G4b, live data
and module conformance. G4c's gains the same value in the not-evaluable reason and
`noLayoutPlan` in its tooltip line's reason, because G4c now writes a tooltip line for a
worksheet without a plan. The other report schemas, G1's, G5's, G6's and the run scorecard's
among them, do not change.

**Regenerate old assembly input.** The app input format moves from version 15 to 16. This
assembler accepts only version 16: regenerate an older `app-input.json` from the workbook
before assembling it again. A regenerated Tableau input differs from the old one only in its
version line.

Tableau continues to supply its plans. In the census of 300 public workbooks, 0 of 6,190
worksheets change, and every planner output and assembly input is the same byte for byte
apart from the format version. The checked-in Tableau example still regenerates byte for byte.
The census runs no gate. On the eight sample workbooks, the fixture comparison without Fabric
reports no change, and the run on Fabric keeps 136 of 136 gate verdicts; regenerating the eight
workbooks of the fleet leaves every verdict, score and fingerprint equal, and gives
`noLayoutPlan` 0 times. The fixture comparison's summary line is
`fixture gates: 8 samples compared, 0 worse, 0 better; checks gained 0, lost 0; 0 not compared`.

**What this does not cover.** No new source or zone kind is translated, and a placeholder
does not make the unsupported content pass validation.

## 2026-12-21: Power BI saved filters and slicer selections

**No Tableau result changes.** This work only affects the Power BI inventory.

The Power BI inventory reads supported saved report, page and visual filter conditions,
ordinary slicer selections and Top N filters. Unsupported conditions get `PBI0103`,
unknown members get `PBI0101`, and invalid values such as a Top N `Direction` other than
`1` or `2` get `PBI0201`. A decoding refusal still refuses the filter's scope.

- **Inventory JSON:** `filters[].predicate` now holds a condition tree tagged by `kind`
  (`in`, `not`, `and`, `or`, `comparison`, `between`, `contains`, `startsWith`, `topN`),
  instead of a field and list of values. A slicer visual can now have `selection` with
  `predicate` or `refusedBy`.
- **Field bindings:** Extends the field checks in "Power BI semantic models (TMDL)" to
  every decoded condition operand. For a condition that tests a different field from its
  slot, `PBI0401` is now reported at the operand; it was reported at
  `/filterConfig/filters/filter`. A condition testing its own slot field reports the code
  once at the slot. A decoded slicer selection with a field that cannot bind stays read.
  For a projection that cannot bind, the `PBI0401` pointer now includes its role and projection index.
- **Slicers:** Unread selections include relative-date selections and selections with
  `Annotations`. An unread or unbound selection now blocks otherwise-ready queries
  on its page and on pages that receive it through
  slicer sync, without replacing an earlier blocker. A refused slicer can block with its
  own code. An `advancedSlicerVisual` is refused, with `PBI0103` unless another member refuses
  it first, and its selection is not read. It blocks queries on its own page and synced pages
  only if it holds a saved selection or the reader could not tell whether it holds one. An
  unread visual of unknown type blocks its own page but does not sync.
- **Evidence:** On the public samples, measured on 2026-12-21, 94 of 96 saved filter
  conditions were read, including all 7 Top N filters. The reader decoded 35 of 44 ordinary
  slicer selections. Of 165 queries, 33 previously blocked queries are now ready and 17
  previously ready queries are now blocked with `PBI0103`. The ready count rose from 121 to 137.

## 2026-12-21: blank grand-total cells in the bindings check

A worksheet whose bindings check (G4a) failed only for blank grand-total cells that Tableau's
data places in view can pass when rerun, and a total's `rendered` count in the G4a report leaves
those cells out. A workbook's G4a result that failed only for such cells can then read passed or
not evaluable. G4a leaves a drawn total cell out of its match only when the total's query has
one measure, which G4a compares; the cell's value in it is null, not absent; every total cell
Tableau shows in view for that measure carries a number, or it shows none; the rows in view are
known and the total is not drawn below them; every field on the rows is discrete and every
discrete field on the rows and columns is named; and Tableau's data confirms both the cell's row
and its position on the discrete column fields the total is not taken across (the
[validation guide](docs/validation.md), under G4a, says which data confirms each). A blank where
Tableau shows a number still fails as missing; a number where Tableau shows none, and a blank on
a row or column Tableau does not show, still fail as extra. Drawing, worksheet plans and query
text are unchanged.

## 2026-12-21: Access reports more navigation panes it could not check

- A pane refused for an overlong name (`ACC0005`) says that modules without parts
  could not be checked. `access forms` repeats that notice in the app input.
- A pane with no `root/dataroot`, more than one `dataroot`, or elements under the
  first `dataroot` that the reader does not recognize gets one warning (`ACC0510`)
  that lists the reasons. `access forms` repeats it for any form.
- If diagnostic limits leave findings for possible module rows unlisted, `ACC0510`
  also gives their count. The app input carries the same warning.
- A row with an unknown or absent type gets the possible-module notice unless the
  package holds a same-named module part. A form or table does not count as a match.
- When a saved query has both a design and engine SQL, the design is checked first:
  a refusal gives the design's reason, and `ACC0608` names the design's clause (for
  example `criterion of` the query) where before it named only the query.
- This closes two of the limits named in the entry 'Access forms report unread VBA
  modules and where a call was refused' (2026-12-21): a pane part refused for an
  overlong name, and the aggregate past 100 notices that `access forms` did not
  repeat. Those two are removed from it. Its third limit, rows not under
  `root`/`dataroot`, is closed only in part: an element under `root` other than a
  `dataroot` without a namespace, such as a row directly under `root`, is still
  not read and gives no notice, so that entry keeps it.

## 2026-12-21: Access exporter follow-ups

- Rerunning the exporter on a database with no `AutoExec` macro and none of the
  startup properties it removes changes one line of `export.log`. That line now says
  that the exporter quits Access without saving and discards the private copy, leaving
  the original unchanged. Nothing else the exporter writes or returns changes.
- `-Proof CleanupPathExport` checks publication and cleanup through a full export with
  a trailing-dot `-Out`.
- The exporter guide records which startup cases opened a test form with code disabled
  on Access 16.0.20729.20100 (64-bit), and the corresponding export exit codes.

## 2026-12-21: Power BI selected paths on Windows

The Power BI inventory checks selected paths before opening them on Windows. A directory
junction in place of a selected file is now refused as an unsafe path (`PBI0006`) on every
route. Before, a part opened without an earlier check, such as `report.json`, reported an
unavailable part (`PBI0001`); parts checked first already got `PBI0006`. Ordinary files and
non-link reparse files are handled as before.

## 2026-12-21: Power BI model inventory and field-binding fixes

**No Tableau result changes.** This work only affects the Power BI inventory.

- **Field binding:** A measure field takes the refusal code of a refused report extension
  that decoded a measure with a matching name for the same table, even when the local model
  declares the measure; it previously got `PBI0401`. If the local model does not declare the
  measure, the field still takes the extension's refusal code. A hierarchy without levels is
  refused with `PBI0201`, which its dependent fields inherit.
- **Model refusals:** A path bound can refuse a local model without refusing its report.
  Parts skipped because the model root was refused inherit its code without repeating
  its diagnostic.
- **TMDL:** Nameless column, measure and table declarations and references get `PBI0201`.
  Unfenced expression bodies no longer determine structural indentation: until an indented
  structural line sets it, the reader assumes tabs, so a part whose first indented line is a
  space-indented unfenced body is refused with `PBI0302`, as is a malformed body that
  previously absorbed the following properties.
- **Evidence:** Public sample query and model counts are pinned per sample. Independent
  fixture expectations also check JSON and TMDL unit counts for individual parts.

See [what the model reader keeps](docs/sources/power-bi.md#semantic-models-tmdl).

## 2026-12-21: accent checks for unread collation names

**An unread collation name with an `S1` token now gets the accent check**
([#26](https://github.com/chcaru/rayfin-migrate/issues/26)).
Until now, a worksheet reading a text column with such a name could plan without that check
(a name with `A` only since the 2026-12-20 entry on relationship keys below, which stopped
skipping `A`).
It is now refused as [`collation:accentInsensitive`](docs/user/blockers.md#collation) offline
without counts, or when the staged copy has values that are not plain ASCII. In a run with
no count of those values, it is refused as `statistics:missing`. The census of 300 public
workbooks has no such name: 0 worksheets change. This closes the known limit that the
2026-12-21 entry on Tableau refusal wording below listed; it is removed from that entry.

**What this does not cover.**

- A name outside ICU's short form whose words say it ignores accents, such as a name
  ending `_AI`: 0 of the census's 39 names.
- Ignoring spaces and punctuation with an ICU alternate option such as `_AS` remains
  an open issue
  ([#26](https://github.com/chcaru/rayfin-migrate/issues/26)).
  0 census names carry an alternate option.

## 2026-12-21: Access forms report unread VBA modules and where a call was refused

**No Tableau result changes.** Rerunning `access inventory` or `access forms` on an Access
file can change its diagnostics and app input:

- **Unread modules:** `access forms` repeats in the app input each unread-module notice that
  `access inventory` lists, for any form it builds. Both report when the navigation pane is
  absent (new warning `ACC0509`), unreadable or too large to check for modules without parts.
  A pane part whose rows are not under `root`/`dataroot` is reported without that notice.
- **Refusals:** the `ACC0608` reason names the saved query or inline row source of the call,
  and the clause when it is known. A query with a linked input and a call is refused for the
  linked input. Engine SQL with an unclosed literal is refused as syntax the reader does not
  read; before, it passed the call check unexamined.
- **Messages:** the warning for an object the navigation pane names without a part no longer
  says Access does not save hidden objects. For a module it says only that the pane names it
  and the package holds no part for it; for other kinds it adds that a hidden query was
  observed to be left out this way.

See [what the forms reader keeps](docs/sources/access.md#forms-what-is-read).

## 2026-12-21: Access exports remove startup properties and refuse AutoExec

The exporter removes startup properties from the copy Access opens, records their
names in `startupRemoved`, and leaves the original and engine copy unchanged.
The package is saved from that copy, so it does not carry the removed properties.
A database with `AutoExec` now exits 2 before Access starts unless you pass
`-AllowAutoExec`. `-EngineOnly` never starts Access, so it exports such a database
without the switch. A database whose `AppIcon` names a missing file now exports;
before this, the exporter refused it at package save. Linked tables and pass-through
queries stay in the package; saving it can still reach them.
This does not change Tableau results.

## 2026-12-21: Power BI semantic models (TMDL)

**No Tableau result changes.** This work only affects the Power BI inventory.

- **Local models:** `rayfin-migrate power-bi inventory` reads the TMDL model linked by the report.
  The inventory includes tables, columns, measures, hierarchy visibility and levels,
  relationships, partition modes and model context headers, including cultures. Measure and
  calculated-column DAX stay as text. External models stay unavailable.
- **Field bindings:** Decoded visual fields, sorts and saved filters are checked against declared
  model and report-local fields. A field that cannot bind blocks its dependent query without
  discarding report layout. The reader does not run queries or generate an app.
- **Evidence:** `--summary` includes counts of model objects without names or expressions.
  The full inventory locates refusals, such as malformed TMDL and unresolved model references.

See [what the model reader keeps](docs/sources/power-bi.md#semantic-models-tmdl).

## 2026-12-21: Tableau refusal wording and documented limits

**Wording only.** A `REGEXP_` function on a data source that Tableau does not read from a
Hyper file is refused as before, and its message now says that Tableau documents ICU's
regular expressions for its extracts. Four passages of the 2026-12-20 entry on relationship
keys below are corrected in place: the join weight's refusal (the same three cases, no
longer stated as a widening), the collation names read before (`E` was skipped and any
language was read), a grand total's empty cell (Tableau's view draws it too), and the known
limit on a real dimension's format (its decimals depend on the values, and a mark's label
shows it too). No worksheet plans differently:
the census of 300 public workbooks is unchanged.

## 2026-12-20: relationship keys and lookups, condition filters, schema-enabled binding, and safer reruns

What can move when you rerun a workbook, and why. The census compares the same 300 public
workbooks before and after this merge. It is an offline measure of coverage, not a test of
the answers on live data.

**Regenerate old assembly input.** The app input format moves from version 14 to 15. This
assembler accepts only version 15: regenerate an older `app-input.json` from the workbook
before assembling it again. The version check applies to assembly input, not to a built app.

**The first data rerun does more work.** The staging, binding, statistics and derive programs
changed, so their old freshness keys no longer match. A run that copies workbook extracts stages
them again. A bound run describes the existing Delta tables again instead of staging extracts;
it does not copy those tables. The new statistics program recomputes statistics when allowed,
and when another version of the tool wrote them last; a plan from a staged copy whose
statistics were last written by another statistics program, or by a run of this version's
program that did not succeed, is refused, naming that program,
and a run that reaches derive rebuilds its model tables instead of reusing the old derive result.
An up-to-date result can still be reused on later runs.

**Staging refuses to overwrite a lakehouse table it cannot recognize as a copy for the same
staging id.** If it reports such a collision, run with a different `--staging-id` to leave the
existing table untouched.

**Bindings can read lakehouses with schemas.** Use `schema.table` to name the input schema,
or `table` to read from the lakehouse's default schema. Derived tables go in the default
schema. This support is for [bound runs](docs/user/binding.md#lakehouses-with-schemas), not
for staging extracts.

**More worksheets plan: 3,789 of 6,190 (3,725 before).** There are 64 gains in nine workbooks
and no losses. For 37 worksheets in eight workbooks the former sole blocker was
`multipleTables`; for 27 in one workbook it was `conditionFilter`. Workbooks with every
worksheet planned stay at 41, wholly migrated workbooks at 27, and complete apps at 53.
`cargo xtask census closure` now completes on this census: it uses the scorecard's rule
to count unfinished zones, so a wired Measure Names control no longer counts as unfinished.

**Offline, a condition that needs the staged copy's counts is assumed to hold, and a run
checks it.** Two rules refuse offline instead:
[`collation:accentInsensitive`](docs/user/blockers.md#collation) and
[`function:STR(real)`](docs/user/blockers.md#function). The census plans without a staged
copy, so a worksheet it counts as planned can be refused on a run. Planned again with this
merge's planner on the staged copies of 134 of the 135 public workbooks rerun against
Tableau, 70 worksheets whose relationship has a text key that only the counts can clear were
planned offline: 53 plan with the copies' counts, 11 are refused because the counts do not
show that matching the key exactly gives the workbook's match, and 6 were already refused by
another count rule (a relationship key that is not unique). These figures come from this
merge's planner before its statistics program last changed, since this merge refuses
statistics an earlier program wrote until a run computes them again; neither the rules that
decide these worksheets nor how the counts are made changed after.

- **Relationships on several equalities or a calculated key.** The planner builds a single
  integer model key from the parts. The calculation must be on the many side and produce a
  non-text part; the key on the one side must be unique. Statistics count each complete
  relationship key at both ends, rather than counting its parts separately.
  The derive step matches keys exactly, so a text key plans only where that gives the
  workbook's match: both ends `binary`, or a listed ICU language whose staged counts show the
  collation changes no match. Other text keys are refused for their collation
  (`multipleTables:keyCollation`; a worksheet that can be planned from more than one root can
  carry another root's construct, with the collation in its message). The
  [blockers reference](docs/user/blockers.md#multipleTables:keyCollation) lists the
  conditions. A join weight is refused as `multipleTables:joinUnmatched` when root or
  other-side rows miss the bridge, or bridge rows miss the root.
- **Collation names are read as ICU defines them**
  ([#26](https://github.com/chcaru/rayfin-migrate/issues/26)). Of a text column's ICU
  collation name, the planner accepts a language (`ROOT`, or two or three letters), a region
  (`R`), a variant (`V`), a strength (`S`) and a case level (`E`). It used to skip `E`, so a
  name at `S1` or `S2` with the case level on was read as ignoring case, and to read `K`,
  which ICU's short form uses for a keyword, as the case level. A name with `K` or any other
  option, or a language that is not `ROOT` or two or three letters, is now one the planner does
  not read. A relationship key on such a name is refused as `multipleTables:keyCollation`.
- **Lookups across relationships.** A row calculation can read an adjacent unique table
  without multiplying the root's rows; it returns null when a required match is missing.
  Root FIXED values can aggregate these guarded inputs, and adjacent FIXED values can be
  computed before the lookup. Across two many sides of a unique bridge, supported aggregates
  use grouped values and match counts to account for the join's row copies. Nested FIXED
  aggregates over lookup values that would use the wrong grain are refused by name.
- **Condition filters as row filters.** A condition tested on all members that depends only on
  its own field can be applied to each row. Conditions that read another field or an aggregate
  remain blocked; text and parameter conditions are experimental. A table calculation total can
  be refused as `tableCalcTotalTuple` when it removes only part of a multi-column filter and
  another active filter stays in place.
- **`STR` on more column types.** A real column can plan when statistics show its values fit
  within four decimal places and the supported digit range. A date column can plan in an `en_US`
  workbook or one that does not specify a locale. Other forms give more specific reasons for refusal.
- **Some functions are refused on a data source Tableau does not read from a Hyper file**
  (no enabled Hyper extract and no connection to a Hyper file), by name (the `function:`
  members ending in `live)`). `STR` of a date or a real, `INT` of text and `DATEPARSE` follow
  Hyper's results, observed on data sources read from a Hyper file. `FLOAT` of text, the month
  or weekday name of `DATENAME` and `PERCENTILE` assume Hyper's results, and the four
  `REGEXP_` functions assume ICU's regular expressions, which Tableau documents for its
  extracts; none of these seven was observed on any data source. A staged source is copied
  from its Hyper file, and one without a Hyper file is refused as `unstagedSource` before any
  calculation is planned, so these checks change bound runs only.
- **A hand-off states no join it cannot state whole.** A blocked worksheet's hand-off leaves
  out a relationship whose ends have different numbers of key parts, or none, or a key field
  the data source lacks, and names it after the worksheet's own blockers
  (`multipleTables:keyPartCounts`, `multipleTables:keyFieldUnknown`). It used to state part
  of the join, or nothing.
- **The JSON the tool writes changes shape.** In the `DataPlan` schema, a model table can
  carry `lookups` (new definitions `Lookup`, `LookupKey`, `GroupedLookup` and
  `GroupedLookupKey`), a column can be defined as `computedKey`, a scalar function can be
  `strPlaces`, a hand-off join can carry `further` equalities (`FinishingEquality`), and a
  condition filter can carry `tested`. One change is not additive: a hand-off key's `field`
  (`FinishingKey`) is now optional, absent when the key part is a calculation of its table's
  fields. A worksheet's `blockers` stay sorted except those its hand-off adds, which come
  last. The `SemanticModel` schema gains a filter's `condition` and `tested`, and the
  `Workbook` schema a relationship's `settings` (`RelationshipSetting`). One description line
  of the `G4bReport` schema changes. The `AppInput` schema changes with version 15 (above).
- **Stable names for derived columns.** The planner reserves names already assigned by planned
  worksheets before it assigns names to late derived columns.
- **Repeated parameter actions.** Two actions that set the same parameter the same way from the
  same marks are wired once. The wired action stands for its twin rather than leaving it out.
- **Fused queries require matching runtime guards.** A worksheet cannot inherit a different
  runtime check just because it shares a query with another worksheet.
- **Legends survive a layout refusal.** A sheet refused only for its layout keeps the scales
  its dashboard legends need, even though the sheet is still a placeholder.
- **Numeric row headers in G4a.** For data-source order, the rows-in-view check orders numeric
  members by value in the requested direction, not by which members occur first.
- **Totals in scrolling tables.** The kit draws column totals only for row-member combinations
  in view. A total taken across a row-shelf field still appears only in the last window.
  On live data, the totals check can still fail, as before this merge, for a row whose values
  are all empty: the app draws an empty total for that row, as Tableau's view does, but the
  reference read from Tableau's capture lists no empty cell, so it has no total for that row.
- **Aliased header order is documented.** In data-source order, raw text from the older Excel
  connector follows the aliases; calculated fields and newer connectors keep the members' order.

**Known limits in this merge.**
- **Text is compared exactly** ([#28](https://github.com/chcaru/rayfin-migrate/issues/28)).
  The plan compares text exactly in a calculation's `=` and `<>`, in the string functions
  that search text, and in a group's or a set's members. Under a declared English `_S2`
  collation without a case level, on an extract, Tableau was observed to put a row in a group
  whose member differs from the row's value only in case; the app lists such a row under its
  own spelling instead, or under the group's "Other" when it has one. How Tableau compares
  text in the other cases was not observed. The value gate fails a worksheet whose saved
  state shows such a row; a difference that only a selection, a control change or a
  parameter change shows can reach an app unseen when no captured scenario makes that
  change.
- **A worksheet blocked for another reason is not checked against the key conditions for
  planning across relationships.** Rule R2 checks them, the key's collation among them, only
  for a worksheet with no other blocker. Such a worksheet's message can say it "is planned
  across model relationships (rule R2) once its other blockers are supported", and its
  hand-off can name the join without saying that those conditions were not checked.
- **A real dimension's whole values show decimals in a tooltip.** A real number field used as
  a discrete dimension with no number format, such as a year stored as a real, shows its whole
  values in a tooltip in a measure's automatic format: digit grouping, and decimals set by its
  values in the view, as "2,020.00" for 2020 among the years 2000 to 2020, where Tableau was
  observed to show "2020". A mark's label uses the same format. This predates this merge;
  worksheets this merge plans can show it.

## 2026-12-20: Access databases, read-only forms

**No result changes for someone who reruns a workbook.** An app generated from a workbook
ships the new kit, but its pages, queries and app input are byte-identical to before.

**The kit probe moves from 18 to 19 in every app built with the kit, workbook apps included.**
Version 19 adds an optional `forms` snapshot entry and a driver for opening forms and moving
records. Chart snapshot data and evidence are unchanged. A reader that accepts only version 18
must accept 19. `access form-gates` requires version 19 and the forms driver. Regenerate an app
with an older probe before running the check.

- **Inventory:** The reader keeps saved select designs, named embedded macro arguments,
  and shared pictures. It still takes the query's SQL from the engine.
- **Forms:** `access forms` combines a template and recorded engine metadata into a
  versioned app input. The renderer supports single, continuous, and datasheet views,
  with bound controls, subforms, and supported navigation. It does not save edits.
  The reader refuses declared parameters, connections, subqueries in saved query designs,
  linked tables, other databases, runtime references that cannot become a page filter,
  names it cannot prove, syntax it does not read, saved-query chains deeper than 32 or
  circular, and calls to the database's own VBA functions, domain functions,
  or `Eval` in record and row sources (`ACC0608`). `access inventory` reports unread
  VBA modules, and `access forms` does not repeat that notice; the VBA check does not
  cover functions declared only in those modules.
  An unresolved plain `ControlSource` field warns with `ACC0609`; a skipped engine
  metadata entry warns with `ACC0610`.
- **Evidence:** `access form-gates` compares a fixture app's text, bindings, rows, and
  geometry with an independent Access reference. Supplied window dimensions are run
  conditions, not comparisons. Use `--summary` to share counts and reason codes without
  source values. Pass / fail / not judged on the invented fixture: G2 249 / 0 / 19,
  G4a 1,585 / 4 / 20, G4b 296 / 0 / 21. On Northwind Starter: G2 311 / 0 / 103,
  G4a 1,642 / 0 / 87, G4b 309 / 0 / 10. The four invented `StageHint.enabled`
  differences are known: Access disables the control on `OnCurrent`; the app does not run
  that action. The inventory check produced 9 inputs from 11 invented forms and 13 from
  30 Northwind forms, with no `ACC0608` refusals in either case.

See [what the forms reader keeps](docs/sources/access.md#forms-what-is-read).

## 2026-12-20: Power BI report inventory

`rayfin-migrate power-bi inventory <path>` reads an enhanced PBIR report offline from a local project.
It prints the full inventory as JSON; `--summary` prints only counts and diagnostic codes.

## 2026-12-20: Access databases, the forms' assembly input; the kit's exact numbers and Access's formats

**No result changes for someone who reruns a workbook.** These are the foundations for drawing
an Access database's forms as app pages; nothing reads them yet.
- **The kit gains three exports:** `ExactNumber`, a decimal that only parses and prints, so it
  cannot be used in arithmetic by accident; `RegionalSettings`; and `accessFormat`, Access's
  `Format` property for numbers, dates and Yes/No under the regional settings given (text
  passes through unformatted), matched against 930 of Access 16.0's own readings. Tableau's
  format ids are unchanged. An app generated from a workbook ships the new kit, but its pages,
  queries and app input are byte-identical to before.
- **The forms diagnostic codes `ACC0601` to `ACC0607`** are declared and described in
  [docs/sources/access.md](docs/sources/access.md#forms-diagnostics). No command reports them
  yet.
- **`rfm_ir::data_app::DataAppInput`**, the forms' assembly input, has its own version and
  schema snapshot. No command writes it yet.

## 2026-12-19: grand totals, layer copies, panes at their own grain, header padding, Measure Names controls, selection rules, actions counted by worksheet, map layers, pinned captures

What can move when you rerun a workbook, and why. The checks were run on the tree as merged. A
census of 300 public workbooks before and after, a rerun of 135 captured public workbooks
against Tableau, and the eight samples end to end were run on its last commit before the Access
database changes, which have entries of their own, were joined. Where a change was run against
Tableau on live data, the bullet gives the result.

**More worksheets convert: 3,725 of 6,190 (3,355 before): 373 gained in 80 workbooks, 3 lost
in 2.** The gains by former blocker follow; a worksheet with more than one former blocker counts
under each. Of the 3 lost, two are bars now refused by `tableCalcSort`: their sort, saved in the
older form, is read now, and it orders the table calculation's addressing alphabetically, which
is not planned yet. These are the two bars whose queries the service rejected (known limits of
2026-12-18). The third is the dual axis that repeats a table calculation, refused as
`layerCopies` (a known wrong result, below). Workbooks with every worksheet planned rise from 35
to 41 (6 gained, none lost). Workbooks wholly migrated as planned, where every worksheet a viewer
can reach plans and the app is complete, rise from 19 to 27. Complete apps, where every sheet on
every dashboard is drawn with no placeholder and no named omission even if a worksheet's query
does not plan, go from 49 to 53.

**Why complete apps rise by only 4.** Part-way through this change the count reached 63. Ten
apps then stopped counting as complete, because what they leave out is now named. Six have
actions that did nothing before: the actions' targets or sources have no planned query. In a
browser, a click on one of them redrew only the chart clicked. Four drew a treemap, word clouds
or packed bubbles as one pile of marks at the pane's centre, and are now placeholders with a
reason (`layout`, below). Seen in a browser beside Tableau's views before the refusal, none
looked right: a treemap was an empty pane with its labels printed over each other, each word
cloud one unreadable blot, packed bubbles one dot about 10 px across, and packed bubbles on a
grid the same dot in every cell, so every cell looked alike.

**Placeholders in the census apps** (workbooks, and worksheets or zones, that carry each kind):

| Placeholder | Before | Now |
|---|---:|---:|
| `actions` | 136 / 992 | 176 / 1,258 |
| `channel` | 95 / 214 | 10 / 15 |
| `filterControl` | 99 / 430 | 93 / 407 |
| `filterControlDomain` | 38 / 193 | 36 / 190 |
| `legend` | 75 / 249 | 71 / 228 |
| `mark` | 68 / 157 | 58 / 134 |
| `measureValues` | 69 / 250 | 52 / 169 |
| `referenceLine` | 36 / 79 | 15 / 34 |
| `sheet` | 95 / 224 | 88 / 203 |
| `totals` | 29 / 125 | 29 / 103 |
| `scheme` | 1 / 2 | 1 / 1 |
| `layout` | none | 25 / 54 |

`dashboardObject` (66 / 301), `parameterControl` (8 / 22), `image` (5 / 22) and `shelves`
(3 / 4) are unchanged. `actions` now counts worksheets with an action left out, and names more
(dashboard actions, below). `channel` falls because generated coordinates are now typed as
numbers (maps, below). `layout` is new (refused at plan, below). 26 legends fall to it (known
limits).

**Census counts are an upper bound where a blocker depends on the data.** A census plans offline,
with no statistics of the data. A check that needs them, such as `caseVariants` (text that
differs only in case), runs only when you run with data. A worksheet the census counts as
planned can still be blocked in your run.

- **Layers that list their marks more than once** (`layerCopies`, 190 worksheets in
  49 workbooks). Layers at one grain are listed once in each arrangement the captures
  establish. Layers that repeat an axis across grains are merged in one result. Run live on
  33 captured workbooks, 147 newly planned worksheets: 124 pass the values gate, 20 fail it,
  1 is refused at run for tied sort values, as intended, and 2 are not evaluable (held at run
  for text values that differ only in case, which only the staged copy shows). Of the 20, 18
  are a gap in the gate on two copies of one workbook (known limits) and 2 lacked padded rows
  that the header padding below now adds. Every one of the 135 worksheets with a deliberate
  violation fails under it.
- **A FIXED value read inside another level-of-detail body** (`nestedLod`, 64 worksheets in
  15 workbooks). Rule L10 keeps the inner FIXED value at its own grain, so the outer body
  aggregates the rows' own values. Run live, 10 newly planned worksheets in 6 workbooks pass;
  under the deliberate violation 9 of them, in 5 workbooks, fail. An aggregate that depends on
  the number of rows, over values that read only FIXED values, is refused as
  `fixedGrainAggregate`.
- **An aggregate in a FIXED body over nested FIXED values** (rule L6w). It is taken once per
  combination, as Tableau takes it. Five worksheets in three census workbooks plan with it and
  pass the values gate in all nine captured runs (one worksheet in five filter states, four in
  the saved state); under the deliberate violation 7 of the 9 fail. Four of the five are among
  the `nestedLod` gains above; the fifth planned before and is a known wrong result (below).
- **Table calculations under a view sort, and over a domain Tableau completes**
  (`domainCompletion`, 37 worksheets in 13 workbooks; `tableCalcSort`, 19 in 5;
  `tableCalcTextOrder:calculation`, 5 in 1). The addressing follows the view's supported sorts.
  A table calculation that depends on positions, over dimensions whose domain Tableau
  completes, now plans, with a check in the query (below). Five rank worksheets pass in all
  10 captured states. Over panes at different grains it still blocks as `domainCompletion`.
- **Measure Values on one layer of several** (`measureValues`, 28 worksheets in 6 workbooks).
  Measure Values drawn on one layer, beside other layers at a shared grain, now plans.
  `measureNames` was among the blockers of 30 newly planned worksheets in 7 workbooks.
- **Panes at their own grain** (`paneGrains`, 23 worksheets in 12 workbooks). On a shelf that
  concatenates two fields (`a + b`), each pane leaves out the dimensions of the axes it does not
  draw, as Tableau does, and the other panes' rows carry a blank for them. A computed dimension
  that reads no column of the model is admitted over panes at different grains. Proven live on
  two worksheets that each show one of two concatenated axes per dashboard state: both pass in
  UTC and in Los Angeles time; the deliberate violation fails both with no row matched.
  A sort measure that only some panes draw is left blank on the other panes' rows only where
  each pane reads a column the other does not; otherwise the view blocks as `paneGrains`. Where
  a finer pane adds a dimension the concatenation leaves out, the sort stays refused. Measure
  Names or Measure Values over such a concatenation still blocks.
- **A top-N filter ranked by a measure that reads a parameter** (`topNFilter:by`, 10 worksheets
  in 8 workbooks). The ranking reads the parameter at the state's value, as Tableau ranks.
- **Smaller gains.** `PREVIOUS_VALUE` in its running form, for a number with a non-null
  increment (1 worksheet). An `EXCLUDE` value inside an aggregate, by rule L-X (1 worksheet):
  `AVG`, `MIN`, `MAX` or `ATTR` of `EXCLUDE` values, literals and parameters, and `SUM` or `AVG`
  of a product or quotient with one. `SUM` of an `EXCLUDE` expression alone stays refused.

**Refused at plan, where a result was wrong or not established.**
- **A dual axis that repeats a table calculation** (`layerCopies`). In one captured view
  Tableau lists each of 271 marks once per layer (542 rows); in another view of the same
  arrangement over an aggregate it lists each mark once. Which decides is not established, so
  the table calculation case blocks; the aggregate case plans as before.
- **A layer named by a member of Measure Values, drawn alike** (`measureValuesMemberNamed`).
  Tableau merged such a layer's rows onto the member's in one captured line, and kept them
  apart in four other captured worksheets whose layers are drawn unlike. The alike arrangement
  blocks; the others plan.
- **A position calculation over a domain that a constant dimension hid** (`domainCompletion`).
  Five worksheets the new sort rules would have planned stay refused: they passed live only
  because their data holds every combination.
- **A default sort set on another version of the field** (`tableCalcSort`). Along a table
  calculation's addressing, a date part whose plain field has a default sort, in a view that
  sets no sort, is refused rather than ordered in natural order.
- **A manual sort in the older form along a table calculation's addressing** blocks as a manual
  sort does. A descending data source order there blocks as `tableCalcSort`.
- **A treemap, packed bubbles or a word cloud** (`layout`). The app drew every mark at the
  pane's centre. The sheet is now a placeholder and counts as not ready; its query still runs
  and the values gate still judges it. In the census this holds back 54 worksheets in
  25 workbooks. In the rerun below, 24 such worksheets count as not ready: 20 were right before,
  and the values gate still passes those 20. A heat map keeps its drawing; a map is not affected.
- **A refused `PERCENTILE` is named `PERCENTILE`**, not `MEDIAN`, in the level-of-detail
  refusals of rules L9 and L10.

**Held at run, where the data decides.** A worksheet held at run is counted as blocked at run,
never as right or wrong. On live data its sheet shows a query error and does not give the
guard's reason; showing the reason there is planned. On `drill`'s dashboard the newly planned
worksheet is held at run and shows such an error, where a worksheet that does not plan now
says "This view is not migrated yet" (below).
- **`domainCompletionNeeded`**: the query checks that its result already holds every
  combination of the completed dimensions' members. Where it does not, Tableau would add empty
  marks that shift the positions, so the query refuses.
- **`areaPaddingNeeded`**: a line or area over a discrete header that the query does not pad
  (another marks card, measures on both shelves or neither, or a calculation the padding is
  not planned beside) is checked to be dense along the header. In the census, 4 worksheets
  carry this check and 9 are padded (next section).

**Results known to be wrong in the previous merge.** The entry of 2026-12-18 listed five wrong
results in three workbooks and one sample worksheet predicted wrong. Three more were found
since. In all, 9 worksheets in 6 workbooks:
- **A nested FIXED value compared with its own inner value** (1 worksheet): fixed. The query
  reads the layer's column instead of summing again. On the deployed model 13 of
  49 partitions had lost their member. Live, all 10 groups pass; the deliberate violation
  matches 6 of 10.
- **A dual axis repeating a rank** (1 worksheet, same workbook): refused by name (above). In the
  rerun below, of that workbook's other ready worksheets, 66 are right, 7 are held at run, and
  1, newly planned, is a dual axis listed once where Tableau lists it once per layer (known
  limits).
- **Two continuous dates side by side, each with its own marks card** (2 worksheets): planned
  with each pane at its own grain, and proven live (above).
- **A class from percentile thresholds over a FIXED quotient** (1 worksheet): refused by rule
  L10, then planned by rule L6w, which takes the percentile once per combination. Live, it
  passes in five filter states; under the deliberate violation 3 of the 5 fail.
- **A date part beside a measure on one shelf, in a sample** (1 worksheet): planned with each
  pane at its own grain. Not judged: its views are published only inside a story.
- **A line and an area over one discrete header, split by a colour** (2 worksheets, found since
  2026-12-18): fixed. Tableau lists every pairing of a header member with a colour member, data
  or not (62 and 200 rows, against the app's 57 and 186). The query now pads along the inner
  header. Live, 4 of 4 padded worksheets pass, these two among them; the unpadded violation
  fails all 4.
- **A line over two discrete headers with a colour and a detail** (1 worksheet, found since):
  predicted wrong from its capture, which lists 312 rows, 36 of them with no value; the query
  listed 276. Its query now checks that the data is dense along the header
  (`areaPaddingNeeded`), and those 36 empty rows say it is not, so in its saved state it is
  refused at run. No run against Tableau has included it yet.

**Grand totals and reference lines.**
- **Grand totals are drawn.** A sheet with grand totals drew none and carried a `totals`
  omission. It now sends its totals' queries with its own and draws their rows after the
  chart's, labelled as Tableau labels them, with tooltips. In the census, 31 worksheets in
  7 workbooks send queries for 33 totals. The omission is lifted on 25 of them; 6 keep it for a
  part not drawn (subtotals on 4, a grand total column on 2). A row total on a nested row shelf
  draws one row. Totals left out for other reasons stay left out by name.
- **How totals are judged.** G4a compares each total with Tableau's total cells, row for row,
  within half a unit of the last digit shown. Only evidence taken with
  `oracle evidence --total-cells` holds those cells; older evidence judges no total. A table
  that draws part of its rows is judged on the rows in view. In fixture mode a total's query is
  answered with Tableau's cells, so the check proves count, place and the number shown, not the
  model's own value. On the 4 captured workbooks: 28 checks, 23 judged, 20 right. 3 fail where
  Tableau's totals are right in value: the gate read the rows in the order of Tableau's summary
  data, where quarters run descending though both Tableau and the app draw them ascending, and
  the app drew one or two totals of rows out of view. Both are fixed in the next merge. 5 are
  not judged: 2 row totals sit below a last row out of view, in Tableau and in the app; on 2 the
  evidence holds no mark text; and 1 total cell reads `#####` in Tableau. 3 workbooks with
  5 totals on 3 sheets have no capture. Run live, so that the model computes its own totals,
  the same 28 checks on the same 4 workbooks give the same verdicts, worksheet by worksheet:
  23 judged, 20 right, the same 3 failing and 5 not judged. Every judged total the model
  computes has Tableau's value.
- **Reference lines at a parameter.** A line at a number or date parameter (or its average,
  least, greatest or median) is drawn at the parameter's value. A sum of a parameter, and a
  string or boolean parameter, still block. The gate judges such a line at the saved value and
  compares a date as an instant: on the captured workbooks, 21 positions in 7 workbooks and the
  values of 8 date references move from fail to pass, and none moves to fail. A parameter that
  opens on a field's value, or whose saved value is outside its domain, is not judged at its
  saved value. A line at a median is drawn, the mean of the two middle values for an even
  count. A line on the axis a dual axis shares is drawn once per pane, not once per measure.

**What changes on screen.**
- **Sheets that were placeholders are drawn**: Measure Names on Size and Measure Values on
  Detail or Size (17 worksheets in 10 workbooks); Measure Values as a line with Measure Names
  on Path (with Measure Names also on Colour it still blocks); polygons not on a map. A polygon
  is never offset by the marks before it, and a size on it is reported, not dropped silently;
  a path on a polygon still blocks. In the census 14 sheets of 6 workbooks with nothing on a
  shelf are now drawn, as Tableau draws them, with no mark.
- **A pie on a shelf of discrete headers is drawn in each cell** at the cell's size (34 worksheets
  in 17 workbooks). It was drawn across every cell, so the wedges covered each other.
- **A measure on Detail splits no mark.** A line whose measure on Detail varied was drawn as
  one-point paths, with no line.
- **Nested headers draw only the pairs the data holds**, except a line or area and a chart
  with an independent axis on the other shelf. Row field labels sit above their band; nested
  column labels are joined by " / " in a 20 px strip.
- **Header widths and row heights.** A row header band takes the width the worksheet stores
  (374 captured zones); with none, 80 px, widening for long labels up to 160. A scrolling table
  keeps the workbook's row height.
- **Sorts in the older form are read**: 186 sorts in 64 workbooks, 120 on a drawn header in 49.
  An unknown sort class is reported (`TWB0101`). A data source order keeps its direction
  (33 descending on drawn headers).
- **Ties follow where the sort was set.** Of 16 captured headers with a tie, 11 sorted from the
  toolbar order equal values descending by member; 5 sorted in the dialog order them ascending,
  ignoring accents.
- **Other header orders.** A manual order places the members it does not list where the
  workbook says (10 lists in the census). A header sorted by its own value is in natural order,
  in its direction. A header sorted by an aggregate the rows do not give gets that value per
  member; where it cannot, the plan says why (`PLN0507`). Aliased text read through the older
  Excel connector is ordered by its aliases (13 worksheets in 6 workbooks).
- **A whole number member of a real field**, which Tableau writes with a decimal point, now
  matches its alias, filter or highlight (4 worksheets in 3 workbooks alias one; 53 in
  9 name one in a filter or highlight).
- **Fit and size.** A dashboard's per-sheet fit saved in the older zone form is read: 28 sheets
  in 16 workbooks stop scrolling. Circles of one size beside a discrete axis, outside a
  scatter, take a share of their band (93 layers in 83 worksheets of 42 workbooks). A sheet
  with no axis and a continuous field on Size is drawn as squares.
- **Labels.** Marks are labelled by the workbook's marks-to-label mode (line ends, a range);
  modes the plan cannot reproduce label every mark and are reported (`VIS0703`). A range over a
  grid with no measure on an axis takes the measure on Label (2 worksheets in 2 workbooks). An
  automatic percent axis is labelled in percent (at most 81 worksheets in 23 workbooks).
- **Legends and colours.** A categorical legend's swatches take the marks' opacity
  (111 worksheets in 48 workbooks). A continuous legend's ends take the automatic number format.
  A legend over several colour fields names its first field. A legend zone on a worksheet with
  no colour field draws nothing. A colour stored under a key that differs only by case is used.
- **Titles** take the workbook's and the theme's size, weight, font and colour.
- **A date axis with the author's tick spacing** no longer stops the chart from drawing.
- **A worksheet whose query is not written sends no request.** Its sheet says "This view is not
  migrated yet". Before, 236 of 300 apps (2,173 worksheets) sent a request that could only
  fail. On live data G4a and G4b report such a sheet as not evaluable, `notPlanned`.

**Dashboard actions and filters.**
- **Selections follow Tableau's rules across a dashboard.** A selection clears the other
  sources of the same filter action, and releases another action's filter on a target where
  the two share a field. An action on all fields whose sources show different fields sets one
  filter per shape (rule A6). 21 such actions in 7 workbooks stay unserved (`sourcesDiffer`):
  20 have a target that saved no filter for a source's shape, and 1 has a source that shows no
  field the action filters on. A click on a chart that holds no selection does nothing. A
  highlight from another source of the same action replaces the earlier one, and a source that
  is also a target stays lit. An action on all fields filters a target on the date part its
  source shows (rule A5).
- **An action's exclude list keeps names** with a space at either end, a comma or a
  backslash.
- **Actions left out are counted by worksheet, and more are named.** The census's `actions`
  placeholder count is the number of worksheets that carry at least one action left out, not
  the number of actions: 1,258 worksheets in 176 workbooks (992 in 136 before). The census apps
  wire 773 actions (664 before). An action left out has an `ASM0406` reason. Against the
  earlier census, 173 worksheets no longer carry an action left out and 439 newly carry one.
  What moved:
  - **239 worksheets carry actions that did nothing before and were counted as working.** They
    are now named: `filterTargetUnplanned` (143 worksheets: no target has a planned query),
    `filterSourceUnplanned` (75: the source has no planned query) and `parameterUnread` (21:
    nothing drawn reads the parameter). They lie in 77 workbooks, 30 of which had no action
    left out before.
  - **151 worksheets in 82 workbooks have an action whose source is a placeholder**, now named
    `sourceNotDrawn`. Where a click source cannot be drawn, the dashboard shows a labelled box in
    its place that names what is missing and lists the actions left out. There is nothing to
    click, so the action never runs and the sheets it would filter stay unfiltered.
  - **4 worksheets in 4 workbooks lose a click source** that is now refused for layout (10
    actions in 9 workbooks are no longer wired). Those charts drew every mark on one point, so a
    click could only select the top mark and set the same filter wherever the user clicked. They
    lose that click and the wrong filter it set.
  - **17 actions in 13 workbooks are newly wired**, because their source or target now plans.
    17 worksheets in 10 workbooks lose their action left out. 10 worksheets in 4 workbooks,
    targets of those actions, gain one where the action cannot be served there
    (`unservedAction`).
  - **185 worksheets in 34 workbooks no longer carry an action left out.** 108 had a highlight
    with no drawn target: a highlight's own source is now one of its targets. 64 had an action
    on a date part or a truncation, now served by rule A5. 11 had a highlight left out because
    its source had no planned query. 2 had other reasons. 18 of the 185 carry an action left out
    again at this merge, for a reason named above or below. 34 other worksheets gain one.
  - `parameterDuplicate` names a parameter action kept once beside a twin that sets the same
    parameter from the same marks. It counts as left out though the app does what Tableau's two
    actions do (known limits). `filterTargetNotDrawn` names a recorded action that no drawn
    sheet reads; the census has none. An action that runs from the tooltip menu is named
    `activationMenu` (9 actions in 7 workbooks, 22 omissions).
- **Measure Names controls are wired.** A filter control on Measure Names now changes the
  measures the worksheet queries and draws. 14 drawings are wired; 10 worksheets change their
  own query text. A state that ticks no measure shows nothing and sends no request. The
  control lists its measures by code point, as 47 more captured lists show; only a label with
  a character beyond U+FFFF is refused for its order. A data source with no logical tables
  lists its count member, as every one of 18 captured lists does. A control the planner
  cannot serve in every state stays unwired and is named `domainMember:<reason>` (`driven`,
  `layout`, `shared`, `bound`, `arm`, `order`, `unlistedOrder`, `labelCollation`,
  `textSource`, `objectModel`). Its worksheet is not blocked.
- **Filter controls.** Member ranges are drop-downs or check lists as the workbook says. Lists
  and sliders show search where the workbook does. A control over a date part writes its members
  as the headers do. A default title names the aggregation. A multi-select list on (All) ticks
  every member, so one can be unticked directly. A drawn control that is not wired says why
  (`ASM0408`, with a reason by key, such as `noFilter`, `sheetUnplanned`, `controlNotMatched`
  or `stage:<stage>`).

**Data.**
- **Shared subexpressions are written once.** A measure body binds a subexpression read more
  than once as a variable, only where it cannot raise an error. 898 query texts change, in
  640 worksheet queries of 79 workbooks; no plan changes. The largest query falls from
  1,278,197 to 29,509 bytes; queries over 100 KB fall from 18 to 8.
- **A fiscal year set on one field** makes only that field's year, quarter and week parts
  undecided, not every date in the data source (5 worksheets in 2 workbooks change blockers
  only; not judged).
- **A just-created model that cannot read its tables yet** (`0xC14700DF`) is recreated, up to
  3 times, before waiting.
- **Staged tables are confirmed by their Delta log** (G0), not by the catalog listing, which
  lagged by minutes (observed). A copy refused by G0 names the missing table.
- **Query pacing per endpoint.** The tool keeps its own window for each endpoint, 110 a minute by
  default (`RFM_EXECUTE_QUERIES_PER_MINUTE`, `RFM_EXECUTE_DAX_QUERIES_PER_MINUTE`), under the
  documented limit of 120 a minute per user
  ([Execute Queries](https://learn.microsoft.com/en-us/rest/api/power-bi/datasets/execute-queries),
  [Execute Dax Queries](https://learn.microsoft.com/en-us/rest/api/power-bi/datasets/execute-dax-queries)).
  A run can be given a share of each window with `RFM_QUOTA_LANE`, a name for this machine's
  share. Without it, a rate is a ceiling on all of the identity's sends, as before.
- **A request the combiner refuses in the saved state** is split, one per worksheet.

**Runs, captures and reports.**
- **A stale clock is judged, not held.** A worksheet that reads the clock is also planned one
  day earlier, since Tableau can serve a view computed then. A pass at the capture's time is a
  pass. A fail whose plan differs a day earlier is run again at that reading: a pass there is a
  pass, named `clockMatchedEarlier`; where it cannot be run it is not evaluable, `clockStale`.
  Captures load each view with `:refresh=yes` (`--no-refresh` turns it off).
- **A live page that did not settle is read again, never judged.** The wait counts from the
  last progress: 30 s, or 150 s while the endpoint answers, at most 300 s. The run records the
  CPU load.
- **The live-data check judges rows by the values gate's rules.** Where the values gate holds
  a worksheet unjudged for a reason in Tableau's data, the check says `referenceUndecided`.
  Visits that differ only by floating-point noise are the same data (5 worksheets in
  2 workbooks were not evaluable).
- **Labels and legends are judged as Tableau draws them.** A label shown with an empty
  template is judged as no label, on both sides (15 layers in 6 workbooks). Legend entries
  with neither label nor colour are not compared.
- **G3 judges each chart's highlighted marks.** A sheet with no planned query is not
  evaluable for highlights. A zone Tableau drew on its server is reported as not read. A
  highlight keyed by a date no longer fails with extra marks. Highlighted marks with no value
  on a continuous axis, which Tableau keys but does not draw, are counted apart. A capture
  reads first the sheet a scenario ends on, so highlights shown as text decode in its state.
- **G4c compares header order** with Tableau's (`memberOrder`) where the evidence records it.
  A scrolling table's row headers are compared with Tableau's first rows, level by level.
- **G4a counts a reference line** drawn in pieces across nested cells as one line.
- **Hovers.** A hover on a mark the app does not draw is unpaired, not a difference. A hover
  silent on both sides agrees only where the plan expects no tooltip. A tooltip line names a
  page that did not settle.
- **Captures.** Each selection step records its marks; the replay does not read them yet.
  A worksheet whose sheet shows Tableau's error is a failed read (`viewError`), not an empty
  one. In fixture mode a header sorted by a measure takes its order value from Tableau's data
  where the data holds it for every member. A scenario can set a relative-date filter; a step
  in hours, minutes or seconds is refused by name.
  `ORC0009` names worksheets whose saved selections vary after a reload; `--read-deadline`
  (default 120 s) bounds a worksheet's data read. The render gate no longer warns on a size
  ordered by a discrete field; nothing drawn changes.
- **`run --carry-from DIR`** reuses an earlier fixture-only run's app and offline gates; a step
  not carried says why.
- **Census.** `census closure` ranks the causes that hold workbooks back from wholly migrated.
  `census changed --models` gives each workbook's model a content id, offline.

**For contributors.** The samples' captures and evidence are pinned by SHA-256 in
`corpus/captures.lock.toml`. A test, `fleet run` or `xtask corpus run` refuses a file that is
not the pinned one, and the refusal gives the file's hash and the pinned one. With captures of
your own, taken fresh, those tests fail. `RFM_CAPTURE_OVERRIDE=1` lets them go on and prints
`CAPTURE NOT PINNED` for each such file; the result is then not the project's.
`cargo xtask corpus pin` writes a new pin with its reason. Two pins move at this merge. The
`seattle` sample has a new capture that holds its filter controls' member lists: on the same
build, old capture against new, G3 goes from not evaluable to pass and 11 failing checks pass;
nothing else moves. All eight samples have a newer rendered view: no verdict moves, and 10
header-order checks (`memberOrder`) that had no evidence are now not evaluable.
`corpus/fixture-eight.toml` is the one manifest for the eight samples.
The design notes and code comments no longer name census workbooks or anything inside them:
480 places, almost all in `docs/spikes`, now give a shape and a count; 7 more in tests and
notes followed. Every count, explanation and construct name is unchanged.

**Checks.** On the merged tree, 3,027 Rust tests pass on Windows and 3,026 on Linux (three tests
are compiled on one system only); 0 fail and 49 are ignored. 945 tests pass in the TypeScript
packages. Lint, typecheck, build and the kit's surface check are clean.

**The eight samples.** The planner plans 106 of 116 sample worksheets (104 before). `hr` plans
35 and blocks 0 (34 and 1 before); on an earlier build the newly planned worksheet passed the
values gate on live data in 13 of 13 scenario runs across 3 captures. `drill` plans 17 and
blocks 6 (16 and 7 before); the newly planned worksheet is held at run (below). `twoeras` still
plans 7 of 8: its date part beside a measure is now planned pane by pane (wrong results, above).

The eight samples were run again with this merge, live and in fixture, against the captures
pinned at this merge (above), and compared with the previous merge's run of them. Of 106 ready
worksheets (104 before), 90 are right (72 before), 1 is wrong (1 before), 8 are not judged (8
before), 6 have tooltips not judged (23 before) and 1 is held at run (0 before). No worksheet
that was right is anything else. Of the 18 more that are right, 15 are on `drill`, whose live
pages did not draw in the previous merge's run, so their tooltips were not judged; 2 are on
`hr`, whose tooltips are now judged; and 1 is the previous wrong one, a tooltip on `crunch`. The
wrong one is the worksheet `hr` now plans: its values are right, and the app shows a tooltip on
marks where Tableau showed none. Whether the capture missed a tooltip that Tableau shows is not
established. The one held at run is the worksheet `drill` now plans: its table calculation runs
over a domain Tableau completes, the result lacks some combinations, and the query stops rather
than draw without them (`domainCompletionNeeded`; held at run, above).

The values gate passes on `hr` (not evaluable before) and is unchanged on the other seven.
`seattle` passes the interaction gate G3 in both modes (not evaluable before; its new capture,
above). In the drawing comparison (G4c), in each mode, 52 control and legend checks on `seattle`
and 8 chart checks on `kpi` that failed before no longer fail. `hr` now passes the layout gate
(G4b) live, where it failed. `drill`'s live layout gate and live data check, not evaluable
before, fail: on the stopped query and, for the layout, on three checks that fail in fixture
too. Its live pages, drawn for the first time, also add 17 failing checks to its drawing
comparison (guide colours, axes, text and mark geometry). On `crunch`, the live layout gate on
two dashboards and the drawing comparison on a third, which failed before, are not evaluable
now; the cause is not traced. `twoeras` compares no values, before or now: Tableau returns no
data for a worksheet shown only in a story, so its date part beside a measure is still not
judged.

**Rerun against Tableau.** The 135 captured public workbooks of the previous merge's rerun were
run again with this merge, live and in fixture, and each worksheet's verdict compared with that
rerun's. Of 4,317 worksheets, 2,583 are ready (2,344 before). 2,375 are right by values (2,202
before) and 20 are wrong (2 before): 18 on two copies of one workbook whose data lists a column
the view does not draw, which the values gate cannot map (known limits); 1 where Tableau's
published data is newer than the workbook file, a fault of the capture; and 1 dual axis that
Tableau lists once per layer and the app once, with every value equal (known limits). The
service refused 6 (5 before): 3 share one combined request that a guard on a fourth worksheet
stops (known limits), and 3 exceed the service's limit on the size of a result, 2 of them as
before. 117 were not judged (91 before): 55 are in no captured view, 31 are empty in Tableau in
the captured states, 28 are in states whose filters and selections the capture could not read in
time, and 3 for other reasons. 65 were held at run (44 before): 45 because the model can show
only one spelling of text that differs only in case, 11 because the result does not hold every
combination Tableau completes (`domainCompletionNeeded`), and 9 by another guard in the query.
1,204 were blocked at plan (1,453 before), and 530 planned but are drawn as a placeholder or not
drawn (520 before).

Against the previous rerun, 259 worksheets are better and 83 worse. Better: 202 that were
blocked at plan are right; 21 that were blocked at plan are held at run; 18 that were not ready
and 10 that were not judged are right; 6 that were blocked at plan or not ready are not judged
(5) or refused (1); and of the 2 wrong before, 1 is right and 1 is refused at plan (the first
two wrong results above). Worse: 24 are `layout` placeholders (above); 34 that were right are
not judged, on captures taken again (known limits); 20 are the wrong verdicts above, 19 of them
newly planned and 1, on a capture taken again, right before; 3 are the combined request; and 2
that the service refused are refused at plan (the two bars lost in the census, above).

Five worksheets of one workbook that draw a continuous field beside a constant measure on one
shelf now plan pane by pane; an earlier plan of their shape listed 6 rows against Tableau's 4.
In the rerun all five are right, and their drawn data passes in fixture and live; their tooltips
are not judged, as the evidence holds none. By workbook, the interaction gate G3 judges 25 live
(11 before): 21 pass and 4 fail; on 104 no captured scenario changes an input of the app, and 6
have no data plan; 12 of the 13 new passes are on captures taken again. Every live page settled
(1,051, and 183 for the totals); 3 fixture pages of one workbook did not, as before. Up to eight
runs went at once, so step times are times under that load,
and no speed figure (G5) comes from this run. The workbook of the line over two headers (wrong
results, above) is not in it.

**Behind `--experimental-maps`.** A saved view on a neighbouring copy of the world is moved onto
the one the app draws, and fills the surface with no fit margin. A layer is placed by its
geographic dimensions, not by an aggregated place. A symbol takes the worksheet's border, a
halo only where Tableau draws one, and Tableau's size slider; the fit's margin stays the same
whatever the slider. Without a capture, any mark with an unplaced place holds the map. A
deliberate violation that swaps the coordinates tests the geographic rule.

Also behind the switch, `MAKEPOINT` of two numbers or two numeric literals is now planned, as a
map's generated latitude and longitude; before, it was only drawn from rows supplied. A point on
Detail places a layer's marks. US counties and metropolitan areas join the place lists shipped
with the tool (open data, with the licence beside it). The kit draws text and path layers beside
points and symbols. A map layer's label takes the worksheet's size and weight, and a map's line
is split only by the dimensions on Detail, as a chart's is. Layers placed by different points
are listed and computed apart, each at its own point. That rule is not yet proven against
Tableau. Measure Names over such layers is refused (`measureNames`), with the switch on or off.
`MAKEPOINT` with an SRID, inside a condition, or with text or spatial arguments is refused by
name. A custom shape image with visible pixels, or one that cannot be decoded, is drawn as a
circle and named (`ASM0191`). One whose image is blank draws no symbol and keeps its labels and
tooltips; G4a judges such a mark, and a text mark, by its label. Tableau's own shapes are drawn
as circles with nothing named, so a layer whose shape follows the sign of a value is drawn as
circles. Maps draw no basemap tiles: the app loads nothing from an external tile host.
Filled areas are drawn, as before, from the bundled outlines of countries, first-level regions,
US counties and US metropolitan areas. Custom territories are not drawn and spatial files are
not read. No filled map of the eight samples is drawn yet: the one filled sheet in `drill` is
held by a measure filter across grains (`measureFilterAcrossGrains`). One census sheet draws
28,270 rows where Tableau draws the first 10,000 within its mark budget.

**Without the switch, generated coordinates are typed as numbers.** A workbook that declares no
column for them used to give them a text type. That raised the `channel` cause on map sheets
that are placeholders anyway, and it is gone: the census's `channel` placeholders fall from
214 worksheets in 95 workbooks to 15 in 10. Those map sheets stay placeholders, for the reasons
that are true of them. One census sheet whose only cause was `channel` is now drawn as a bar
chart. No drawn value's format changes.

**If you compare plan output across this change:** the app input moves from version 6 to 14:
7 selection metadata, 8 search on lists and sliders, 9 grand totals and their queries,
10 the marks-to-label mode, 11 Measure Names controls, 12 row header widths, 13 the layout
refusal, 14 map layers of text and paths and a layer's shape (used behind
`--experimental-maps`). The rules of G1, of tooltips and of domains change, so truth rows
judged before read as stale until rerun (`fleet truth --stale`). 898 query texts change with
shared subexpressions, with no plan change. A computed dimension's values are bound as a
variable only where a key filter reads them, so some query texts change, with the same results.

**Known limits in this merge.**
- **G3's highlight check sees only the rows a chart draws.** On a chart that draws part of its
  rows (a scrolling table, or a chart cut by its row budget), a wrong highlight on a row it
  does not draw is not seen. The check can pass where Tableau's highlight differs. After a
  scroll it can also fail wrongly.
- **G4's render check can fail a sheet wrongly** when a query is replaced before its answer
  arrives. It cannot pass a sheet wrongly this way.
- **A parameter action that duplicates another counts as left out** (`parameterDuplicate`):
  30 worksheets; the count of workbooks with an action left out overstates by 1. As actions
  left out, 63 of 2,684 are such duplicates. The app does what Tableau's two actions do. The
  next merge fixes the count.
- **26 legends in 12 workbooks that were drawn before are placeholders now.** Each belongs to a
  sheet now refused for having no layout (treemap, packed bubbles, word cloud). A sheet that is
  not drawn passes no colour or size scale to its legend. No gate judges those legends. The
  next merge fixes them.
- **A guard on one worksheet stops its whole combined request.** A guard is a check that stops a
  query rather than return a number that may differ from Tableau's. When the tool combines a
  guarded worksheet's query with other worksheets' queries into one request, the guard stops the
  whole request. In the census this reaches one request, in one workbook: three worksheets that
  the previous merge drew share it with a fourth, newly planned, that is held at run because a
  FIXED `MIN` or `MAX` of text meets more than one text in a partition (`textExtremeUndecided`).
  In the rerun on live data the guard fires, and the three show a query error, though each
  passes the values gate on its own query. The error is visible, not silent. One other workbook
  already had this arrangement in the previous merge: eight worksheets, in two requests, are
  combined with a guard they do not carry. Those guards do not fire on its data, so the eight
  pass in both reruns. A fix is planned for the next merge, so that a worksheet's guard stops
  only its own rows, or a guarded worksheet stays out of a combined request whose other
  worksheets do not carry its guard.
- **The `lod` sample fails three drawing checks**, in fixture and live alike, as it did before
  this change. Two text boxes wrap their lines differently from Tableau: a first line on one row
  in Tableau takes two in the app, and a third line on three rows in Tableau takes two. One
  chart's axis shows a tick label at zero, on the pane's bottom edge, where Tableau leaves it
  out. Its values pass (3 of 3 worksheets). Text wrapping under the stand-in font and the label
  at an axis's edge are open items in `docs/backlog.md`.
- **`census closure` was not computed on this merge's census.** It counts 14 wired Measure Names
  controls in 4 workbooks as `filterControlDomain` causes. They list every measure in every
  state, so the census's placeholder count rightly does not hold them. The closure checks itself
  against the census report and stops at its first mismatch, so it ranks nothing and names only
  the first workbook that differs.
- **59 sheets in 38 workbooks are drawn taller than their zone.** Not fixed here.
- **A Measure Names member that is a quick table calculation shows its formula text** where
  Tableau shows its caption. Two newly drawn sheets fail the data check on it. The failure is
  visible, not silent.
- **Some totals are not judged.** 10 of the 33 totals are judged by no gate (counts above).
  One totals worksheet with a filter on several columns exists only in a selected state that
  no scenario exercises.
- **Three scrolling tables fail their totals' placement**, live and in fixture alike. The gate
  reads quarters in the summary data's descending order, and the app draws a total for a row
  out of view; both are fixed in the next merge.
- **A dual axis that Tableau lists once per layer can be listed once.** One newly planned
  dual-axis worksheet lists each of its 361 rows once; Tableau lists each twice, once per layer
  (722 rows). Every value is equal. The drawing check passes it in fixture and fails it live;
  whether the chart on screen differs is not established. This arrangement is not refused,
  unlike the one that repeats a table calculation (above). The values gate counts it wrong.
- **The values gate stops at a column it cannot map** (`columnMapping`): Tableau's data lists
  a calculated column the view does not draw. The gate then fails the worksheet and compares no
  value. 390 captured worksheets in 73 captures list one. The 18 newly planned worksheets on two
  copies of one workbook that fail in the layer copies' run fail this way, and they are the same
  18 in the rerun.
- **34 worksheets judged right in the previous rerun are not judged in this one.** Three of the
  captures taken again since are at fault, not the app. One could not read its states' filters
  and selections within the 120 s deadline (24 worksheets). The other two do not show the
  remaining 10 worksheets in their saved state.
- **Six scenarios stay not evaluable** until the replay reads each step's recorded marks.
- **A Measure Names control with more than 27 members stays unwired** (`domainMember:bound`).
  The bound is provisional, pending a benchmark. A descending Measure Names order is still
  reported (`VIS0303`; 2 sorts, not drawn as headers).
- **A line or area, or a chart with an independent axis on the other shelf**, still draws every
  inner member under every outer member (16 worksheets in 12 workbooks, and 6 in 3).
- **A colour legend lists its entries in the reverse of Tableau's order** on one captured
  workbook. The cause is not known.
- **Not judged:** each layer of a dual axis labels in its own measure's format (73 worksheets
  in 38 workbooks), but the evidence holds no label text, so no gate judges it. Nor are the
  fiscal-year change and the layout placeholders' drawing.

## 2026-12-19: Adding a source, what a reader must bring

**No result changes for someone who reruns a workbook.** [docs/sources/README.md](docs/sources/README.md)
now says what a contributor of a new source brings before its reader lands, written from what
the Access inventory had to do:
- a reader whose memory and work are bounded by construction, with limits measured on the
  source's files;
- refusals by name, and no guesses;
- an inventory in which an object not read stays in its list, marked;
- fixtures that are byte-identical on every platform;
- a census of what the reader cannot read;
- an independent reading of each range before it lands.

CI is the only check on Linux, so the page also says what to do when a first push fails there.
The Tableau reader predates these rules. The page says which of them it meets today, and its
gaps are one row in [docs/backlog.md](docs/backlog.md).

## 2026-12-19: Access databases, objects not read stay in the inventory

**No result changes for someone who reruns a workbook.** For an Access database, the
inventory's JSON changes in two ways that a program reading it must handle; the shape is still
not a contract ([docs/sources/access.md](docs/sources/access.md)).

- **An object the reader does not read stays in its list, marked.** Every object list (`tables`,
  `linkedTables`, `dataMacros`, `queries`, `forms`, `reports`, `macros`, `modules`) can now hold,
  beside the objects read, an entry `{"read": false, "refusedBy": "<code>", "position": <n>}`,
  with a `name` when the package gives one. An object read keeps its shape and has no `read`
  field, so a program that takes every element of `forms` for a form must now check for
  `"read": false`. `refusedBy` is the code that left it unread: `ACC0001`, `ACC0002` or `ACC0005`
  for a part refused (a body that cannot be parsed is `ACC0001`, with or without metadata),
  `ACC0501` for an object the navigation pane names with no part, and `ACC0503` for a body
  that parses but has no matching metadata, a data macro no table claims, or a data macro a
  table claims whose root is not a data macro list.
- **`counts.<kind>` counts only the objects read**, so it is no longer the length of its list.
  **`counts.notRead`**, in both outputs, gives the unread entries per list, `{}` when there are
  none. An object whose metadata is refused, missing or of another kind has no name, so when the
  navigation pane names it too, it is listed and counted twice: never less than once.
- **Every undecided object says why.** An object whose `externalSource` is `undecided` now has
  one diagnostic per cause at the object: `ACC0302` for a query whose SQL must come from the
  database engine, `ACC0507` with a message naming the cause for each other one.
- **A list is skipped only where Access was asked.** A row source whose type says it is a list
  of values is skipped only on a list box or a combo box, where Access was measured. A modern
  chart's statement is checked, and one whose type is stated as text is `undecided`; any other
  control with the list type, or with a quoted type number, is `undecided`.
- **`[Event Procedure]` and `[Embedded Macro]` count as event handlers only on event
  properties** (`On…`, `Before…`, `After…`). The same text in another property is kept as that
  property's value, and a macro block under another property is reported as not handled.

## 2026-12-19: Access databases, the inventory of a database saved as a template

**No result changes for someone who reruns a workbook.** Nothing is migrated yet for an Access
database: this is the first of the steps in [docs/sources/access.md](docs/sources/access.md).

- **`rayfin-migrate access inventory <package.accdt>` now reads the whole package** and prints,
  as JSON, what the database holds: its tables with their fields, indexes and row counts; its
  relationships; its queries, each with whether its SQL is in the package or must come from the
  database engine; its forms and reports with their sections, controls and event handlers; its
  macros, modules, data macros, linked tables and navigation pane. An object's name is the one
  the database gives it, read from the package's metadata.
- **It says how much of the package that reading accounts for.** `coverage` counts every XML
  element and attribute and every property of a form's, report's or query's text in one of four
  classes: interpreted, kept in the inventory as written, ignored by a named rule with its
  reason, or not handled. What is not handled is never counted as read: each part that has any
  raises `ACC0104`, and `coverage.text.unhandled` lists it by where it is.
- **It says what it could not read**: `diagnostics`, codes `ACC0001` to `ACC0507`, each naming
  the object and the part; `diagnosticCounts` gives the totals, including findings counted and
  not listed. The page lists every code with its meaning.
- **The complete output is as sensitive as the database.** It states every value it keeps as
  the database holds it: a query's SQL, a record source, a validation text. Keep it where you
  keep the database. **`--summary` is the output to share**: counts and diagnostic codes only,
  no file name, no object name, no SQL, no diagnostic text.
- **A structured connection is never printed**, in either output or in an error: a query's
  connection string and a linked table's data source are reduced to a flag. An object that
  reads an external source (a linked table, a query with a connection, a statement that names
  another file or a server, including a table name qualified by another database, as in
  `FROM other.T`, which Access reads as table `T` in the file `other`) has `externalSource` set
  to `external`; one the reader cannot decide (a query whose SQL must come from the database
  engine, a form or report it could not read whole, a control whose row source is of a type it
  does not know, or whose type's text and number disagree) has `undecided`; the others have
  `local`. Neither `external` nor `undecided` is
  migrated automatically; `counts.readsExternalSource` and `counts.externalSourceUndecided` say
  how many there are, in both outputs. `ACC0506` advises that a kept value may
  hold a connection or a credential. It changes nothing and it can miss: a value without it is
  not thereby safe to share.
- **Limits, each reported and none silent.** A part larger than 32 MiB uncompressed (64 MiB for
  a table's rows), an XML part over 2,000,000 nodes or over the limits checked before it is
  parsed, or a text part of more than 200,000 properties and blocks is not read (`ACC0002`); a
  package whose content decompresses to more than 2 GiB is refused. A package whose reading
  would keep more than 80 MiB or take more than 586 million steps of work, the XML parser's
  included, is refused whole (`ACC0002`, no inventory); both are at least 20 and 100 times what
  the largest database measured needs, and a program that calls the library can raise them. An
  object with a name of more than 1,024 characters, counting an XML name's prefix, is not read
  (`ACC0005`). Past 100 findings of one code in one part, and past 10,000 in a package, the rest
  are counted, not listed (`ACC0004`); the first finding in each part that leaves the part or an
  object unread is always listed.
- **A package the first command accepted can now be refused.** The reader names every part by
  a checked relative path, so a package with an entry name that holds a `:`, an empty component
  or a `.` component, or with two entries whose names read alike once decoded, is refused as a
  whole. A package larger than 384 MiB, or whose ZIP layout is not the plain one Access writes
  (no archive comment, one disk, no ZIP64, the directory directly before its end record, local
  entries that neither overlap nor leave gaps), is refused before it is read, because the ZIP
  library's handling of other layouts is not bounded; a package rewritten by another tool can be
  refused this way, and the page lists the messages. None of the packages Access wrote for this
  work has any of these.
- **The shape of this JSON is not yet a contract**: it can change between merges while the
  source is in progress, and the command's help says so.

## 2026-12-19: `inspect` holds a workbook to the extractor's limit; every file that adding a source touches

**One result changes for someone who reruns a workbook, and it is a refusal.** `rayfin-migrate
inspect` now refuses a workbook whose XML holds more than 50,000,000 nodes, with exit code 1 and
the words `extract` already uses, printed without the file's path, as `inspect`'s other errors
are: "the workbook has more than 50000000 XML nodes". Before, it read such a file whole, where
`extract` and every command after it refused it. Nothing else the tool writes for a workbook
changes.

**For contributors.**

- **What each step of adding a source touches** is a table in
  [docs/sources/README.md](docs/sources/README.md#what-each-step-touches): declaring a source,
  moving it to its next state, claiming a diagnostic area, adding its crate with a command,
  adding a synthetic fixture and listing a sample, each with every file it edits. No test and no
  snapshot is among them: the tests of the list of sources and of the commands now state what
  they state of made-up sources, and take the real ones from the list.
- **CI fetches the samples of every source that has a manifest**, with `cargo xtask corpus fetch
  --other-sources`, after the Tableau samples. A source with no manifest, or with an empty one,
  has nothing to fetch, and the command says so and succeeds. A source's first sample is its
  manifest and its lock, with no change to the workflow.
- **Where a sample may be named** ([AGENTS.md](AGENTS.md), section 7): in its manifest, and on
  the source's own page when the source's vendor publishes it as a template or an example, with
  its terms and the page it is fetched from. Nothing else names a sample, and nothing anywhere
  states a name or a value from inside one.
- **No argument of a source's own command is called `workbook`.** An argument of that name, of
  any command, is taken for a Tableau workbook and checked before the command runs, so a command
  `rayfin-migrate <source> ...` that used it would be refused its own file. A test fails on such
  an argument.
- **Two questions for whoever reviews a reader**, in the guide's stage for a reader, each with
  the test that answers it: which loop, depth or index the input sets, and what could make a
  count that is asserted to be zero non-zero.
- **A fixture's bytes** are kept as written only when [.gitattributes](.gitattributes) says so:
  the guide says when a fixture needs it.
- **The lock of a template package** hashes a part whole when a document type declaration comes
  before the element that carries the time of saving.

## 2026-12-18: Access databases, a first command that reads a database saved as a template and migrates nothing yet

**No result changes for someone who reruns a workbook.** Access databases are now a source in
progress: [docs/sources/access.md](docs/sources/access.md) says what is planned, in which steps,
and what each step must prove before it lands.

- **`rayfin-migrate access inventory <package.accdt>`** exists. It reads the template package
  Access writes when a database is saved as a template with its data.
- **It prints JSON:** the file's size and SHA-256, how far the package was read (the names of
  its parts only), the count of its parts by kind (tables, queries, forms, reports, macros,
  modules and the rest), and the names of the parts it did not recognise. It reads no part's
  content and states no object's name.
- **An `.accdb` or `.mdb` file is never opened.** Given one, the command stops and says to open
  it in Access and save it as a template first. An archive that is not a template package, one
  with two entries of one name, and one with an entry name that is not a safe relative path are
  each refused, without repeating the name.
- **A command that reads a workbook, given a template package (`.accdt`), now refuses it by
  name** and points at `rayfin-migrate access`, as it does for an `.accdb` or `.mdb` file.
  `rayfin-migrate sources` lists Access databases as in progress, with the three extensions.
- **Nothing is migrated.**

## 2026-12-18: the sources the tool knows, a file of another source refused by name, a guide to adding a source

**No result changes for someone who reruns a workbook.** Tableau workbooks are still the only
source the tool reads, and no plan, query, generated app or scorecard for one changes. This merge
names the sources the tool knows, makes its commands answer for a file that is not a workbook,
and gives a new source a place to start.

- **`rayfin-migrate sources`** prints the sources the tool knows as JSON, each with its `id`,
  `name`, `status`, `extensions`, `leadingBytes`, `diagnosticAreas` and `page`: Tableau workbooks
  (supported), Power BI reports (planned) and Access databases (proposed). Nothing reads the last
  two.
- **A file of another source is refused by name.** A command that reads a workbook, given a file
  of a listed source that it does not read, stops before it does anything, with exit code 1 and
  one line that names the source, its state, how the file was recognised and the source's page.
  A file is recognised by its first bytes (an Access database, whatever it is called) or by its
  extension (`.pbix`, `.pbit`, `.pbip`, `.pbir`, `.accdb`, `.mdb`). One recognised by its
  extension alone is refused only when the Tableau reader cannot open it, so a workbook saved
  under another name is read as before.
- **A file that no source claims gets one more line.** The command fails with its own error, as
  before, and a `note:` line follows: the file is of no source the tool knows, and which sources
  there are. The note appears only when the command failed, neither the file's first bytes nor
  its extension are a source's (so never for a `.twb` or a `.twbx`), and the file is not a
  workbook at all: it is neither a zip archive nor XML, or it is an archive that holds no
  workbook, or XML whose root element is not `<workbook>`. A workbook that is damaged, too large
  or in an encoding the tool does not read keeps its error and gets no note; so does a path that
  is missing or is a directory.
- **A location in the JSON the tool writes can name its document.** A source location has a new
  optional key, `document`: for a source made of many parts, the part's path within the source,
  relative, with `/` between its components. A Tableau workbook is one document, so the key is
  absent from everything the tool writes today. The change is additive: the JSON Schemas of
  `Diagnostic`, `Workbook`, `VisualPlans`, `AppInput`, `OracleCapture` and `EvidenceCapture` gain
  the optional property and a definition, `DocumentPath`, that states the path's rule. One
  description line of the `Coverage` schema changes, and `SourceList` is a new schema.
- **`cargo xtask corpus list` and `cargo xtask corpus fetch` take `--source <id>`**, for the
  samples of another source: listed with their terms in `corpus/<id>/manifest.toml`, pinned in a
  lock beside it, fetched into `corpus/<id>/files/` and never committed
  ([corpus/README.md](corpus/README.md#samples-of-another-source)). No source lists a sample yet.
  Without `--source`, and with `--source tableau`, the commands are the Tableau corpus's, as they
  were.

**For contributors.** A new source starts at [docs/sources/README.md](docs/sources/README.md),
"Adding a source": what a source is (a report format, or a data application that owns its data),
what the tool gives one and what is not general yet, the stages with what proves each, where its
code goes, and how its pull requests are judged. Open an issue with the "A new source" form
first. [CONTRIBUTING.md](CONTRIBUTING.md) and [AGENTS.md](AGENTS.md) now state their rule as
evidence of what the source does, and [docs/sources/tableau.md](docs/sources/tableau.md) shows
where each part lives for Tableau workbooks.

## 2026-12-18: opening parameters, member order, number and date formats, set filters, highlight actions, source binding

What can move when you rerun a workbook, and why. Measured on the tree as merged: the checks, a
census of 300 public workbooks before and after, and the eight samples end to end. A separate
verification run of 135 public workbooks against Tableau finds 2,202 of the 2,344 worksheets the
tool calls ready right and 2 wrong.

**More worksheets convert: 3,355 of 6,190 (3,181 before): 175 gained in 22 workbooks, 1 lost.**
The lost worksheet is now refused by `paneGrains`. A worksheet with more than one former
blocker counts under each. Workbooks with every worksheet planned rise from 33 to 35. Complete
apps stay at 49, of which 19 are complete and fully planned (the 19 workbooks wholly migrated
as planned); the other 30 hold 115 query modules that fail by design because a worksheet did
not plan. Workbooks wholly migrated as planned rise from 17 to 19.

- **A parameter that opens on a field's value** (`parameter:fieldDefault`, 75 worksheets in
  5 workbooks). The app queries the opening value when it loads.
  A parameter can also open on a `FIXED` with no dimension inside another `FIXED`.
- **A computed dimension that reads a parameter** (`parameter:computedDimension`, 58 worksheets
  in 12 workbooks). The query now computes a member filter's value over an open domain.
- **A selection or set filter** (28 worksheets in 3 workbooks, all with captures). A set on the
  Filters shelf now plans as a filter on its members.
- **A parameter in a row calculation** (`parameter:rowIterator`, 15 worksheets in 2 workbooks).
- **A time part of `MAKEDATETIME`** (`function:MAKEDATETIME`, 10 worksheets in 2 workbooks).
  A shelf can use the hour, minute or second of `MAKEDATETIME(date, date-time)`.
- **A computed dimension that reads the clock** (`clock:computedDimension`, 5 worksheets in
  2 workbooks).
- **A table calculation within discrete aggregate headers** (`tableCalcOrdering:discreteAggregate`,
  4 worksheets in 1 workbook). It follows the order of the aggregate's header values.

The body of a level-of-detail calculation can read a parameter with a large domain.

**Correction to the entry of 2026-12-17: the three worksheets it described as being in a workbook
with no capture did have one. Rerun against it, two are right by values and one is not drawn and
so not judged.**
All three pass the values gate; the capture has no evidence images, so their tooltips were not
judged.

**What changes on screen.**
- **Headers follow the workbook's sort when the rows supply the sort value.** The app can order
  members alphabetically or by a field. With one row per member it uses the value as it stands.
  With finer rows it sums sums and counts, takes the minimum of minima or the maximum of maxima.
  Where the plan calls for nesting, it orders members within each group of enclosing headers.
  Against Tableau's displayed order on 36 workbooks, the orders computed from fixture rows agree
  on 83 of 85 headers (68 before), with none worse. This measures the computed order, not the
  drawn app. Manual order lists agree on 11 of 11.
- **Aliases determine the order of aliased text.** A view sort breaks ties along aliased members
  by the rank of the alias text. A total drops the text's rank from its grouping when it drops
  the text. The query ordering rules change 45 worksheets' query text. Four worksheets refused
  by the previous merge are right again.
- **Numbers keep literals, automatic decimals and the zero form.** A literal among the digits
  stays where the format puts it. An unformatted number alone in a view takes decimals from
  its magnitude, with 15 significant digits. The app rounds halfway values away from zero and
  uses the zero section when a value rounds to zero. The census found 267 charts in 78 workbooks
  where a lone real measure had the wrong decimals before.
- **Currency formats show the amount.** A standard currency format showed a bare percent sign.
  It now shows the amount for `en-US` and `ko-KR`; other locales keep the type's default. The
  census finds these formats on 69 worksheets in 18 workbooks, including 66 worksheets in
  15 workbooks in those locales. A bare `*` writes an integer without digit grouping where it
  wrote nothing. The census finds it on 84 integer parameters in 4 workbooks and on 7 worksheets
  in 6 workbooks. The currency and `*` changes bring 61 more tooltips into agreement. A bare
  `N` writes the default number where it wrote nothing; the census finds 195 uses in 30 workbooks.
- **Tooltips follow the format of the item they show.** A field on both a shelf and the marks
  card uses its axis or header format rather than the cell format (37 worksheets in 21 workbooks;
  19 more tooltips agree). A parameter on the marks card uses its display format (45 worksheets
  in 11 workbooks; 34 more tooltips agree). A percent quick table calculation with no format
  uses automatic decimals instead of always writing two (102 worksheets in 41 workbooks;
  11 more tooltips agree). A real calculation containing table functions stays real, so a whole
  value still takes the decimals for a real number (34 fields in 28 charts in 17 workbooks).
  A default tooltip's label takes the measure's alias and the calculation's addressing.
  A field reference reads a doubled `<` or `>` as one character.
- **Dates with no format show the date parts the workbook uses.** In the captured cases, a full
  date and time keeps its time, a minute shows the date and time, and a quarter shows the year
  and quarter. An unformatted date parameter or a bare `*` on a week shows a short date.
  The census finds these cases on 104 worksheets in 18 workbooks (84 in tooltips), plus
  36 worksheets with a full date and time.
  The captures hold 78,593 dated values in 80 public workbooks. In a replay, agreeing summary
  cells rise from 55,940 to 74,472 of 75,582, and agreeing hovered values rise from 2,582 to
  2,953 of 3,011.
- **The formats check reads the hovered marks as shown.** G2 compares the format the rendered
  view uses. Of 2,986 hovered values on 61 public workbooks, differing values fall from 117 to
  96 with the number changes and from 96 to 10 with the date changes. The type fix for table
  functions brings that to 6, before adding Measure Values to the check. Of 586 differing
  tooltips, 31 agreed on replay before and 156 agree now; dates add none. The formats check
  reports failures for individual marks.
- **Measure Values uses the format of each member.** A member with no format takes the automatic
  format of all Measure Values in the view, as real numbers. Of 147 hovered values, that rule
  gets 135 right; a per-member rule gets 121 right, and the old rule got 39. The formats check
  used to skip 503 hovered values on 95 worksheets in 34 public workbooks; it now compares
  331 of them. On the earlier captures, differing Measure Values fell from 112 to 13. The check
  now reads a format set on Measure Values itself, as the app already did: 11 values it reported
  as different now agree. On the final captures for 61 public workbooks, 3,225 hovered values
  are compared and 8 differ, 2 of them from Measure Values. Two workbooks use newer captures
  after the capture index fix.
- **Labels use the worksheet's cell format where it differs from the field's own.** This affects
  26 worksheets in 17 public workbooks. A label size given in points is converted to pixels.
  Charts lay out after the page's fonts load.
- **Rulers are drawn only when the workbook sets them.** A ruler sits inside the pane at its
  stated width. A header's edge uses its chart axis's ruler. Rulers use Tableau's default colour.
- **A line stays together when its Path field is also on Detail.** A line over 209 weeks was
  drawn as 209 one-point paths.
- **Custom shape marks still draw as circles.** The rendered checks for those marks now read
  `not evaluable (customShapesNotDrawn)` instead of failing on colour and geometry.

**Dashboard actions and filters.**
- **Selecting a mark can highlight other marks.** On-select actions on named fields dim
  non-matching marks on drawn targets. Of 220 highlight actions, 16 are wired in 11 apps.
  Plans record the source and target worksheets, the fields the actions use and the highlighter
  cards. They find fields by their displayed names in each source's data source and explain
  refusals without changing query text. For each action, every drawn source is wired or carries
  exactly one named omission.
- **A scenario capture keeps Tableau's highlights.** It records the highlighted marks at the
  end of the scenario.
  If Tableau supplies a value only as display text, the capture reads it from the same zone's
  summary data. A selection step maps the shown text to its member.
- **Totals keep the worksheet's filters.** A percent-of-total denominator keeps dimension
  filters, so a worksheet with a donut chart now gives the right result. The deliberate
  violation fails only that worksheet. A total keeps context and dimension filters on the
  columns it removes.
- **A context filter's relevant list uses only data source and context filters.** The rule is
  `D2c`. A set used as a filter applies its member list.

**Data.**
- **A data source can reuse Delta tables.** `--binding <file>` binds its columns to tables
  that already exist and pins one version for the run. This ran live on one sample with one
  table.
- **Copies with no bound table can reuse statistics from before source binding.** Fixture-only
  and Fabric runs both accept them. A test found the statistics equal. A run that may not
  compute statistics says it uses the stored ones.
- **Some date-time queries read exact microseconds.** A fixed filter and a distinct count read
  a date-time off the model's grid at its exact microsecond.
- **The planner chooses the root logical table using every relationship in the workbook's object
  graph.**
  The tool fills an empty grain's count only beside a worksheet that computes it.
- **Same-named measures stay in separate requests.** Measures whose names differ only by case
  or by table stay in separate requests, however many states a dashboard has. One census
  workbook hit this error before the fix.

**Runs, captures and reports.**
- **The fixture gates run without Fabric.** `fleet run --fixture-only` can compare with an earlier
  run using `--base`. With `--statistics <dir>` it plans on copies staged by an earlier Fabric
  run. The plan includes the data path's finishing columns and hand-off documents. All 104
  query texts on the eight samples match the Fabric plan byte for byte. A fixture-only run
  puts no fused failure on its worksheets.
- **`census changed` finds captures by their recorded view.** It can read a capture index and
  lists which captures hold each worksheet. It matches by the Tableau view URL, not by the
  capture file name. On 6,190 worksheets the command dropped from 408 s to 21 s. It skips files
  that cannot be captures.
  It reports how the request and fused query texts changed for each worksheet.
- **Captures record labels and header order.** The `labels` section reads the text, lines, styled
  runs, point sizes and positions of the labels Tableau draws from its page model, tied to marks.
  It reads story points and small multiples in their own panes and says when a view draws on
  the server or has no page model. The `order` section records the order Tableau displays.
- **The scorecard counts zones where the app shows no tooltip.** It reads the gate's own
  `appShowsNone` status; the subtotal always read 0 before.
- **Run reports distinguish memory refusals and fused failures.** A query Fabric refuses for
  its memory limit reads `refused queryMemoryLimit`, not `queryError`, with its size and the
  number of aggregate calls. If a member's own value check passed, a failed fused query reaches
  that member's truth row as `fusedFailure` and `fusedDetail`. A member of a failed fused query
  adds no strength to the truth tally.
- **Interrupted Spark work is checked before new jobs start.** Runs settle notebook jobs and
  Livy sessions left by interrupted runs. A job that is still running is reported that way,
  not as a failed wait.
- **`npm run build` works on a fresh install.** It builds the component library before the
  generator.

**For contributors.** A Tableau Public upgrade changed only the server build comment in each
sample workbook, so the downloads no longer matched the lock. The lock now pins a digest of the
archive entries' paths and uncompressed contents in path order, leaving out that leading comment
in the top-level workbook; all eight sample workbooks can be fetched again and verify. A test
that skips because the samples are missing now reports the skip in every run.

**Checks.** On the merged tree, 2,308 Rust tests and 776 Node tests pass.

**The eight samples.** Against the previous merge, the values gate is unchanged: 96 worksheets
pass and 8 are not evaluable. No query text changed. The drawing comparison clears 63 failing
checks and finds 10 new failures. Three were predicted from changes to the drawing and appear
in both modes. Five are on one dashboard whose worksheet draws live for the first time.

**Rerun against Tableau.** The 135-workbook run covers 4,317 worksheets, of which the tool
calls 2,344 ready. Of those, 2,202 are right by values and 2 are wrong, both in one workbook
(the first two of the wrong results under known limits). The service refused 5 queries (4 with
a query error, 1 for its memory limit). 91 were not judged: 44 are in no captured view, 31 are
empty in Tableau in the captured states, 9 read the clock in a zone not yet decided, and 7 for
other reasons. 44 were held at run: 38 because the model can show only one spelling of text
that differs only in case, and 6 by a guard in the query itself. Beside the ready worksheets,
1,453 were blocked at plan, and 520 planned but are drawn as a placeholder or not drawn.
Against the previous run's verdicts on the same worksheets, 66 are better (41 that were blocked
at plan are right, and 4 that were wrong are right) and 3 are worse: two that were not judged
are refused at plan, and one that passed is held at run for text that differs only in case.
Of 1,216 live pages, 3 did not settle, also when rerun, so the tooltips of 206 worksheets in
two workbooks were not judged. The run took 24 hours on one machine.
Of the 2,818 planned worksheets in the 135 workbooks, 2,623 (93%) were judged with rows in at
least one captured state; 47 can never be judged by a capture, because every state leaves them
empty.

**Behind `--experimental-maps`.** Maps are off by default. The switch is on `run` and `fleet run`,
and fixture-only runs use it when they plan. Labels that would be black use the worksheet's
text colour, and a label below a circle starts at its drawn radius. A filled area's outline follows
its pane's border rather than always using the automatic grey. The fill is
translucent unless the pane sets an opacity; outlines and symbols stay opaque.
The default map tooltip lists the author's own coordinates.

**Known limits in this merge.**
- **Some header sorts are refused.** When the query does not return the sort value, or finer
  rows cannot supply it (an average, distinct count, ratio, level-of-detail or table calculation),
  the app names the refusal `ASM0117`: 362 header orders in 113 workbooks. None of the 9 refusals
  compared was in Tableau's order. No capture proves nested order yet. The measurements do
  not cover sorts by minimum, maximum or descending member name.
- **Ties can fall in a different order.** Both differences among the 85 computed header orders
  are ties. There are ties in 2 of 17 compared headers sorted by a field. The app keeps the data
  order among equal values. Tableau's tie order depends on where the sort was set (a descending
  sort from the toolbar orders equal members descending by name, a sort set in the dialog
  ascending); the app follows that in the next merge. The alias tie-break
  is not separately observable in the captured data. Of the 44 worksheets with a capture
  whose query text changed under the ordering rules, 35 are right, 3 are refused or held, and
  6 are not judgeable.
- **Headers with no sort can differ from data source order.** Tableau uses the data source's
  own order, which the app cannot reproduce yet. Of 93 compared, 74 agree and 19 differ. The app
  draws numeric members in ascending order in this case.
  No gate checks member order directly; tooltip comparisons see it only on a sheet that
  scrolls. Before the computed-order change, the assembler recorded 776 order notes in 181
  of 300 workbooks. Order accounted for 184 of 203 tooltips reported as being on a different mark.
- **Selection steps can still refuse.** Highlight capture refuses missing or ambiguous display
  text. A selection step fails if any of its values matches no selected mark; a null is refused
  rather than mapped.
- **A second selection does not release the first one's filter.** In Tableau a selection clears
  the other source worksheets of the same filter action, and a filter action that runs releases
  another filter action on the targets where the two share a field; a worksheet whose filter
  actions are all released loses its selection. The app keeps every selection's filter. Six
  captures of five public workbooks show the rule. In the census, 12 dashboards in 9 workbooks
  have one filter action with two or more sources, and 18 dashboards have two filter actions that
  share a field on a common target: on those the rows differ after a second click. Where the two
  actions filter different fields, Tableau applies both, as the app does (22 dashboards). No
  gate sees the difference: a scenario that selects on two worksheets in succession is refused.
  The rule is built for the next merge. One part of it is derived, not captured: that releases
  made by two successive selections add up toward every target being released.
- **A click on empty space can reset a filter or a parameter.** On a chart that holds no
  selection, Tableau does nothing. The app applies the chart's actions' clearing: a filter
  target of an action with several sources goes back to all while another source still shows its
  selection (12 dashboards in 9 workbooks), and a parameter action that assigns a value on
  clearing resets its parameter (about 13 workbooks). Fixed in the next merge.
- **An action can lose names from its exclude list.** A name with a space at either end, a comma
  or a backslash is lost, so the excluded worksheet stays a target. This affects 25 actions in
  14 workbooks. Fixed in the next merge.
- **Custom images are not drawn.** The app draws circles where Tableau draws custom images.
  In the census, 998 worksheets in 132 of 300 workbooks give shapes an image.
- **Some unformatted dates stay in ISO form.** The app does not refuse those cases. This includes
  hours, seconds, other languages and minutes in a day-first locale. An hour loses its time, as
  does a day-first date and time. `en-AU`, `en-NZ` and `en-IE` follow `en-GB` by assumption.
  Other day-first locales, a day in `en-IN`, and a date parameter with its own format are not
  settled by captures. The new `MAKEDATETIME` count is about planning, not live proof of minutes
  or seconds.
- **Some formats still differ.** Five year-on-year values on a hidden axis are not shown, but
  the gate compares them in the automatic format and reports a false difference. The remaining
  Measure Values cases are a percent quick table calculation used as a member and a label format.
- **No gate compares the text of mark labels yet.** Date labels take the tooltip formats without
  a comparison.
- **A relationship can drop members with no rows.** Grouping on a related table keeps only
  groups for which the root table has rows. Tableau documents that a relationship keeps
  dimension members with no fact rows. The only planned query that could expose the gap is
  refused at run for a non-unique key. No public capture shows the case.
- **Five results in three workbooks are known to be wrong.** In the first workbook, both
  worksheets use the same query text as before. One returns 271 rows where Tableau returns 542;
  the other differs on 4 of 10 groups. Both are fixed in the next merge: the first is planned
  from the layer's column and the second is refused by name.
  In a second workbook, two worksheets place two continuous dates side by side, each with its
  own marks card. The app plans them at one grain, but Tableau lists every mark once per axis.
  Tableau returns 194 rows against the app's 97 for one worksheet and 172 against 86 for the
  other, with no rows matching. Both are visible only after a parameter is changed, because
  the saved state leaves them empty. The next merge plans each pane at its own grain, as Tableau
  lists them.
  In a third workbook, one worksheet colours each mark by a class taken from percentile
  thresholds. The app takes the thresholds over rows, but Tableau takes them once per
  combination of the worksheet's two dimensions. The two members in the original captures agree
  by coincidence, and three members captured on a prediction match Tableau's reading rather than
  the app's. The class is wrong for 15 of 50 members in one year and 102 of 594 member-years.
  The worksheet is refused by name in the next merge.
  Only the first two were visible in a captured state judged before this merge.
- **One sample worksheet is predicted wrong and was never judged.** It joins a continuous date
  part with a measure on one shelf. The tool groups the measure's pane by the date part. A
  capture of the same form in a public workbook shows that Tableau leaves a dimension in such
  a concatenation out of the other pane's level of detail: the tool's query returns 408 rows
  where that rule gives 34. No capture holds the worksheet, because the sample's views are
  published only inside a story. The next merge plans that pane at its own grain. No other
  planned worksheet in the census or the samples has this form.
- **Nested headers can draw combinations that do not exist.** A chart whose shelf ends in two
  or more discrete fields can draw every inner member under every outer member. Combinations
  with no data are blank. In the census, 316 worksheets in 107 workbooks take a form that can
  do this: 278 with no axis, 23 with a reference line per pane or per cell, and 15 with a line
  or area. In the verification run, it affected 80 worksheets in 31 workbooks, drawing a median
  of 7 times the rows the data holds. Values are not affected. The next merge fixes every form
  except a line or area and a chart with an independent axis on the other shelf.
- **A date axis with the author's own tick spacing can stop a chart from drawing.** The page
  shows an error instead of the chart on 4 to 5 of the verification workbooks. The next merge
  fixes this.
- **Manual, natural and alphabetic sorts saved in an older form are not read.** The extractor
  reads computed sorts saved that way, but the app draws headers with the other sorts as if no
  sort was set. In the census, there are 124 manual sorts in 39 workbooks, 17 natural sorts in
  7 workbooks and 16 alphabetic sorts in 7 workbooks. The next merge fixes this.
- **An app sends queries for worksheets that did not plan.** Each such worksheet still gets a
  query module, and its page sends a query that can only fail. The census finds 2,173 such
  worksheets in 236 of 300 apps. The app shows the failure instead of drawing a result. In the
  next merge, the page sends no request for these worksheets and the chart says it is not
  migrated.
- **Seven planned worksheets send a query the service rejects, and two detail tables exceed the
  service's 15 MB result limit.** The service rejects 2 queries for Sankey bars because they
  may hold duplicate rows and 5 for heatmaps because it does not accept the check for the full
  range at run time. The app shows an error instead of drawing a wrong result.
- **A capture of a workbook that reads the clock can be one day behind.** Tableau can return a
  cached result from the day before. The run repeats the comparison or holds the verdict for
  that worksheet. The next merge compares against the capture's own day.
- **Differences in controls are not counted in completion.** This includes the order of a
  control's members, whether it has a search box, its title and what it shows when nothing is
  ticked.
- **Some verification statistics were recomputed.** The run recomputed statistics for
  101 of the 135 verification workbooks. Their shared copies used a statistics program from two
  versions earlier. No test shows that version gives the same statistics. The report marks
  those workbooks; compare query text to account for a worse verdict.

## 2026-12-17: refusals where a result was wrong or unproven, unwired actions named, model columns for blocked worksheets, filter lists judged, styled mark labels, repair commands

What can move when you rerun a workbook, and why. Measured on the tree as merged: the checks, a
census of 300 public workbooks before and after, the eight samples end to end, and public
workbooks rerun against Tableau where a change touches them and a capture exists.

**Fewer worksheets convert: 3,181 of 6,190 (3,243 before): 6 gained in 1 workbook, 68 lost in
12.** Every loss is a refusal: the tool had the worksheet wrong against Tableau, or could not
show that it had it right. Counts of complete apps fall for a second reason, given
[below](#2026-12-17-actions): actions the app does not wire are now named, where they were
silent.

**Refused at plan (68 worksheets).**
- **A parameter that opens on a field's value** (`parameter:fieldDefault`, 54 worksheets in 6
  workbooks). Tableau reads the field when the workbook opens; the file holds only the value
  saved with it, which need not be the same. Every worksheet that reads such a parameter is
  refused until the opening value is computed when the app loads. Where the two values happen to
  agree in the published data, these worksheets were right and are refused all the same: of the
  captured ones, 30 that were right against Tableau are now refused. In the one
  captured workbook where the values differ, 9 worksheets were wrong under the saved value and
  are right under the value Tableau opens on. A scenario step that sets the parameter gives it a
  stated value, and under that state the worksheets plan.
- **Measure Names on one layer and not on another** (`measureNames`, 10 worksheets, 7 of them
  also `multipleTables`). On a dual axis Tableau either fills the named measure on the unnamed
  layer's rows or leaves it blank, and the workbook does not always say which. Where it does not
  (a plain field aggregate with no flag that settles the fill, a named constant beside a
  different formula, an axis-only aggregate that neither reads the named measure nor repeats its
  formula) the worksheet is refused. Two such worksheets were wrong: one left the measure blank
  on 24 rows that Tableau fills, one filled 4 rows that Tableau leaves blank.
- **A table calculation along a field the author sorts alphabetically** (`tableCalcSort`,
  4 worksheets). Tableau runs the calculation in the sort's order, so a descending sort starts a
  running sum from the last member. The tool read no such sort and ran it in the data's order;
  it now reads the sort and refuses. All four were wrong against Tableau.

**Held at run, where the data decides.** These plan, and the query refuses when the staged data
shows the case; a worksheet held at run is counted as blocked at run, never as right or wrong.
- **Text that differs only in case** (`caseVariants`). Under a collation that ignores case
  Tableau counts such spellings as one member and still shows each mark's own spelling; the
  model shows one spelling everywhere. A worksheet that shows text of a column holding such
  variants is held; one that only filters on it plans. The rule looks at the column, not at the
  worksheet's own marks, so it also holds worksheets whose rows happened to match.
- **A table calculation along an unsorted field whose members have aliases.** Tableau orders the
  members by their alias text. Where the alias list cannot settle the order the worksheet is
  refused at plan (`tableCalcTextOrder:alias`); where it could only go wrong for a member the
  data may or may not hold, the query checks and holds (`aliasOrderNeeded`). A top-N filter on a
  field with aliases is refused (`topNFilter:alias`).
- **A table calculation along a dimension placed after a discrete aggregate** on the same shelf
  is refused (`tableCalcOrdering:discreteAggregate`): Tableau orders the marks by the
  aggregate's headers first.
- **A date-time the model cannot hold exactly** (`timeOffGrid`): the model keeps date-times on a
  grid of 1/300 s, and a worksheet that needs the exact value is held where staging counted
  values that round. A truncation computed in staging still plans.

**One worksheet that was wrong is right.** An area chart along a continuous axis with stacking
off in every pane no longer gains rows for pairings of axis value and series that have no data:
Tableau lists 729 rows on one public worksheet, the padded query returned 756.

**What newly plans (6 worksheets).** A condition inside an aggregate may read a parameter with
too many values for a column per value when every part that depends on the row comes through one
column. Five of the six are right against Tableau (in the saved state on this tree, and with the
parameter changed on the change's own build); the sixth is refused at run because some of its
marks have no value of the measure it is sorted by. `MIN`, `MAX` and `ATTR` of a true-or-false
comparison with such a parameter plan the same way; that gains no worksheet in the census yet.
What remains of the old `parameter:rowExpressionInAggregate` is named for what it needs:
`parameter:lodPlacement` or `parameter:rowIterator`.

<a id="2026-12-17-actions"></a>
**Dashboard actions the app does not wire are named.** A source that is drawn lists, as an
omission, each action on it that the app does not perform, named for why: a highlight, URL, set
or navigation action, or a filter or parameter action that fires on hover, from the tooltip
menu, or whose activation the workbook does not write. Until now such an action was simply
absent, and the app counted as complete. A click still fires every action the app does wire.

| Reason | Actions | Workbooks | Omissions on drawn sources |
|---|---:|---:|---:|
| `highlightAction` | 184 | 89 | 594 |
| `urlAction` | 61 | 32 | 203 |
| `setAction` | 38 | 8 | 58 |
| `activationHover` | 13 | 8 | 17 |
| `activationNotWritten` | 9 | 7 | 26 |

So **complete apps read 49 of 300 (66 before)**: 17 apps are complete but for actions of these
kinds (9 lack only highlight actions, 3 only URL actions, 2 only set actions, 1 only hover, 2 two
kinds). Workbooks that plan every worksheet read 33 (34 before) and wholly migrated workbooks 17
(22 before), for the two reasons together. Highlight actions are being built first.

**The data model.**
- **Columns for the worksheets a run leaves undone.** The model carries, hidden, the staged
  columns a blocked worksheet reads, so whoever finishes it queries the deployed model instead
  of rebuilding it. The worksheet's remainder says whether its data is complete and names any
  column still missing and why. `--finishing-columns none` leaves them out. On the largest
  sample the model grows from 26 to 33 columns, with derive time and storage unchanged within
  noise.
- **Two data sources over one extract** each get their own model table, where the second
  overwrote the first and the model failed to deploy (2 public workbooks with 76 planned
  worksheets). One of the two is rerun here: its model deploys and the 12
  worksheets judged right before are right.
- **Staging counts what the rules above need** (text that is not plain ASCII, spellings that
  differ only in case, date-times off the model's grid). A check that needs a count the staged
  copy does not have says `statistics:missing`; stage the workbook again to get it.

**Filter controls: what they list is judged.**
- `oracle capture` reads each filter's list of values by default, on every sheet a scenario
  visits (`--no-domains` turns it off). A run compares a control's query with the list on
  Tableau's own page of the worksheet, or with the captured list where there is no page. A
  difference fails the run, apart from the value gate. With no captured list the check is not
  evaluated (`domainsNotCaptured`, `filtersNotCaptured`), never passed: **recapture to have
  controls judged.**
- Known: the list of a control that shows only relevant values, under a context filter, can
  still differ from Tableau's.

**Captures and gates.**
- Tableau's rendered view records header bands, the boxes of field labels, each zone's content
  box, and the images of custom shape marks. No gate reads the bands or the shapes yet.
- The probe measures panes, axes and marks where they are drawn, the view's padding included;
  the rendered comparison no longer reads charts a few pixels up and left of where they are.
- G4c counts a colour as present when the other side paints enough pixels of it, whatever its
  cluster is called, and lists those pixels. In panes of text it reports thin strokes as
  `textWeight` and no longer counts parts of letters as point markers.
- A truth row records the rules that judged it; `fleet truth --stale` marks a row judged under
  other rules. `cargo xtask census changed` lists the worksheets whose plan or query text moves
  between two censuses and says whether a capture exists that can judge each: every such
  worksheet with a capture is now rerun against Tableau before a change merges.

**Drawing.**
- **Mark labels carry the workbook's styles**: font, size, weight, italics and colour, on the
  whole label or on parts of it, at the label's own position. G4a compares the declared styles.
  Known: a size the workbook gives in points is drawn at that many pixels, about a quarter
  smaller than Tableau draws it (fixed in the next change); underline is not drawn; a label of
  several lines is not always aligned as Tableau aligns it.
- A chart's panes and axes reach the edge of its zone's own padding, and an axis is drawn at the
  size the worksheet stores: on captured views 50 of 51 stored sizes on 41 workbooks match to
  the pixel.
- Column headers are drawn in the band the worksheet stores, 20 px by default, one band per
  nested level, above text tables and heat maps too. A heat map's horizontal cell borders fall
  on one row of pixels.

**Runs, repair and reports.**
- **`rayfin-migrate repair`** hands what a run left undone to a coding agent of your choosing,
  one bounded item at a time; the tool itself calls no model. `repair list` groups what remains
  (failed checks, missing queries, placeholders, states not served, gates not evaluated) and
  says what can be fixed in the app. `repair brief` gives one item: its differences, the files
  and tests that pin it, the worksheet's definition from the workbook (literal values can be
  redacted), and the command that checks it. `repair check` rechecks the pages an edit reaches
  with the program that made the run, compares a query's rows with Tableau's, and reports what
  passes and what regresses. See
  [Finishing with an agent](docs/user/finishing-with-an-agent.md).
- A run cut off before its scorecard reads `did not finish`: repair does not read it, a batch
  does not reuse it, and the portfolio counts it apart from runs that finish and fail.
- A notebook job whose wait fails is looked at again: the run reports its outcome if it ended,
  and otherwise cancels it and waits; where it cannot confirm the end it names the job and says
  how to stop it.

**Behind `--experimental-maps`.** Selecting marks on a map drives filter and parameter actions.
A layer draws points from `MAKEPOINT` of two data columns and lines from `MAKELINE` between two
such points, where the rows are supplied (drawing only: such calculations are not yet planned).
Adjoining areas share one simplified border; a map on supplied coordinates has an inner frame; a
centred symbol label is drawn over its mark in a contrasting colour. Captures record positions
on the ground and fit the map's projection. G4c counts marks layer by layer; scale, extent and
point positions are measured and reported, not yet passed or failed (`calibrating`).

**Checks.** Format; lint with warnings denied; 2,090 Rust tests pass with the corpus and the
captures required (none fails, 41 are ignored); the TypeScript packages' type check, lint, 625
tests and build; the component library's export surface is recorded.

**The eight samples.** The value gate is unchanged: 96 right, none wrong, 8 not judged, of 104
ready. Against the same Tableau captures as the last merge the truth table reads 81 pass, 3 fail,
12 with tooltips not judged and 8 not judged, and 565 of 592 compared tooltips agree, all as
before. Failing checks of the rendered comparison fall from 203 to 187 with fixtures and from 191
to 176 on the deployed model; the layout gate's 19 and 33 are unchanged. **Eleven checks fail that
passed before, all from styled mark labels.** On five zones, in both modes, a label whose size
the workbook gives in points is drawn at that many pixels; the comparison sees it now because the
label's colour is right where it was wrong. On one worksheet a two-line label that Tableau aligns
left is drawn plain, and G4a with fixtures goes from not evaluable to fail on that sample. The
samples' rendered views were captured again for the new evidence; against them the truth table
reads 86 pass, 1 fail, 9 with tooltips not judged and 8 not judged, and 580 of 604 compared
tooltips agree. Later entries compare with that run.

**Rerun against Tableau.** Eighteen public workbooks that this change touches and that have a
capture, rerun on the tree as merged (966 worksheets): **385 are right and none is wrong.**
- Of the worksheets that were right, 367 are right again and 35 are refused: 30 by the parameter
  rule; 4 at run by the check on a sort measure's ties (a table calculation along a field with
  aliases used the stored text to break ties, which is not Tableau's order; ordering by the alias
  text comes next); 1 held by the case-variants rule.
- Of 6 that were wrong, 1 is right, 2 are refused at plan and 3 are held at run. The four table
  calculations along an alphabetic sort, found wrong on a rerun of the previous merge, are
  refused.
- 17 are judged for the first time and are right.
- Every worksheet whose own query changes (22) or that newly plans (6) is among them: 17 are
  right, 6 are refused at run (5 by the tie check, 1 by the service's memory limit, as before),
  1 is held at run, and 4 cannot be judged because the worksheet is empty in Tableau.
- 118 more change only in the combined request they are fetched with (a neighbouring worksheet
  left it; their own query is the same): 83 are right, 32 cannot be judged (31 the app does not
  draw, 1 empty in Tableau), and 3 are in a workbook with no capture.

**If you compare plan output across this change:** 22 existing worksheet query texts differ, in
4 of the 300 workbooks, with 29 request texts and 4 fused texts; each is traced to a change
above. Fingerprints of drawing change (vocabulary 9), so rows judged before this change read as
stale until rerun. Staged copies need their counts taken again (one short job per workbook).

**Known, for the next change:**
- A mark label's size given in points is drawn at that many pixels, about a quarter smaller
  than Tableau draws it. Fixed in the next change.
- Four worksheets that were right are refused at run by the tie check (above). Ordering members
  by their alias text is built and being judged.
- The 54 worksheets refused as `parameter:fieldDefault` wait for the opening value to be computed
  when the app loads; that is built and proven on one workbook.
- The case-variants rule looks at the column, so it holds a worksheet whose own marks have no
  variants (1 that was right, in the reruns).
- No gate compares the text a mark label shows with Tableau's. One card on a sample writes a
  custom number format wrongly (misplaced sign and scale suffix instead of a negative abbreviated
  value) and passes every gate.
  The format is fixed next; a check of label text is being designed.
- A descending alphabetic sort is read, and its headers are still drawn ascending.
- On the public workbooks rerun here, 668 of 1,254 compared tooltips agree, against 580 of 604
  on the samples: tooltips are where public workbooks differ most, and a worksheet whose tooltip
  differs fails the truth table with its numbers right.
- Layers at one grain (`layerCopies`), the largest single blocker, are unchanged; the rule read
  from captured worksheets is judged and comes next.
- Not rerun for want of a capture: 3 worksheets of one workbook whose combined request changed.

## 2026-12-16: parameters in aggregates, text extremes, `DATEPARSE` names, what a filter control lists, legends

What can move when you rerun a workbook, and why. Measured on the tree as merged: the checks, a
census of 300 public workbooks before and after, the eight samples end to end, and public
workbooks rerun against Tableau where a change touches them and a capture exists.

**More worksheets convert: 3,243 of 6,190 (3,171 before): 72 gained in 13 workbooks, none lost.**
- **A parameter inside an aggregate**, where the parameter has too many values for a column per
  value (42 worksheets). Two forms plan: the expression rewritten to the form computed at query
  time, and a constant factor taken out of `SUM` or `AVG` (`x * k`, `x / k`, `-x`; a divisor of
  zero gives no value, as in Tableau). A table calculation sorted by a measure with a parameter
  condition no longer fails as `spark:emit`: that was a defect, and it accounts for 19 of the 42.
  The two forms pass against Tableau on every captured worksheet that has them; the 19, and a
  factor inside a table calculation, are planned and not yet run against Tableau.
- **A `FIXED` `MIN` or `MAX` of text** (19 worksheets). The derive step adds one flag column per
  such calculation; a query refuses at run (`textExtremeUndecided`, counted as blocked at run,
  never as a pass or a failure) when a partition of the staged data holds more than one text. The
  check reads the whole table, not only the rows the view keeps. One of the 19 has been run on
  its data and passes the check; the other 18 are in one workbook not yet run.
- **`DATEPARSE` with month names, quarter names and the 12-hour clock** (8 worksheets), read as
  Tableau's extract engine reads them, in English (United States) and English (United Kingdom).
  Other locales stay blocked. A `DATEPARSE` of a four-digit year changes its query text and not
  its result.
- **A comparison of an aggregate between the query and the derive step** is refused only for the
  values that feed the compared number (2 worksheets).
- **`showEmpty`** is refused only where discrete headers cross (on both shelves, or crossed on
  one); a nest on one shelf converts. The worksheet the last change refused though it was right
  plans again, and its numbers match Tableau's on rerun.
- **An area chart beside a table calculation, a measure filter, a computed dimension or missing
  values shown** plans without padding, with a check at run that every series has a value at
  every point of its axis; where one does not, the worksheet is blocked at run
  (`areaPaddingNeeded`). Beside a continuous field on the marks card it is refused at plan time
  (`areaPadding`).

**Two worksheets that were wrong against Tableau are right**, each confirmed by a rerun against
Tableau.
- A chart with an unnamed layer drawing an aggregate calculation on its axis lists the named
  measure on that layer's rows (it returned an empty column there).
- An area chart split by a colour along a continuous axis lists every pairing of axis value and
  colour, as Tableau does; the added rows hold no value.

**What a filter control lists.**
- A control lists what its dashboard zone says, else what its card says, else every value of the
  data. The filter's own setting is no longer read: in the five captured cases where it alone
  spoke and the two lists differ, Tableau's page showed every value. In the census, 89 controls
  in 22 workbooks change from relevant values to every value, 177 in 12 are marked as taking the
  default, and one is now refused because its zone names a cascading listing. No worksheet's
  query changes.
- Lists and sliders are drawn with that listing, so fewer controls count as unfinished:
  `filterControlDomain` falls from 290 controls in 56 workbooks to 193 in 38. With the legends
  below, complete apps rise from 53 to 66 of 300, and wholly migrated workbooks read 22 of 300
  (20 before).
- `migrate data --domains --evidence` judges a list or a slider against what its worksheet's page
  shows. A slider over relevant values with no page to compare with is not evaluable
  (`relevantSliderUnmeasured`), never passed.
- Not measured: which authoring action writes the zone's setting and which the card's (read from
  the files, not seen in Tableau); and a control shown only on a worksheet's own page whose card
  names a listing other than every value.

**Captures: recapture to get the new evidence.**
- Every single-value slider's label at each stop (`controls[].stops`), read by stepping the
  slider: about 13 s per slider; `--slider-stops 0` turns it off. A capture under `--time-limit`
  keeps its evidence when stepping runs long, and a slider it did not step says so.
- A hover in a donut's hole is tagged, and the tooltip gate leaves it unjudged. A selection that
  reads back none of its marks fails its zone (`noMatch`) where it passed silently.
- G4a no longer counts a mark or a label no viewer can see (transparent, or covered by an element
  that is not the component library's); a mark the workbook itself draws transparent still
  counts. On the eight samples no G4a outcome changes in this merge.
- G4c differences say which side has what differs (`direction`); G4b zones name their worksheet,
  and a placeholder names what blocks it (`blockedBy`). A capture taken before these fields reads
  as before.

**Drawing.**
- Size, shape and continuous colour legends are drawn where placeholders stood. A worksheet tab
  is drawn at the size of the window it is compared with.
- Grid lines, dividers, dashed and dotted lines, the clean theme's pane border and the table fill
  follow the workbook. Pies are sized as Tableau sizes them, and a donut's hole no longer covers
  its ring. A mark's labels are drawn opaque whatever the mark's opacity.
- A chart drawn only with circles that no field sizes pads its automatic axis by the circles'
  radius, as Tableau does, and can gain the last tick Tableau shows. A vertical number axis
  draws its top and bottom labels inside the axis. Inside discrete panes, a synchronised dual
  axis is drawn once per row or column of panes.

**Runs and reports.**
- When Tableau's rendered view is still being taken, a run whose capture has a field the
  layer-null rule flags waits for the view before building the fixture, so the fixture, G4a, the
  live-data check and G1 judge on the same view. Rerunning once the view has arrived is no longer
  needed.
- A batch run that stops before its scorecard is not given the earlier run's scorecard.
- The portfolio summary shows how many failed checks of the modules gate are states a module does
  not serve (on the samples all 205), and names the unit it counts for G4b (a check is a gate, a
  mode, a subject and a kind of failure).
- A worksheet blocked as `unstagedSource` names why: `unstagedSource:tde` (an extract in the
  older `.tde` format: refresh or upgrade it in Tableau 10.5 or later, save the packaged workbook
  and run again), `:noMetadata`, `:notExtract` or `:other`. In the census all 128 such worksheets
  hold an extract the tool cannot read; none is a live or a published source.
- A debug build (`cargo build` without `--release`) no longer stops while planning workbooks
  whose worksheets read a calculated field of a related table.
- `rayfin-migrate --help` says what the project is: personal and unofficial.

**Behind `--experimental-maps`.** G4a compares each layer of a map with its own rows and tooltip
lines, and a dual-axis map's generated dashboard test no longer fails G6.

**The eight samples.** The value gate is unchanged: 96 right, none wrong, 8 not judged, of 104
ready; the truth table reads 81 pass, 3 fail, 12 with tooltips not judged and 8 not judged, and
565 of 592 compared tooltips agree, all as before. No gate's outcome is worse on any sample, and
one sample now passes the rendered comparison in both modes. Failing checks of the rendered
comparison fall from 213 to 203 with fixtures and from 196 to 191 on the deployed model; of the
layout gate from 48 to 19 and from 62 to 33 (27 filter controls on one sample are drawn). **Some
checks fail that passed before, and the old passes were false**: on three timelines of one sample
the app passed on grid lines Tableau does not draw; on one worksheet of another a divider of the
right colour is read as missing beside a donut whose size differs; and on two single-value cards
a difference in the label's weight is now measured where the check could not run.

**Rerun against Tableau.** Five public workbooks that this change touches and that have a capture
(202 worksheets): 124 are right, none is wrong, one is not judged; no worksheet that was right is
wrong or newly blocked; two that were wrong are right and one that was refused is right. Among
them are 6 of the 8 padded area charts, the unpadded one with its check, and one of the two that
fill the named measure.

**If you compare plan output across this change:** 20 existing worksheet query texts differ, in 8
of the 300 workbooks: 9 take the new form for a four-digit year, 8 are padded area charts, 2 fill
the named measure, and 1 gains the check for an unpadded area chart. The blocker `unstagedSource`
carries a member on 128 worksheets. Fingerprints of drawing change (vocabulary 8), so rows judged
before this change read as stale until rerun.

**Known, for the next change:**
- Not yet run against Tableau, because no capture of their workbook exists yet: the 9 query
  texts with the new four-digit-year form, 2 of the 8 padded area charts, 1 of the 2 worksheets
  that fill the named measure, and the worksheets named above as planned and not yet run.
- Two worksheets known to be wrong against Tableau: one shows a member in one spelling where
  Tableau shows each row's own (the fix waits for the next rebuild of derived columns); one is
  under investigation.
- Layers at one grain (`layerCopies`), the largest single blocker, are unchanged; a rule read
  from captured worksheets is in review.
- The rendered comparison measures charts a few pixels up and left of where they are drawn; a
  fix is in review, and position checks can move with it.

## 2026-12-15: contributor documents, the public backlog and an evidence check

**No result changes for someone who reruns.** This merge changes documents and the checks a pull
request runs; no code the tool runs has changed.

- **What the project is**, at the top of the [README](README.md) and of the
  [kit's README](packages/kit/README.md): a personal, unofficial project, not a Microsoft product.
- **For contributors:** [CONTRIBUTING.md](CONTRIBUTING.md) (a rule is accepted on evidence of what
  Tableau does; working with AI agents; how a pull request lands), [SECURITY.md](SECURITY.md),
  issue forms, a pull request template and `.github/CODEOWNERS`.
- **The public backlog**, [docs/backlog.md](docs/backlog.md): what is left, ranked by what each
  item frees in the census of 300 public workbooks, with what a fix must show.
- **An evidence check on pull requests** (`.github/workflows/pr-evidence.yml`): it reads the
  description and the list of changed files, never the pull request's code, and fails when the
  evidence a code change needs is missing. The actions of every workflow are pinned by commit.
- **Sources:** the README and the [roadmap](docs/roadmap.md) say what supporting a source means,
  and [docs/sources/power-bi.md](docs/sources/power-bi.md) proposes Power BI reports as a source (a
  proposal; nothing is built).
- **The user documents** date their figures by date and tree rather than by commits, which are
  not published; [limits](docs/user/limits.md), [blockers](docs/user/blockers.md) and
  [the plan](docs/user/plan.md) give the figures of the merge before this one where they were
  measured again, and date the rest. `AGENTS.md` describes the workflow as it is.

## 2026-12-15: tooltips, click actions, text ranges, layers and a stricter report

What can move when you rerun a workbook, and why. Measured on the tree as merged: the checks, a
census of 300 public workbooks before and after, the eight samples end to end, and public
workbooks rerun against Tableau where a change touches them.

**More worksheets convert: 3,171 of 6,190 (3,028 before): 148 gained, five now refused.**
- The month-and-year date part; `%` and `STR` of a number that is whole by construction; `MIN` and
  `MAX` of text by the column's collation; a measure used only to sort; layers that share a
  measure or a table calculation; a dual-axis trend whose layers draw different measures.
- **A range of text members under a binary collation** compares by code point, as Tableau does
  (the model compared without case). A range under a case-insensitive collation plans as before.
  One gap is stated in [limits](docs/user/limits.md): a member at a range's edge whose order
  differs between the two engines is not measured; a run against Tableau's data catches it.
- **Two data sources whose tables share a name** (two extracts' `Sheet1`) no longer fail at the
  model build: the second table's name carries its data source.
- **Refused by name, where they planned before (five worksheets in four workbooks):** a worksheet
  that shows empty rows across two headers (`showEmpty`: two of the three were wrong; the third
  was right and the refusal is wider than it needs to be, narrowed in the next change), and a
  layout of layers Tableau's data has never been captured for (`layerCopies`).

**Tooltips: far fewer failures.** The comparison is now mark by mark. On the eight samples 565
of 592 compared tooltips agree (244 of 524 before), and the truth table reads 81 pass, 3 fail
(each on a tooltip), 12 with tooltips not judged and 8 not judged (before: 46 pass, 32 fail, 18
with tooltips not judged, 8 not judged). The value gate is unchanged in meaning: 96 right, none
wrong, 8 not judged, of 104 ready. Tabbed tooltip lines are drawn as aligned cells; a member's
alias, Tableau's automatic percent and `True`/`False` are shown as Tableau shows them.

**The report is stricter in two places; the generated app is not different there.**
- **A filter control that lists only the members its saved states name counts as unfinished**
  (`filterControlDomain`). Complete apps fall from 58 to 53 and wholly migrated workbooks
  read 20 of 300 (19 before) for that reason and the gains above together; on one sample 27
  controls are now named. The controls are emitted as before.
- **A value Tableau's exported rows leave empty on a layer** is accepted only where Tableau's own
  hover shows it; otherwise the worksheet is not judged (`layerNullUnconfirmed`), never passed.

**Click actions are generated code.** An app's actions live in `state/actions.ts`, and the
scenario gate clicks the app's marks as the capture did. A step Tableau refused or that matched no
mark is counted apart as "not a scenario". A pass now records how much it shows: values that
vary, a constant, a single row, or keys only.

**Runs.** A failed retake of rendered evidence keeps the evidence it was to replace, and a kept
capture is judged with hovers of its own view only. A model refresh answered with a server error
is sent again. A worksheet planned before the data path stopped is blocked at run, not lost. A
Node version the generated app cannot use is named before anything is installed. The scorecard
records each rendered page's time. `fleet run --only` no longer shrinks the portfolio file.

**Drawing.** Bars of one discrete field take Tableau's Standard widths where the page chooses no
fit; bars on a band nested in a header get one cell per combination present. Behind the maps
switch: a basemap from the app's own files, and each layer's tooltip.

**If you compare plan output across this change:** 121 existing query texts differ, in 40 of the
300 workbooks. A computed dimension keeps only values that have rows; layers that share a measure list it on
every layer's rows; two worksheets whose names differ only in characters outside ASCII no longer
write the same query file (the second is numbered); ranked text ranges change form. Fingerprints of drawing change (vocabulary 7), so rows judged before
this change read as stale until rerun.

**Known, for the next change:**
- The `showEmpty` refusal narrowed to headers on both shelves.
- Two worksheets known to be wrong against Tableau (a count in one census workbook and a fleet
  table), each
  with a fix in review.
- A debug build (`cargo build` without `--release`) panics while planning some workbooks whose
  tables are related; a release build plans them. Build with `--release` until it is fixed.

## 2026-12-15: one entry per merge from here on

Entries before this one summarise a private development tree in larger steps. From here on each
merge to `main` of that tree gets an entry in this file.

The tree of 2026-12-15. What it changed against the tree of 2026-12-14, for a reader of results:

- **A census of your own workbooks is two commands**, offline, reading the files where they are:
  `cargo xtask census run --from <folder> --dir <output dir> --cli <path to rayfin-migrate>`,
  then `cargo xtask census report --dir <output dir>`
  ([getting started](docs/user/getting-started.md)).
- **A tooltip that differs from Tableau's now fails its worksheet.** "Fail" in the truth table
  used to mean wrong numbers; it now also means a tooltip that differs, with the numbers right.
  The value gate's own count is still printed and unchanged in meaning. On the 8 samples the
  truth table reads 46 pass, 32 fail (every one on a tooltip), 18 with tooltips not judged and 8
  not judged, where the value gate finds 96 right, none wrong and 8 not judged.
- **Worksheets published only as a tab are drawn as pages of the app, and counted.** The census
  counts 6,190 worksheets (5,784 before) and plans 3,028 of them; 19 of 300 workbooks are wholly
  migrated as planned (16 before); 58 apps are complete (62 before, because a tab page with a
  placeholder now makes its app incomplete).
- **A run without Tableau evidence reads "passed, not fully evaluated"** (exit code 5), no longer
  "passed". A worksheet whose data in Tableau is empty is not judged, never a pass.
- **A calculation addressed "by cell" takes its total inside the cell.** Before, each mark's
  share of itself was computed, 100 on every row.
- `rayfin-migrate --version` names the commit the binary was built from, and each scorecard
  records it. A failed retake of a Tableau data capture keeps the capture it was to replace.
