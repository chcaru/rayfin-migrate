# @rayfin-migrate/kit

rayfin-migrate is a personal, unofficial project by Chris Caruso, who works at Microsoft as the
product owner of Rayfin. It is MIT-licensed. It is not a Microsoft product or release, it is not
supported by Microsoft, and it does not speak for Microsoft. It is not affiliated with, sponsored
by or endorsed by Salesforce or Tableau. Microsoft Fabric, Power BI and Rayfin are Microsoft's
names and trademarks; Tableau and Salesforce are Salesforce's. They are named here only to say what
the tool writes and what it reads.

The component library of the apps that rayfin-migrate generates from Tableau workbooks. A generated
app is ordinary React and TypeScript that composes these components; this document is the reference
for writing and changing that code by hand.

Everything renders under a strict content security policy (`script-src 'self'`, no `unsafe-eval`):
charts are compiled to Vega-Lite, then to Vega, and evaluated by Vega's expression interpreter.

## Contents

- [Layers](#layers)
- [Data: queries and fields](#data-queries-and-fields)
- [Charts: the grammar](#charts-the-grammar)
  - [Chart](#chart), [ScrollingTable](#scrollingtable), [Layer](#layer), [Axis](#axis), [Header](#header), [ReferenceLine and ReferenceBand](#referenceline-and-referenceband), [Divider](#divider)
  - [Scales](#scales), [Nulls and empty data](#nulls-and-empty-data), [Templates](#templates-labels-and-tooltips), [Formats](#formats)
  - [Selection and highlight](#selection-and-highlight)
  - [Tableau shelf constructs and how they compile](#tableau-shelf-constructs-and-how-they-compile)
- [Legends](#legends)
- [Dashboard and Zone](#dashboard-and-zone)
- [TextBlock, ImageZone, KpiCard](#textblock-imagezone-kpicard)
- [Navigation: routing and buttons](#navigation-routing-and-buttons)
- [Reset](#reset)
- [VegaChart (raw Vega-Lite)](#vegachart-raw-vega-lite)
- [The probe](#the-probe)
- [Not supported yet](#not-supported-yet)

## Layers

| Layer | Components | Use |
| --- | --- | --- |
| Primitives | `Dashboard`, `Zone`, `VegaChart`, `TextBlock`, `ImageZone`, `NavigationButton`, `ShowHideButton`, `ColorLegend`, `SizeLegend`, `ShapeLegend` | Can express anything; `VegaChart` takes a raw Vega-Lite spec. |
| Chart grammar | `Chart` with `Layer`, `Axis`, `Header`, `ReferenceLine`, `ReferenceBand`, `Divider` | Tableau's shelf model as readable props; compiles to Vega-Lite. The default for every worksheet. |
| Composites | `KpiCard`, `ValueCard`, `ScrollingTable` | Recognized patterns built on the primitives and the grammar. |

Data comes from `defineQuery` modules (DAX text plus typed fields) and the `useQuery` hook.
`QueryProvider`, around the app's pages, also draws the [Reset](#reset) button.

## Data: queries and fields

A query module defines the DAX text, the parameter slots, and the result fields. Each field gets a
typed reference that charts use instead of strings.

```ts
import { daxLiteral, defineQuery, formats } from '@rayfin-migrate/kit';
import text from './revenue-by-region.dax?raw';

export const revenueByRegion = defineQuery({
  name: 'revenue-by-region',
  text,
  slots: (params: { channel: string }) => ({ channel: daxLiteral.string(params.channel) }),
  fields: {
    region: { column: 'Sales[Region]', type: 'string', title: 'Region' },
    revenue: { column: '[Revenue]', type: 'number', title: 'Revenue', format: formats.currency },
  },
});

const { region, revenue } = revenueByRegion.fields; // Field<'region', 'string'>, Field<'revenue', 'number'>
```

`FieldSpec`: `column` (result column name), `type` (`string` | `number` | `date`), `role`
(default `measure` for numbers, `dimension` otherwise), `title` (default the key), `format`
(default the type's, see [Formats](#formats)).

A `Field` is used on a shelf or channel as a **pill**, with its kind given explicitly, as the pill
colour is in Tableau and independently of the data type:

- `region.discrete`: headers or a categorical scale (blue pill).
- `revenue.continuous`: an axis or a continuous scale (green pill). Text fields cannot be continuous.

`field(name, type, options)` makes a field reference outside a query (tests, computed columns).
`useQuery(query, params)` (or `useQuery(query)` for a query without parameters) returns `{ status: 'loading' }`, `{ status: 'success', rows }` or `{ status: 'error', error }`.

## Charts: the grammar

```tsx
import { Axis, Chart, formats, Header, Layer, text } from '@rayfin-migrate/kit';

<Chart id="revenue-by-region" title="Revenue by region" data={rows} columns={[region.discrete]} rows={[revenue.continuous]} onSelect={setHighlight} selected={highlight}>
  <Layer mark="bar" color="#4e79a7" tooltip={text`${region}: ${revenue}`} />
  <Header field={region} title={null} labelAngle={0} />
  <Axis field={revenue} format={formats.currencyCompact} />
</Chart>
```

The children are descriptors (they render nothing). `Chart` reads them into a `ChartDescription`,
compiles it with `compileGrammar` (a pure function: description, rows and size to a Vega-Lite spec
plus one dataset named `rows`), and renders the spec. The compiled spec is deterministic: the same
description, rows and size give the same spec byte for byte.

Nothing is left to a library default where Tableau stores a choice: member orders, scale domains,
stacking and its order, axis ranges, formats and colors are props. The defaults that do exist are
listed per prop below.

### Chart

| Prop | Type | Default | Meaning |
| --- | --- | --- | --- |
| `id` | `string` | required | Stable id; the probe reports the chart under it. |
| `data` | `readonly Row[]` | required | The query's rows, in query order (the default member order). |
| `rows`, `columns` | `ShelfItem[]` | `[]` | The shelves: discrete pills first (outer to inner), then continuous pills or one `dualAxis(...)`. |
| `title` | `string \| readonly Paragraph[]` | none | Chart title, drawn above the plot: a string in the text style of `TextBlock` (10pt, `#333333`), or paragraphs of styled runs as for `TextBlock`. The plot gets the height left below it. |
| `omission` | `string` | none | What Tableau shows and this chart does not, in the app's words; see below. |
| `selectBy` | `Field[]` | discrete shelf dimensions, then color, size, shape, detail fields | Fields a selected mark reports. |
| `onSelect` | `(s: Selection) => void` | none | Selection callback, see [Selection](#selection-and-highlight). |
| `selected` | `Selection` | own selection | Controlled highlight. |
| `background` | `string` | white | The fill behind the table (headers, axes, panes; not the title), a CSS colour: the worksheet's shading, `transparent` for Tableau's "None". The probe's marks render keeps it, as Tableau's mark canvases keep the sheet's fill. |
| `paneBorder` | `string` | none | A 1 px line round each pane (each cell of a table of panes), a CSS colour: Tableau draws `#d7d7d7` under its clean theme, nothing under its default. |
| `width`, `height` | `number` | the enclosing `Zone`'s inner size, else 400 × 300 | Total size in px. |
| `className` | `string` | none | On the container. |

Sizing: for a single pane the spec uses Vega-Lite's `fit`
autosize. For faceted and multi-pane charts the cell size is computed, rendered headless and
measured, and corrected up to three times; the result is the same on every render at the same
size. A drawing with several columns that is still more than 1 px too wide at 20 px per column is
compiled again without the spacing between columns, in whole-pixel cells, with horizontal column
headers cut to fit; the old drawing stays if none fits. Cells that end wider than 20 px are not narrowed
further, so such a chart can stay wider than its zone. A wide table has no sideways scrolling. The
drawing check (G4a) reads `plots` from rendered evidence and reports panes more than 2 px past the left
or right edge of the room inside a zone's frame. It does not judge the upper or lower edges, column
headers or axis text. The rectangle takes in row header bands that show their field's name; without
panes it is the whole drawing.

Mark budget: a chart draws at most `MARK_BUDGET` (10,000) marks. A chart whose rows would draw
more (a mark per row per layer, times the measures when Measure Values folds a row) draws its first
rows within the budget and says so in an element marked `data-rfm-omission` ("Draws the first N of
M rows"); the probe reports `window: { by: 'rows', first: 0, shown, total }`. Every mark and row
header is a node of the page: under jsdom 50,000 bars with a header each take minutes, so the
generated page tests could not draw a larger chart. The assembler records the omission in the
sheet's `omissions`, so the app is not complete.

Rows without a tile: when a `tile` layer has rows whose `size` is not a finite number above zero, the
chart leaves a line of 16 px below its tiles and says there how many ("3 rows have no tile: a tile
needs a value above zero"), in an element marked `data-rfm-omission`. The drawing is that much lower,
so a name that fitted can be cut or left out. The rule is the warning's; the count covers the
layer's rows within the mark budget, not rows that the query left out. With Measure Values as the
`size`, each member of a row counts as a row. A row of `unpivotedMeasures` that names no member has
no tile either; if its value is above zero, only the warning counts it. The line is part of the
chart's description, so that a screen reader can read it out. A narrow chart cuts the sentence with
an ellipsis. A chart with less than about 35 px below its title is too low for both: the line covers
part or all of the tiles. With 17 px or less the tiles are a strip of 1 px at or below the chart's
lower edge; with less than 16 px the line also covers part of the title. The line is never higher
than the chart, so a chart lower than about 12 px cuts its text from below, and under about 10 px
the number cannot be read. Without such rows there is no line, and the tiles have the whole height
below the title.

What the app leaves out: a chart with an `omission` has a mark of 16 px, the letter i in a circle,
over the top right corner of its plot, under the title. The assembler writes the prop when a chart
is drawn without a reference line. The mark takes no room from the plot and covers what the plot
draws in that corner. It opens the words on hover, keyboard focus or tap in a box no wider than
the chart. Escape closes the box while the mark has focus. A screen reader can read the words
as the mark's accessible name and as part of the chart's description. A plot lower or narrower
than 16 px has no mark, only the description. Either way the words are the value of
`data-rfm-omission` on the element. A chart that fails has neither.

### ScrollingTable

A `Chart` whose rows scroll as Tableau scrolls a sheet sized standard or to its width: the same
props, plus `rowHeight` (default `DEFAULT_ROW_HEIGHT`, 21 px: assumed, not measured against
Tableau). When every row fits it renders exactly a `Chart`. Otherwise it shows the rows that fit
the height (less the column headers, axes and title), each row header combination at the fixed
row height (it can be lower in the last window, down to one line of text), with a vertical scroll bar,
and draws only the rows in view, so what it draws does not grow with the rows. The rows shelf must
be discrete fields only (a folded Measure Names
on rows multiplies the lines a row draws). The probe reports the rows in view as
`window: { by: 'headers', first, shown, total }` (row header combinations, in header order), and
the scroll position is the element marked `data-rfm-scroll`.

Automatic number text and continuous mark colour and size use the whole filtered view, while
automatic positional axis ranges still follow the visible window.
A scrolling table with Measure Names as its outermost row header keeps the earlier rule for
automatic decimals: there a window can hold one measure alone, and its decimals were then that
measure's own.

Errors: a draw that fails is not thrown, whether the description is invalid (for example a text layer
without a label), a map's outlines do not load or Vega logs an error. Where the plot would be, the chart
shows "This chart could not be drawn." and the error's message, in an element with `role="alert"` marked
`data-rfm-failure`, until a draw succeeds. The chart's own element has `data-rfm-error="<message>"` and the
probe reports `status: 'error'`. To hide the text, add this rule to the app's stylesheet:
`[data-rfm-failure] { display: none !important; }`
Approximations are reported as warnings (probe `warnings`).

Fonts: a chart measures its text (axis widths, titles, label runs) when it is laid out, so it is
laid out once the faces the document declares have loaded (`document.fonts`), waiting at most
3 s and staying `pending` meanwhile. A face still missing then is drawn with the
fallback and named in a warning; if it arrives later the chart is laid out again, and the probe
reports only the second layout. `VegaChart` does the same; a map measures no text and does not wait.

### Layer

One marks card: Tableau's "All" card, or the card of one measure.

| Prop | Type | Default | Meaning |
| --- | --- | --- | --- |
| `mark` | `'bar' \| 'line' \| 'area' \| 'circle' \| 'square' \| 'text' \| 'pie' \| 'gantt' \| 'shape' \| 'polygon' \| 'tile'` | required | Always resolved; there is no automatic mark. A `polygon` fills the shape through its points (one per cell and detail member) and takes no size. A `tile` fills the pane with one rectangle for each of its rows whose `size` is a finite number above zero, its area that size's share of their sum; its other rows have no tile; a warning and a line below the tiles count them (for one exception see "Rows without a tile" above). It takes a continuous `size` field without a scale, nothing on rows and columns, no second layer and no label template. Its label is one line, cut at the tile's right edge, and left out where the tile's width or height less 8 px is below the label's font size. |
| `measure` | `Field` | none | The pane(s) this card draws: a continuous field of a shelf or one side of a dual axis. Without it the layer draws every pane that has no layer of its own. |
| `color` | `FieldUse \| ColorScale \| string` | `#4e79a7` (`DEFAULT_MARK_COLOR`); text marks use `labelStyle.color` | A field (default scale), a [scale](#scales), or one fixed color. |
| `size` | `FieldUse \| SizeScale \| number` | per mark | A field, a scale, or one fixed size. Units: area in px² for circle, square and shape; thickness in px for bar, Gantt, line and area; font size in px for text; for pie, the diameter as a share of the cell's shorter side (Tableau's mark size halved), the whole side by default. For `gantt`, the continuous field giving the bar length. For `tile`, the continuous field giving the area. |
| `shape` | `FieldUse \| ShapeScale \| string` | `circle` | Mark `shape` only. |
| `label` | `FieldUse \| FieldUse[] \| Template` | none | Mark labels (Tableau's Label/Text). Several fields go on separate lines unless `labelText` says otherwise; in a `tile` they share one line, so a long name can hide what follows it. Required for `text`. Template runs draw bold, italic, font size (in points, as in `labelStyle`), font family, color, and line alignment (for mixed styles), but not underline. |
| `labelText` | `Template` | the label fields, one per line | What the label says (Tableau's "Edit Label" text). It may show any field of the data; only the `label` fields are bindings. A `tile` refuses it. |
| `labelStyle` | `{ fontSize?, fontWeight?, color?, visible? }` | 11px, normal, `#333333`, visible | Mark labels, and the text of a `text` mark. `fontSize` is in points, as Tableau states it, and drawn at 4/3 as many pixels. `visible: false` keeps the label fields bound (and reported) but draws no labels on non-text marks. |
| `labelMarks` | `{ mode: 'lineEnds', first?, last? } \| { mode: 'range', min?, max?, scope?, field? }` | every mark | Which marks carry a label (Tableau's "Marks to label"); ignored by `text`. `lineEnds`: the first and last mark of each line (the marks sharing their pane and discrete colour, size, shape and splitting detail), along `path` or the other position. `range`: the marks at the minimum and maximum of `field` (default the measure on the axis) in each `pane` (default), `cell` or the whole `table`, every tied mark included. A mark with no value carries none, totals are taken apart from the rows, and an unlabelled mark writes no text, so stacked labels keep their places. |
| `labelSide` | `'left' \| 'center' \| 'right'` | on the mark where no axis is continuous, to its right where only the x axis is, above it otherwise | Circle and shape only. The label is centred on the mark's height and is never moved up or down. With `left` or `right` it is moved sideways to start and end inside the pane, and can then cover its mark; a label wider than the pane starts at the pane's left edge and runs past the right one, and the label of a mark outside a fixed range is not moved. With `center` it is not moved and can run past the pane on either side. The distance is taken from `size` where that is a number, and from the default mark otherwise. |
| `tooltip` | `FieldUse \| FieldUse[] \| Template` | none | Several fields give one `Title: value` line each unless `tooltipText` says otherwise. |
| `tooltipText` | `Template` | one `Title: value` line per `tooltip` field | What the tooltip says (Tableau's "Edit Tooltip" text). It may show any field of the data; only the `tooltip` fields are bindings. |
| `detail` | `FieldUse \| FieldUse[]` | none | Splits marks without encoding anything. |
| `path` | `FieldUse` | along the axis | The order a line or polygon connects its points (a polygon without one: row order). Marks `line` and `polygon` only. |
| `angle` | `FieldUse` (continuous) | equal wedges | Wedge size. Mark `pie` only. Without it the pie is divided equally among its marks, as Tableau divides it. |
| `stack` | `'on' \| 'off' \| 'percent'` | `on` for bar, area and pie; `off` otherwise | |
| `stackOrder` | `'color' \| 'data'` | `color` | The color scale's member order (first member at zero), or the data's row order. |
| `opacity` | `number` 0–1 | 1 | |

Marks split exactly as in Tableau: by every discrete field on the shelves, and by `detail` and
discrete `color`, `size` and `shape` fields. A line or area draws one path per split. Labels of a
bar or area sit in the centre of their segment when the layer is split, at the bar's end otherwise.

The assembler sets `labelStyle.visible: false` for bound labels that Tableau turns off or
reserves for selected or highlighted non-text marks. The authored text of a label turned off or
reserved in this way is not passed to the layer, with or without bound fields. Selection and
highlighting do not show these labels.

Mark notes: `circle` and `square` are filled; `shape` draws open symbols; `pie` is an arc mark with
`angle` and `color` (it always stacks); `gantt` with a `size` field is a bar from the position on the
continuous axis to position + `size`. Without a `size` field it draws a tick. Its length is the
layer's `band` (a share from 0 to 1, three quarters by default) times the band step or, where
nothing crosses the value axis, the cell's width or height. Across a continuous field the tick
keeps the library's 5 px and `band` has no effect. `text` draws its label at each position (a
text table when both shelves are discrete).

### Axis

Formatting and range of a continuous axis (a continuous pill on rows or columns).

| Prop | Type | Default | Meaning |
| --- | --- | --- | --- |
| `field` | `Field \| FieldUse` | required | The axis' field. |
| `title` | `string \| null` | the field's title | `null` hides it. |
| `format` | `Formatter` | the field's format; else Tableau's automatic number format | Tick labels. A date format sets the minimum tick step to its unit (no repeated labels). With no format, a number axis labels its ticks as Tableau does: in thousands (`10K`) when the tick step is 1,000 or more, in plain digits with no grouping (`1500`) below that, an ASCII hyphen for negatives. A field in Tableau's automatic percent format (`automaticPercentFormat`) labels a linear axis in percent with as many decimals as the step needs (`0%`, `20%`, `250%`, `2.5%`), on a reversed axis too; a log axis keeps the plain labels. |
| `includeZero` | `boolean` | `true` for numbers | Automatic range includes zero. Ignored for dates and log scales. |
| `min`, `max` | `number \| Date` | from data | Fixed range; one side alone fixes that side only. |
| `independent` | `boolean` | `false` | Each pane gets its own range (Tableau's "Independent axis ranges for each row or column"). |
| `reversed` | `boolean` | `false` | |
| `scale` | `'linear' \| 'log'` | `linear` | |
| `visible` | `boolean` | `true` | `false` removes the axis line, ticks, labels and title; the scale and the grid lines (as `grid` sets them) are kept, as in Tableau. |
| `ruler` | `boolean \| RulerStyle` | not drawn | The axis line along the pane's edge, drawn inside the pane as Tableau draws it: `true` draws it 1 px in Tableau's `#f5f5f5`, `{ color, pattern, width }` styles it (`pattern`: `'solid' \| 'dashed' \| 'dotted'`; `width` in pixels, on a horizontal axis only, as Tableau draws a vertical ruler 1 px wide). Unset, none is drawn: Tableau draws no ruler the workbook does not set. The headers of a chart with an axis take the ruler of its first axis (one on their own shelf first); a text table's are not ruled. |
| `ticks` | `boolean \| LineStyle` | drawn | Tick marks. |
| `grid` | `boolean \| LineStyle` | drawn in `#f2f2f2`; none along a date axis | Grid lines across the panes at the ticks. |
| `zeroLine` | `boolean \| LineStyle` | none | A line at zero across the pane. |
| `tickCount` | `number` | Vega's | |

A linear number axis whose ordered bounds are entirely on one side of zero keeps both bounds
and clips paint at the pane edge, including mark labels and reference lines but not dividers.
The clip covers the pane in both directions, also past the ends of its other axis.
Synchronized secondary axes use their primary's range. This rule does not suppress zero for
unstacked bars or areas with a negative fixed range.

### Header

Formatting and member order of a discrete pill's headers (or its band axis).

| Prop | Type | Default | Meaning |
| --- | --- | --- | --- |
| `field` | `Field \| FieldUse` | required | |
| `title` | `string \| null` | the field's title | The field label; `null` for none. Column headers below a vertical axis are labelled above the plot, as Tableau does. |
| `format` | `Formatter` | the field's format | Header labels. |
| `order` | `'data' \| Member[] \| { first?, last } \| { by, aggregate?, direction?, nested?, ties? }` | `data` (query row order) | A list puts those members first, then the others in data order; `{ first, last }` puts the others between the two lists (Tableau's manual order with "all others" placed before its end). A sort is computed from all the chart's rows (a scrolling table's rows out of view included): `{ by: 'member' }` orders members by themselves (numbers and dates by value; text ignoring accents and case, then case, then by code point, as Tableau's captured headers do); `{ by: field }` by the field's `sum` (or `min`, `max`) over each member's rows. `direction` defaults to ascending; a member with no value comes last either way; members with equal values are ordered by themselves, ascending unless `ties: 'descending'` (Tableau's sort dialog keeps them ascending; its toolbar's descending sort reverses them). `nested: true` orders within each member of the discrete fields before it on the shelf, by its value there (Tableau's nested sort); the field is then drawn one cell per combination. |
| `showEmpty` | `boolean` | `false` | Members of `order` with no rows still get a header and an empty pane (Tableau's "Show Empty Rows/Columns"). Needs an explicit `order`. |
| `visible` | `boolean` | `true` | |
| `labelAngle` | `number` | 0 (horizontal) | |
| `height` | `number` | 20 | A column header band's height in pixels, as the worksheet stores it. |
| `width` | `number` | room for the longest label, 80 to 160 | A row header band's width in pixels, as the worksheet stores it; Tableau draws the band at exactly this width. Applies where the headers are drawn as bands (either shelf nests). |

### ReferenceLine and ReferenceBand

```tsx
<ReferenceLine axis={sales} value={average(sales.continuous)} color="#555555" pattern="dotted" />
<ReferenceBand axis={sales} from={minimum(sales.continuous)} to={maximum(sales.continuous)} scope="table"
  color="#f9f9f9" opacity={1} edges={{ color: '#898989', pattern: 'dashed' }} />
<ReferenceLine axis={units} value={target.continuous} label="Target {value}" pattern="dashed" />
<ReferenceLine axis={units} value={100} label="{value}" color="#e15759" scope="table" />
```

| Prop | Type | Default | Meaning |
| --- | --- | --- | --- |
| `axis` | `Field \| FieldUse` | required | The continuous axis the value is on. |
| `value` (line), `from`/`to` (band) | `number \| Date \| FieldUse \| ReferenceComputation` | required | A constant; `average`, `median`, `minimum`, `maximum` or `sum` of a field over the marks in scope (a median of an even count is the mean of the middle two); or a field whose value the query computed. |
| `scope` | `'table' \| 'pane' \| 'cell'` | `pane` | Which marks a computed value is computed over, and how far the line spans: the whole table, each pane, or each discrete header cell (a short line per band). A field value is the field's minimum over the same. |
| `label` (line) | `string` | none | `{value}` is replaced by the formatted value. |
| `format` (line) | `Formatter` | the field's | |
| `color`, `opacity`, `width`, `pattern` (line) | `string`, `number`, `number`, `'solid' \| 'dashed' \| 'dotted'` | `#404040`, 1, 1, solid | |
| `color`, `opacity` (band) | `string`, `number` | `#c8c8c8`, 0.35 | The fill. |
| `edges` (band) | `{ color, opacity, width, pattern }` | none | Lines at `from` and at `to`, with the line defaults. |

A computed value is what Tableau's reference line of that kind shows: the aggregate of the field's
values over the marks in scope (one row per mark), nulls ignored. A pane is a facet cell (one
combination of the outer header members); a cell is one member of the innermost discrete header.
A value across the table is computed over all rows before the facet splits them. Values that need
more than the marks (Tableau's *Total*, which re-aggregates the underlying rows, a median,
percentiles, a parameter's value) are supplied by the query as a field, one value per scope repeated
on each row. Dash lengths for `dashed` and `dotted` (`LINE_DASHES`) are Tableau's at 1 px, as
measured on its drawing: three pixels on and one off, one on and one off. Reference values extend the axis, as in Tableau's automatic range:
a line drawn with opacity 0 only widens the axis.

Bands are drawn beneath the marks and lines above them.

### Divider

```tsx
<Divider shelf="rows" level={1} />
<Divider shelf="columns" level={2} color="#e6e6e6" />
<Divider shelf="rows" edges="both" />
<Divider shelf="rows" level={1} color="#898989" pattern="dashed" />
```

Tableau's row and column dividers: lines across the panes between a shelf's header groups, a row
divider horizontal and a column divider vertical. At most one per shelf.

| Prop | Type | Default | Meaning |
| --- | --- | --- | --- |
| `shelf` | `'rows' \| 'columns'` | required | |
| `level` | `number` | 0 | How many of the shelf's header levels, outermost first, are divided: a line where each of their members begins. Hidden header levels count. On a shelf of several continuous fields, their axes are its one level. |
| `edges` | `'both' \| 'start' \| 'end' \| 'none'` | `both` at level 1 or more, else `none` | Lines on the table's outer edges: `start` is the top (rows) or the left (columns). |
| `color` | `string` | `#cbcbcb` | Lines are 1 px, beneath the marks. |
| `pattern` | `'solid' \| 'dashed' \| 'dotted'` | `solid` | |

A divided facet level draws a line at its cells' edges; a divided band axis (the innermost level)
draws its grid at its bands' boundaries, also where its headers are hidden. Lines lie half a pixel
inside the pane so that each covers one row of pixels. Divided axes (`<Divider shelf="columns"
level={1} />` with two continuous fields on columns) put their panes a pixel apart and draw the
line in that pixel, with the table's edges just outside the outer panes, as Tableau does. The lines
run across the panes only, not into the header bands or beside the axes.

### Scales

A scale binds a field to colors, sizes or shapes with explicit members and assignments. The same
scale object is given to the chart's `Layer` and to its legend, so both show the same thing.

```ts
import { colorScale, sizeScale, shapeScale } from '@rayfin-migrate/kit';

const fruitColors = colorScale.categorical(fruit.discrete, {
  members: ['apple', 'pear', 'plum'],                // order; default first appearance in the data
  assign: { apple: '#59a14f', pear: '#edc948' },      // member → color
  palette: ['#b07aa1'],                               // for unassigned members, cycled; default Tableau 10
});
const revenueRamp = colorScale.sequential(revenue.continuous, { colors: ['#dbe9f6', '#08519c'], min: 0 });
const growthColors = colorScale.diverging(growth.continuous, { colors: ['#c25b1b', '#f2f2f2', '#2b6aa6'], center: 0, min: -0.2, max: 0.2 });
const costSizes = sizeScale.continuous(cost.continuous, { range: [30, 300], zero: true });
const tierSizes = sizeScale.discrete(tier.discrete, { members: ['S', 'M', 'L'], sizes: [40, 90, 160] });
const fruitShapes = shapeScale.categorical(fruit.discrete, { assign: { apple: 'circle', pear: 'triangle-up' } });
```

All scales take `title` (legend title, default the field's) and `format` (legend and default label
format). Listed members absent from the data are kept (they appear in the legend). A color
assignment is looked up by the exact member first; when none is stored, a stored key that differs
from the member only by case (JavaScript's `toLowerCase`, the Unicode default mapping with no
locale) is taken, unless another stored key folds alike or a member has that stored key exactly. A sequential ramp
takes two or more hex colors spread evenly from `min` to `max` (default: the data's extent). A
diverging ramp takes an odd number with the middle one at `center`. With no `center`, a range that
crosses 0 centres on 0 (unmeasured: no rendered Tableau view of this case has been measured), and any
other range centres on its middle (measured: every diverging legend on the map sample), and, as
Tableau does
unless *Use Full Color Range* is set, spreads both halves over the same distance, the farther end's:
on data from -1 to 4 around 0 the low end is the color a quarter of the way from the center. Set
`fullRange: true` for Tableau's full color range, where each half reaches its own end. `steps: n`
draws a stepped ramp: n equal bins over the ramp's range. A sequential ramp's bin k takes the ramp's
color at k/(n-1) of the way along it; a diverging ramp's steps are spaced on each side of the center,
n/2 per side with the outermost at the ends and an odd n's middle step at the center (measured on
Tableau's rendered views: four steps take the ramp at 0, 1/4, 3/4 and 1). The legend shows the part of the ramp from `min` to `max`. Shapes are Vega symbol names (`circle`, `square`, `cross`, `diamond`,
`triangle-up`, `triangle-down`, …) or SVG path data in a unit square centred on 0.

Passing a bare `FieldUse` to `color`, `size` or `shape` uses the default scale: categorical with
Tableau 10 for discrete color, a two-color sequential ramp for continuous color, and for size the
library's range for the mark (`DEFAULT_SIZE_RANGES`: Tableau's own range is set by its size slider and
is not known).

### Nulls and empty data

What Tableau draws, the chart draws:

- A row whose layer measures are all null draws no mark for that layer (a query that unions two
  grains, for example a dual axis whose layers come from different rows). Its members are not
  members of that layer's color, size or shape scale either, so no `null` legend entry appears.
- A line or area skips a null point and connects its neighbours (`invalid: 'filter'`).
- A mark whose value on a continuous color scale is null is drawn in the ramp's `nullColor`
  (`colorScale.sequential(f, { nullColor })`, same for `diverging`; default `DEFAULT_NULL_COLOR`,
  `#d4d4d4`); on a continuous size scale, at the smallest size of the range. Vega-Lite's default
  would drop the mark.
- A chart with no rows renders without warnings: continuous axes take fixed domains (the axis's
  `min`/`max` when given) and are hidden, discrete axes have no members.

### Templates: labels and tooltips

```ts
import { text, withFormat, formats } from '@rayfin-migrate/kit';

label={text`${revenue}\n${withFormat(share, formats.percent)}`}
tooltip={text`${fruit} in ${region}: ${units} units`}
```

```tsx
<Layer mark="bar" tooltip={[region.discrete, units.continuous]} tooltipText={text`${region}\nSold: ${units} of ${revenue}`} />
```

`text` is a tagged template: literal text and field values, each formatted with the field's format
or the one given with `withFormat`. `\n` is a line break. The text is computed in JavaScript, before
Vega sees the data, so it needs no expression evaluation. `labelText` and `tooltipText` take a
template that may name fields not on the shelf (Tableau's edited label and tooltip text can); the
shelf fields stay the bindings the probe reports, and the template's parts are reported as the layer's
`label` and `tooltip`.

### Formats

A `Formatter` (`{ id, format(value): string, unit? }`) is the one formatting abstraction: axis
ticks, headers, labels, tooltips, legends, text blocks and KPI cards all go through it.

| Format | Example |
| --- | --- |
| `formats.text` | default for strings; dates as `2024-03-01` |
| `formats.number` | `1,234.57` (default for numbers) |
| `formats.integer` | `1,235` |
| `formats.percent` | `12.3%` for 0.123 |
| `formats.currency` | `$1,235` |
| `formats.currencyCompact` | `$1.2M` |
| `formats.currencyThousands` | `$1,235K` (Tableau's `"$"#,##0,K`) |
| `formats.wholeNumber` | `2024` (no grouping: years, days, hours) |
| `formats.quarterPart`, `formats.monthPart`, `formats.monthPartShort`, `formats.weekdayPart` | `Q1`; `March`; `Mar`; `Monday` for 2 (Sunday is 1): a date part's number as Tableau names it |
| `formats.date` | `2024-03-01` (default for dates) |
| `formats.monthYear` | `Mar 2024` |
| `formats.month` | `Mar` |

Custom formats: `defineFormat(id, fn, unit?)`, or `intlNumberFormat(id, options, locale?)` and
`intlDateFormat(id, options, locale?)` (fixed locale, dates in UTC). Ids are unique; redefining an id
with a different function throws. `tableauFormat(pattern, { precision })` defaults to the existing rounding.
Opt in with `whole` for exact whole digits, `fixed` to format the received decimal without a
15-significant-digit round, or `double` to round to 15 significant digits before applying the pattern exactly.

How it works under the CSP: the kit registers one Vega expression function, `rfmFormat(value, id)`,
with `vega.expressionFunction`. Vega's expression interpreter resolves calls against the same
function table, so axis and header labels call the formatter at render time without generating
code. Compiled specs reference it with `config.customFormatTypes: true` and
`formatType: 'rfmFormat'`, `format: '<id>'`. Labels and tooltips are formatted into the data.

### Selection and highlight

```tsx
const [highlight, setHighlight] = useState<Selection>([]);
<Chart ... selected={highlight} onSelect={setHighlight}>
```

- A `Selection` is a list of tuples `{ field: member }`, one per selected mark, holding the
  `selectBy` fields (default: the discrete shelf dimensions, then color, size, shape and detail fields).
- Click a mark: `onSelect([tuple])`; click it again: `onSelect([])`. Shift, Ctrl or Cmd-click adds or
  removes a mark. Marks differing only by a date or number on a continuous axis are different marks
  even if their tuples are equal; the second argument of `onSelect` holds each mark's values.
  Keeping the same tuple objects preserves mark identity when the sheet reloads its data. Clicking
  the background clears.
- On a line or area, the tooltip and the click use the nearest drawn point on the hit path,
  including between vertices. Distance is measured on the dimension axis when it separates
  the points, and in the plot otherwise. Points within half a pixel of the nearest drawn point
  tie: the tooltip can still show that point, but `onSelect` receives only the fields the tied
  points agree on. A filled polygon is one mark: anywhere inside, the tooltip shows its first
  corner, and a click sends only fields common to its corners. The display tuple still describes
  the series, not the point. A series-only action stays on if you click a distinct point of the
  same line; a Shift-click there adds a mark.
- `selected` highlights: a mark matches when every field the tuple names (and the chart has) is
  equal. Matching marks keep their opacity; the others take opacity × 0.2 (`DIM_FACTOR`). Without
  `selected` the chart highlights its own selection.
- Keyboard: the chart is focusable (`role="group"`, `aria-roledescription="chart"`). Arrow keys move
  a focus ring between marks in data order, Home/End jump to the ends, Enter or Space selects
  (with Shift/Ctrl/Cmd to add), Escape clears. The focused mark is announced in a polite live region
  (its tooltip text, else its selection fields).
- Legends report selections in the same shape (`[{ field: member }]`), so a legend and charts can
  share one highlight state.

### Tableau shelf constructs and how they compile

| Tableau | Grammar | Vega-Lite | Exact? |
| --- | --- | --- | --- |
| Discrete pill on a shelf with no continuous pill (innermost) | `columns={[region.discrete]}` | band (`nominal`/`ordinal`) x or y, `sort` = explicit member list | yes |
| Discrete pills outside an axis (one per shelf) | `rows={[region.discrete, units.continuous]}` | `facet: { row }` (or `column`) with `header` and explicit `sort` | yes |
| Nested discrete headers (two or more outer pills on one shelf) | `rows={[half.discrete, region.discrete, ...]}` | a facet on the rank of each combination present, with its own header hidden; one header band per pill drawn beside the cells (see below) | yes, except column band titles over a discrete axis |
| Discrete pills on both shelves | `rows=[a.discrete] columns=[b.discrete]` | band x and y (text table, heatmap) or `facet: { row, column }` | yes |
| Continuous pill | `rows={[units.continuous]}` | `quantitative` (or `temporal` for dates) x or y with explicit `scale` | yes |
| Several continuous pills on one shelf | `rows={[units.continuous, revenue.continuous]}` | `vconcat` (rows) or `hconcat` (columns), other axis shared via `resolve.scale` and drawn once | yes |
| Dual axis | `rows={[dualAxis(units.continuous, revenue.continuous)]}` | `layer` of two groups, `resolve: { scale: { y: 'independent' } }`; `synchronized` makes the scale shared | yes |
| Dual axis inside discrete headers | `rows={[region.discrete, dualAxis(units.continuous, revenue.continuous)]}` | `facet` of the dual layer. Vega-Lite cannot share a layer's own scales across facet cells, so each cell gets its own scale with the domain one shared scale would have, computed by the compiler over all cells (stacked totals, Gantt ends, zero unless excluded, rounded with `nice`; the union of both measures when synchronized). A synchronized pair has one scale in its layer, which the facet shares: its axis is drawn once per facet row or column, as Tableau draws it. An axis marked `independent` keeps its per-cell domain | yes |
| Per-pane mark type and encodings | `<Layer measure={units} .../>` per measure | each pane's own `layer` of units | yes |
| Measure Names / Measure Values | `const mv = measureValues(units, target)`; `mv.names.discrete`, `mv.values.continuous` | rows folded in JavaScript into `:Measure Names` / `:Measure Values`. With `unpivotedMeasures`, every key the rows carry must be a member: beside Measure Values' measures, the measure of another axis of a dual axis, whose rows Tableau keys by it with no value | yes |
| Member order (manual, data, computed sort) | `<Header order={[...]}/>`, `<Header order={{ by, direction }}/>`, scale `members` | `sort: [...]` / scale `domain: [...]` | yes |
| Show empty rows/columns | `<Header order={[...]} showEmpty/>` | placeholder rows plus an invisible keeper layer (`rfm_keep…`) | yes |
| Axis range: automatic with/without zero, fixed, independent | `<Axis includeZero min max independent/>` | `scale.zero`, `scale.domain(Min/Max)`, `resolve.scale: independent` | yes |
| Reversed, logarithmic axis | `<Axis reversed scale="log"/>` | `scale.reverse`, `scale.type: 'log'` | yes |
| Stack on / off / percent, stack order | `<Layer stack stackOrder/>` | `stack: 'zero' \| null \| 'normalize'` with an explicit `order` field | yes |
| Color, size, shape (field, assignments, ramps) | scales | `scale.domain` + `range`; diverging as a three-stop domain. Layers that color (size, shape) by different scales, such as the two sides of a dual axis colored by different fields, resolve that channel `independent`, so each keeps its own members and colors | yes |
| Label, tooltip (several fields, templates) | `label`, `tooltip`, `text` | precomputed string fields; text mark layered on the marks | yes |
| Detail | `detail` | `detail` encoding | yes |
| Path | `path` | `order` encoding | yes |
| Pie | `mark="pie" angle color` | `arc` with `theta` | yes |
| Gantt bar | `mark="gantt" size={days.continuous}` | `bar` with `x` and `x2` (end precomputed) | yes |
| Gantt tick | `mark="gantt"` without a size field | `tick`; length is its share of the band step or cell | yes |
| Reference line / band (constant, average, median, minimum, maximum, sum; per table, pane or cell; band edges) | `ReferenceLine`, `ReferenceBand` | `rule` / `rect` layers aggregating the marks per pane or cell; table values precomputed; cell lines span the band | yes |
| Axis lines, tick marks, grid lines and zero lines (shown, hidden, recolored, dashed or dotted); hidden axes and headers | `Axis ruler ticks grid zeroLine visible`, `Header visible` | axis `domain`/`ticks`/`grid` and their colors and dashes, a `rule` at 0, a grid-only axis (or `axis: null` with no grid), header `labels: false` | yes |
| Row and column dividers (levels, table edges, color, pattern) | `Divider shelf level edges color pattern` | `rule` layers at facet cells' edges, ruled per cell from a derived field; the band axis's grid at its bands' boundaries (`tickBand: 'extent'`) | yes |
| Legends | `ColorLegend`, `SizeLegend`, `ShapeLegend` in their own zones | not drawn in the chart (`legend: null`) | yes |

How nested headers are drawn: Vega-Lite cannot nest facets (a facet's inner spec cannot itself be
faceted on the same axis). With two or more header pills on one shelf, the facet splits by the
combination of their members, one cell per combination present in the data, in header order (the
members' order per pill, outer pill first), and draws no header of its own. The headers are drawn
as Tableau draws them: one band per pill, outer bands spanning the cells of their inner members,
row bands to their left and column bands above. If the innermost column field is promoted from the
column axis to a band and the rows have a value axis, that band goes below the cells. Each band has
the height or width its `Header` stores (otherwise a column band is 20 px and a row band as wide as
its longest label needs, between 80 and 160 px). When either shelf has nested headers,
the headers of both shelves are drawn as bands, so that they line up. Each band is a small unit on
a pixel scale laid out from the cells' fixed size and spacing (the facet uses `bounds: 'flush'`, so
axis labels do not move the cells). A pill whose `Header` has `visible={false}` draws no band but
still splits the cells. A row band's title is drawn above it; the
column bands share one above the cells ("A / B"), but have none where the innermost field stays a discrete axis of the cells. `title={null}` leaves a field's title out. The probe reports every level with the cells each member spans
(`grammar.headers`).

## Legends

Legends are separate components, so the assembler can place them in their own zones and one legend
can serve several charts. They render from the same scale object the charts use.

```tsx
<Zone id="region-legend" rect={[884, 80, 92, 120]}>
  <ColorLegend id="region-legend" scale={regionColors} selected={highlight} onSelect={setHighlight} />
</Zone>
<SizeLegend id="cost-legend" scale={costSizes} data={rows} mark="circle" />
<ShapeLegend id="fruit-shapes" scale={fruitShapes} data={rows} />
```

| Prop | Type | Default | Meaning |
| --- | --- | --- | --- |
| `id` | `string` | required | |
| `scale` | `ColorScale` / `SizeScale` / `ShapeScale`, or (size, shape) a `FieldUse` | required | A field use stands for the scale a chart takes for it by default: a size or shape channel given only its field. |
| `data` | `Row[]` | none | Rows of the charts served: members not listed in the scale, and a continuous scale's automatic range, come from them. |
| `mark` (size) | `MarkType` | required | How sizes are drawn (area, thickness, font size, radius). |
| `measures` | `Field[]` | `[]` | Measures of the layers the scale encodes. Rows where all of them are null draw no mark, so their members are left out, as in the chart. Empty: every row counts. |
| `title` | `string \| null` | the scale's | `null` hides it. |
| `opacity` (color) | `number` | `1` | The opacity of the marks the scale colors. A categorical swatch is drawn opaque, as its color blended over white at that opacity, as Tableau draws it. A ramp stays solid. |
| `onSelect`, `selected` | | none | Click (Shift/Ctrl/Cmd to add) or Enter/Space on an entry reports `[{ field: member }]`; selected entries stay, the others dim. |

A categorical scale lists its members in order with their color or shape (`role="listbox"`); a
continuous color scale draws a ramp with its formatted ends; a continuous size scale shows its
minimum, then multiples of a round step a third of its range wide (none closer than half a step to
either end), then its maximum, as Tableau samples a size legend.

## Dashboard and Zone

```tsx
<Dashboard id="sales-overview" width={1000} height={640} background="#fff">
  <Zone id="revenue-by-region" rect={[24, 228, 300, 388]} padding={8} border={{ width: 1, color: '#ddd' }}>
    <RevenueByRegion parameters={parameters} />
  </Zone>
</Dashboard>
```

`Dashboard`: a fixed-size canvas (`id`, `width`, `height`, `background?`, `className?`).
`Zone`: one absolutely placed zone; `rect` is `[left, top, width, height]` in px, the zone's outer
rectangle as Tableau reports it; `margin` and `padding` (each one value or `[top, right, bottom, left]`),
`background` and `border` (`{ width, color, style? }`) are optional, and the background, border and padding are
drawn inside the margin. Content reads the zone's inner size with
`useZoneSize()` and its id with `useZoneId()`; charts, legends and text components do so
automatically.

## TextBlock, ImageZone, KpiCard

`TextBlock`: formatted text as Tableau stores it, paragraphs of styled runs with placeholders.

```tsx
<TextBlock
  id="title-block"
  paragraphs={[
    { runs: [{ text: 'Orchard overview', bold: true, fontSize: 18, color: '#1f3b57' }] },
    { align: 'left', runs: [{ text: 'Region: ' }, { value: 'region', bold: true }, { text: ' · updated ', italic: true }, { value: 'asOf', format: formats.date }] },
  ]}
  values={{ region: 'North', asOf: new Date(Date.UTC(2024, 5, 30)) }}
/>
```

Runs take `bold`, `italic`, `underline`, `fontFamily`, `fontSize` (pt), `color`. A `{ value: name }`
run is a placeholder for a field or parameter value from `values`, formatted with `format` (default
by type). `\n` inside a run is a line break. Block props: `base` (style every run starts from,
default 10pt `#333`), `verticalAlign` (`top` default, `middle`, `bottom`), `background`, `width`,
`height`.

`ImageZone`: `src`, `alt`, `fit` (`fit`: scaled to fit keeping the aspect, the default; `stretch`:
fills the zone; `none`: natural size) and `center` (default top left).

```tsx
<ImageZone id="logo" src={logoUrl} alt="Company logo" fit="fit" center />
```

`KpiCard`: a big number with a label and an optional secondary value, built on `TextBlock`.

```tsx
<KpiCard id="sales-totals" label="Total revenue" value={totals.revenue} format={formats.currency}
  secondary={{ label: 'Units', value: totals.units, format: formats.integer }} />
```

Props: `label`, `value`, `format`, `secondary`, `align` (default left), `valueSize` (pt, default 40%
of the card height, at most 36), `color`, `background`, `width`, `height`.

## Navigation: routing and buttons

A workbook with several dashboards shows one at a time; the page's hash names it (`#<dashboard id>`),
so a dashboard can be linked to and opened directly and the browser's back button works.
`useDashboardRoute(ids)` returns the id the hash names, or the first of `ids` when it names none;
`dashboardHref(id)` is the link to a dashboard.

```tsx
const dashboards = [{ id: 'overview', name: 'Overview' }, { id: 'details', name: 'Details' }];
const shown = useDashboardRoute(dashboards.map((d) => d.id));
```

`NavigationButton` (Tableau's navigation button): a link to another dashboard that fills its zone,
with a caption (`caption`, styled by `style`, a `RunStyle`; unset properties are the library's text
defaults, 10pt `#333333`) or an image (`image`, scaled to fit and centred), and a `tooltip`. The
zone draws its background and border. Without caption or image it draws `NAVIGATION_GLYPH`, not
Tableau's built-in icon.

```tsx
<NavigationButton id="to-details" to="details" caption="Details" style={{ bold: true, fontSize: 12 }} tooltip="Open the details" />
```

`ShowHideButton` (Tableau's show/hide button): the dashboard holds the state and draws the zones the
button toggles only while it is on; the button shows `whenShown` or `whenHidden` (each a face as
above, with its own tooltip, default the glyphs in `SHOW_HIDE_GLYPHS`, not Tableau's built-in icons) and calls
`onToggle(next)` when pressed.

```tsx
const [notesShown, setNotesShown] = useState(false);
// …
<ShowHideButton id="toggle-notes" shown={notesShown} onToggle={setNotesShown} whenHidden={{ image: infoUrl, tooltip: 'Show the notes' }} />
{notesShown && <Zone id="notes" rect={[600, 40, 300, 200]}>…</Zone>}
```

## Reset

`QueryProvider` draws a button, "Reset", before its children while the app's state is another than
the one it opened in: a parameter or filter of the app away from its opening value, or a selection
held by a chart registered with `selectOn`, also while that chart is not drawn. A page can tell its
`SelectionScope` when a chart is shown (`shown`: a function for each chart ID). A click after which
that function returns false leaves its own chart without a selection, if all the chart's actions set
parameters that keep their value when cleared. If you draw such a chart in one more zone, change its
function too, or a click can drop a mark that is still on the page. There is nothing to import or
place for the button.

A press returns every parameter, filter, selection and highlight, and mounts the children again.
That drops what they hold themselves: an open panel, a mark selected on a chart without an action,
a table's scroll position. These alone do not bring the button up. A query is then drawn from the
answer the provider holds for its text, if it holds one. It holds the answers of every query
written with a `query` function, also one without inputs, and of every query in a request module
passed as `requests`. A query written as `text` that is in none of them is sent again, and so is one
whose call failed. The dashboard that the page's hash names stays. An input defined after the
provider is mounted counts like the others.

The button stands in the top padding of the page (`1.5rem`, 24 px at a browser's default font
size), which a generated app keeps free. To hide it, add this rule to the app's stylesheet:
`[data-rfm-reset] { display: none !important; }`

## VegaChart (raw Vega-Lite)

```tsx
<VegaChart id="custom" spec={vegaLiteSpec} data={{ table: rows }} width={400} height={300} />
```

The escape hatch for what the grammar cannot express: a Vega-Lite spec with named data sources,
rendered with the same CSP-safe interpreter. Single and layered views only when sized (facet and
concat specs size themselves). The probe reports it with `grammar: null`. If a draw fails, the
text that says so stands after the chart's element, which closes up.

## The probe

`enableProbe()` before the first render exposes `globalThis.__rfmProbe.snapshot()`, a JSON snapshot
of every chart and component, for the validation gates. The exact shape (version 4) is documented in
the header of `src/probe.ts`; in short:

- `charts`: per chart, what Vega drew (layers and items with data and bounds, scales with domains,
  axes with labels, texts), its `title` as drawn above the plot (text and runs, as for a text block;
  version 4) and, for a grammar chart, `grammar`: the declared shelves (`rows`,
  `columns` with field, kind, role, dual axis), `layers` (mark, measure, stack, channel bindings by
  field name and kind), `panes` (position bindings and the marks drawn in each), `references`
  (kind, axis, scope, values with their aggregate, the name of the units drawing it, stroke and fill;
  the last four added in version 4), a layer's `label` and `tooltip` text (literal parts and field
  names, version 4), `selectBy` and `headers`: per shelf, the header levels outer to inner, each with its members in
  header order and the first and last facet cell each spans (added in version 3).
- `components`: legends (entries, ramp, selection), text blocks (text and runs), images (source,
  fit), KPI cards (label, formatted value, secondary) and buttons (action; for a navigation button
  the dashboard its link goes to, read from the element; for a show/hide button whether its zones
  are shown; the face drawn now) (buttons added in version 4), each with its zone.
- Both lists are in document order. Helper marks named `rfm_keep…` (`KEEPER_MARK`) are not reported.
- A reference's units are `rfm_ref_line_<k>_<n>` or `rfm_ref_band_<k>_<n>` (a band's edges `…_from`,
  `…_to`), one item per table, pane or cell, the values under `referenceValueField(mark, i)`.
- A `Chart` names the marks of its layer `i` `rfm_layer_<i>_<n>_marks` and their labels
  `rfm_layer_<i>_<n>_label_marks` (`n` keeps names unique), so a reader can attribute each drawn item
  to its declared layer; each item's datum is one row, after Measure Values folding. Scale names
  do not carry these names: a chart without a dual axis keeps `x`, `y`, `color` and so on.
- Nested header bands are marks `rfm_header_<shelf>_<field>_marks` (labels) and
  `rfm_header_<shelf>_<field>_box_marks` (boxes) (`HEADER_MARK`), one item per member; the datum
  holds `label`, `start`, `end` (cells) and `from`, `to` (pixels along the shelf). The evidence
  reports row bands on the left and reads each column label's side from its position against the
  panes: top, bottom, or unknown when it cannot be placed on either side.
- A `Chart`'s `window` (version 9): which of its rows it draws, `null` when all of them (see
  [Chart](#chart) for the mark budget and [ScrollingTable](#scrollingtable)).
- `snapshot({ seen: true })` (version 12): also says of every drawn item whether a viewer can see
  it. Each item gets `hidden`: `"transparent"` when it paints nothing (opacity 0 on it or an
  ancestor, display none, hidden, a text of font size 0, or a fill and stroke that are none, clear
  or of opacity 0), `"covered"` when, of nine points spread over the part its pane shows, every one
  that hit-testing reaches lies under an element that paints and is not the kit's (not inside a
  chart or component, nor a dashboard, zone or zone box), else `null`. A mark with no part in the
  pane is never `"covered"`. A floating kit zone over a chart is layout, not a
  cover; an app's own element drawn over a kit label is. The gates read it once, after the page
  settles, and do not count a hidden item as drawn. G4a also reads the existing item bounds: a
  bar or Gantt mark with no thickness, or no length for a nonzero value, is not counted as
  drawn. This does not change
  the `hidden` values in the probe or a plain `snapshot()`. A fixed range can clip a mark's paint
  without removing its item or changing its bounds: G4a can still count that mark as drawn.
  See `src/seen.ts`.

## Not supported yet

- Maps, polygons and geometry encodings.
- Several continuous pills on both rows and columns (a grid of axes): compile error.
- Discrete header pills on a shelf that also has several continuous pills (for example Region then
  Units and Revenue on rows): compile error. One continuous pill with headers, or several without,
  are supported.
- Discrete pills after a continuous pill on the same shelf: compile error.
- A dual axis on both shelves of one pane.
- Several color fields on one layer (Tableau's combined color pills): one color field per layer.
- Aggregation, table calculations, reference-line computations (average, percentile) and
  distribution bands: the query supplies the values.
- Translating Tableau number and date format strings: separate work item; use `defineFormat`.
- Selection on a continuous legend (ramp or size samples) is not clickable.
- The keyboard focus ring is drawn on bar, circle, square, text, pie, Gantt and tile marks; lines, areas
  and shapes get the announcement but no visible ring.
- In-chart legends: charts never draw legends; use the legend components.
- Line markers on a line mark: add a second `Layer mark="circle"` on the same pane.
