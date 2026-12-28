// The probe: a read-only view of every rendered chart and component, for the validation gates (G4a, G4b).
//
// Off by default. A generated app (or a test harness) calls `enableProbe()` before the first chart
// renders; from then on `globalThis.__rfmProbe.snapshot()` returns a `ProbeSnapshot`. The snapshot
// shape is a contract shared with the Rust gates: change it only together with `PROBE_VERSION`.
//
// Snapshot shape, version 19 (JSON; every key is always present, `null` where stated, except `seen`
// and `hidden`, present only in a snapshot read with `snapshot({ seen: true })`, and `forms`,
// present only for an app with a registered form):
//
//   { version: 19,
//     seen?: true,                   // read with `{ seen: true }`: every item carries `hidden`
//     charts: [ProbeChart],          // every VegaChart and Chart, in document order
//     components: [ProbeComponent], // legends, text blocks, images, KPI cards, buttons, controls, in document order
//     forms?: [ProbeForm] }         // open forms and their rendered controls, in document order
//
//   ProbeChart = {
//     id, status: "pending" | "rendered" | "error", error: string | null, warnings: [string],
//     zone: string | null,           // id of the enclosing Zone
//     rect: ProbeRect | null,        // container, viewport CSS px
//     layers: [{ name, markType, items: [{ datum, bounds: ProbeRect }] }],   // as drawn by Vega; a Chart
//                                    // names the marks of its layer i `rfm_layer_<i>_<n>_marks` and their
//                                    // labels `rfm_layer_<i>_<n>_label_marks`; a datum is one (folded) row.
//                                    // The marks of grand totals are `rfm_layer_<i>_<n>_total_marks`.
//                                    // A label drawn as styled runs is reported as one item per row, with
//                                    // the union of its runs' rectangles, and one text unless it is empty.
//                                    // Nested header bands are marks `rfm_header_<shelf>_<field>_marks`
//                                    // (labels) and `…_box_marks` (boxes), datum { field, label, start, end,
//                                    // from, to, mid } (cells and pixel extent along the shelf).
//                                    // A row level's field label is `rfm_header_label_rows_<field>_marks`,
//                                    // datum { field, label } (additive within version 2).
//                                    // With `seen`, each item also has hidden: "transparent" (it paints
//                                    // nothing: opacity, display, visibility, font size, fill and stroke),
//                                    // "covered" (every point of it hit-tested lies under an element that
//                                    // paints and is not the kit's: not in a chart, component, dashboard,
//                                    // zone or zone box) or null (seen, or not known; see `seen.ts`).
//                                    // A gate does not count a hidden item as drawn. A mark drawn at
//                                    // opacity 0 on purpose is reported transparent all the same.
//                                    // A map's mark that paints nothing of its own (a symbol whose shape
//                                    // is none, a text mark's hit area) is judged by what Tableau draws
//                                    // for it, its label (`…_label_marks`, the same row): its `hidden` is
//                                    // the label's, or "clipped" when the label lies wholly outside the
//                                    // chart, and null when it has no label drawn (no label field, labels
//                                    // off), as Tableau then draws nothing for it either. Its transparent
//                                    // hit area is a pointer's target, never judged itself (additive
//                                    // within version 17).
//     scales: [{ name, type, domain: [value] }],
//     axes: [{ scale, title, labels: [string] }],
//     legends: [{ scales: {channel: scale}, type, title, labels: [string] }], // always [] for Chart
//     texts: [string],               // text items Vega drew: axis and legend text, text marks
//     title: ProbeTextContent | null, // a Chart's title as drawn above the plot; null: none
//     grammar: ProbeGrammar | null,  // null for a raw VegaChart
//     window: ProbeWindow | null }   // which of its rows a Chart draws; null: all of them
//
//   ProbeWindow = { by: "headers" | "rows", first, shown, total }
//     headers: a scrolling table's rows in view, counted in row header combinations in header order;
//     rows: the first `shown` of the query's `total` rows, within the library's mark budget (the
//     chart states the omission in an element marked `data-rfm-omission`)
//
//   ProbeGrammar = {                 // the chart as declared, before compilation to Vega-Lite
//     rows:    [ShelfField],         // outer to inner, as on Tableau's shelf
//     columns: [ShelfField],
//     layers:  [{ mark, measure: string | null, stack: "on" | "off" | "percent", encodings: [Binding],
//                 label: [string | { field }] | null,   // the mark label's text: literal text and the
//                                    // fields whose values it shows, in order; null: no label drawn
//                 labelStyles: [TextStyle | null] | null,  // parallel to label; null: no label
//                 labelBase: TextStyle | null,  // labelStyle as declared; null when neither is present
//                 tooltip: [string | { field }] | null,  // likewise the tooltip's; null: no tooltip
//                 tooltipStyles: [TextStyle | null] | null }],  // the style of each tooltip part, in
//                                    // order; null: the part sets none and the base style applies
//     panes:   [{ row, column,       // pane index down and across (facet cells not expanded)
//                 x: Binding | null, y: Binding | null,
//                 marks: [{ layer, mark, secondary: boolean, encodings: [Binding] }] }],
//     references: [{ kind: "line" | "band", axis: string, scope: "table" | "pane" | "cell",
//                    values: [{ field: string | null, value: number | string | null,
//                               aggregate: "average" | "median" | "minimum" | "maximum" | "sum" | null }],
//                    mark: string,       // name prefix of its units: `rfm_ref_line_<k>` or `rfm_ref_band_<k>`
//                    stroke: Stroke | null,   // the line; a band's edges (null: none)
//                    fill: { color, opacity } | null }],   // a band's fill; null for a line
//                                    // A reference draws marks `<mark>_<n>_marks` (a band's edges
//                                    // `…_from_marks`, `…_to_marks`; a label `…_label_marks`), one item per
//                                    // table, pane or cell, datum { __<mark>_0[, __<mark>_1], and the
//                                    // pane's header fields }. Under nested headers a pane spans several
//                                    // facet cells and its item is one piece per cell, end to end
//                                    // (additive within version 2). A computed value is computed over the marks
//                                    // in scope ignoring nulls; a field value is that field's minimum.
//   Stroke = { color, opacity: number, width: number, pattern: "solid" | "dashed" | "dotted" }
//   TextStyle = { bold, italic, underline: boolean | null, fontFamily: string | null,
//                 fontSize: number | null,   // points
//                 color: string | null, align: "left" | "center" | "right" | null }  // null: not set
//     selectBy: [string],            // fields a selected mark reports
//     headers: { rows: [HeaderLevel], columns: [HeaderLevel] },  // facet headers per shelf, outer to
//                                    // inner; [] for a shelf without discrete header fields
//     order: { rows: OrderSide, columns: OrderSide } }  // each side's discrete headers in display
//                                    // order, all of them (those outside the chart's window too)
//   HeaderLevel = { field, visible: boolean,
//                   members: [{ value, label, start, end }] }  // in header order; start and end are the
//                                    // first and last facet cell (0-based) the member spans; an outer
//                                    // member spans its inner members, the innermost one cell each.
//     Version 3 added `headers`. Several header levels on one shelf are drawn as bands beside the
//     cells (one band per visible level); a single level is drawn by the facet's own header.
//   OrderSide = { levels: [{ field, visible: boolean }],   // facet levels outer to inner, then the
//                                    // band axis's field; [] without a discrete field on the side
//                 members: [{ level, parent: number | null, label }],   // depth first: a member is
//                                    // followed by its own members of the next level; parent indexes
//                                    // `members` (null at level 0). A band axis shared by the facet's
//                                    // cells repeats its members under each innermost facet member.
//                 complete: boolean }   // false: more than ORDER_CAP (10,000) members, listed to there
//     Version 17 added `order`, in the shape of Tableau's display order (`rfm_ir::oracle::OrderSide`).
//   ShelfField = { field, kind: "discrete" | "continuous", role: "dimension" | "measure",
//                  dualAxis: { axis: "primary" | "secondary", synchronized: boolean } | null }
//   Binding = { channel, field, kind: "discrete" | "continuous" }
//     channel: x, y, color, size, shape, label, tooltip, detail, path, angle. Several bindings may
//     share a channel (label, tooltip, detail), in declaration order. Template text is not a binding.
//     mark: bar, line, area, circle, square, text, pie, gantt, shape.
//     Measure Names and Measure Values appear as ":Measure Names" and ":Measure Values".
//
//   ProbeComponent = { kind, id, zone: string | null, rect: ProbeRect | null, content } where content is
//     kind "color-legend" | "size-legend" | "shape-legend":
//       { field, title, type: "discrete" | "continuous",
//         entries: [{ value, label, color: string | null, size: number | null, shape: string | null }],
//         ramp: { min, max, minLabel, maxLabel, stops: [{ value, color }] } | null,  // continuous only
//         selected: [value] }       // entries shown as selected ([] when none)
//     kind "text":  ProbeTextContent
//     kind "image": { src, alt, fit: "fit" | "stretch" | "none", center: boolean }
//     kind "kpi":   { label, value: string, secondary: { label, value: string } | null }
//     kind "button": { action: "navigate" | "toggle",
//                      target: string | null,   // navigate: the dashboard id its link goes to, read
//                                               // from the element's href; toggle: null
//                      shown: boolean | null,   // toggle: whether the zones it toggles are shown
//                      caption, image, tooltip: string | null }   // the face drawn now
//     kind "control": { kind: "filter" | "parameter", title: string | null,
//                       mode: "dropdown" | "list" | "slider" | "typeIn",
//                       multiple: boolean | null,      // dropdown and list: several values can be chosen
//                       shownValue: string | null,     // dropdown and type-in: the text shown, e.g. "(All)"
//                       members: [{ label, selected }], // list: every entry, in order ("(All)" first)
//                       readouts: [string],            // slider: the value or bounds shown
//                       search: boolean | null }       // whether a search box is offered
//     (the shape of Tableau's controls in the evidence, `rfm_ir::oracle::Control`)
//     Version 4 added buttons, a reference's `aggregate`, `mark`, `stroke` and `fill`, a layer's
//     `label` and `tooltip`, and a chart's `title`. Version 5 added a layer's `tooltipStyles`. Version 8 added controls.
//     Version 9 added a chart's `window`. Version 10 changed the evidence only. Version 11 added a tooltip entry's `empty`,
//     `fields`, `marks` and `marksComplete` to the evidence. Version 13 changed the evidence only.
//     Version 15 added a layer's `labelStyles` and `labelBase`. Version 16 changed `isolateMarks` only.
//   ProbeTextContent = { text: string,  // rendered, paragraphs joined with "\n"
//                        runs: [{ text, bold, italic, underline, fontFamily, fontSize, color }] }
//     A style property is null when the run does not set it and the block's base style applies.
//   ProbeRect = { x, y, width, height }
//   Values: Dates become ISO-8601 strings; non-finite numbers become "NaN", "Infinity", "-Infinity".
//     A bigint becomes its decimal text. A Map or a Set becomes {} (its entries are lost): no field
//     of the snapshot holds one today, so the gap is latent; a field that does must convert it.
//
// Rendered-view evidence, version 17 (`__rfmProbe.evidence(origin)`; read once, after the page has
// settled, because it renders every tooltip): what a viewer sees, in the shapes Tableau's evidence
// reader produces (`rfm_ir::oracle::evidence`), with `zone` the DOM id of the enclosing Zone and
// rectangles relative to the `origin` element (see `evidence.ts`):
//
//   { texts: [{ zone, role: "text" | "worksheetTitle" | "legendTitle", shown, lines: [Line] }],
//            // a chart without a title reports a worksheetTitle with shown: false
//     legends: [{ zone, kind: "color" | "size" | "shape", title,
//                 content: { type: "categorical", entries: [{ label, color, image, selected }], scrollable }
//                        | { type: "quantitative", minLabel, maxLabel, centerMark, stops: [5 × "#rrggbb"] } }],
//     controls: [{ zone, kind: "filter" | "parameter", title, mode: "dropdown" | "list" | "slider" | "typeIn",
//                  multiple, shownValue, members: [{ label, selected }], membersComplete: true, readouts,
//                  search: boolean | null, classes: [] }],
//            // what each component of kind "control" reports as its content (`EvidenceControl`)
//     axes: [{ zone, chart, axes: [{ position, ticks, rect?, length? }], titles: [{ position, text }],
//              headers: [{ position, labels, levels? }], fieldLabels: [{ position, labels }],
//              map?: { basemap, metresPerPixel?, extent?: { west, south, east, north }, projection? } }],
//            // one entry per axis drawn (an axis repeated per pane is several), ticks in screen order,
//            // rect its bounds, length the extent of its scale's range; map only inside `data-rfm-map`;
//            // position: an axis's orient; a header's side (row headers "left"; column headers "top" or "bottom", as drawn, else "unknown");
//            // each side's header labels are listed level by level, outer first, each along the side;
//            // a scrolling table lists every row header, those outside its window too, and levels, how many
//            // labels each level lists: Tableau lists the rows in its own view, which may be fewer
//     tooltips: [{ zone, chart, rows, tooltips: [{ lines: [Line], actions: [] }], empty?,
//                  fields?, marks?: [{ layer, values, tooltip, reach, x?, y?, r?, lat?, lon? }], marksComplete? }],
//            // every distinct tooltip of the drawn marks (rows: how many marks have one), drawn with
//            // the chart's own tooltip box offscreen and read like any text; none when no mark can be
//            // reached by a pointer (all lie under something else on the page; empty "unreachable")
//            // or the chart draws none (empty "noRenderer"); when the list is empty otherwise, empty
//            // says why if the chart's renderer does: "notDrawn" (the chart has not drawn), "noMarks"
//            // (no mark of a layer), "noTemplate" (no layer drawn has a tooltip), "blank" (a tooltip
//            // renders no text on any mark); marks: each mark drawn, its row's values
//            // in the order of fields, the index of its tooltip (null: none), and whether the page's
//            // element at its centre is the chart's (null: not tried), for tying a tooltip to a mark;
//            // x, y that centre, of the part its pane shows, relative to the origin; on a map, r a
//            // point's radius without its stroke and lat, lon where a point was placed
//     plots: [{ zone, chart, rect }],    // each chart's data area (its panes, without axes or headers)
//     omissions: [{ zone, text }] }
//            // what the app says it leaves out (`data-rfm-omission`, a map's `data-rfm-map-note`): its own
//            // statement, never read as text and hidden for the marks; listed by G4c beside the zone
//   Line = { align, runs: [{ text, fontFamily, fontSizePx, fontWeight, italic, underline, color, cell }], rows? }
//     Computed styles: fontFamily is the first family of the stack, fontWeight a number (a weight named
//     in the family wins, as Tableau's reader has it), color "#rrggbb", cell a table cell's index or null;
//     rows how many rows the line takes on screen (texts and titles; not tooltips, drawn offscreen).
//   `__rfmProbe.isolateMarks(on)` makes the page's backgrounds transparent (all but a table's own fill, which
//   Tableau paints on its canvases too) and hides its images and the
//   axis, header and field label text and tick marks the charts draw, or undoes it: what remains is what Tableau paints
//   on the canvases its mark colours are counted on.
//   Version 6 added `evidence` and `isolateMarks`; version 7 reads axes one by one with their rectangles,
//   plots as data areas, text rows, and hides axis rules and ticks for the marks; the snapshot is unchanged.
//   Version 8 adds controls to the snapshot; the evidence is unchanged. Version 9 adds a chart's `window`
//   to the snapshot; the evidence is unchanged. Version 10 adds to the evidence
//   controls (each control component's content), each axis's length, what a map states about itself
//   (its background, corner indicators and the app's statements of an omission are hidden for the
//     marks) and `omissions`; the snapshot is unchanged. Version 12 adds `snapshot({ seen: true })`,
//     the snapshot's `seen` and each item's `hidden`; a plain snapshot and the evidence are unchanged.
//   Version 13 adds to the evidence each drawn mark's centre and, on a map, a point's radius and
//     coordinates, and the extent and projection a map states; the snapshot is unchanged.
//   Version 15 adds a layer's `labelStyles` and `labelBase` to the snapshot. Version 16 keeps the axis rulers for
//     the marks, drawn in the panes as Tableau draws them; the snapshot and the evidence are unchanged.
//   Version 17 adds a chart's grammar `order` to the snapshot; the evidence is unchanged. Version 18 lists a
//     scrolling table's row headers in full in the evidence, with each level's count; the snapshot is unchanged.
//   Version 19 adds the optional forms snapshot and a driver for opening forms and moving records;
//     chart snapshot data and the evidence are unchanged.

import type { View } from 'vega';
import { isolateMarks, readEvidence, type EvidenceChart, type ProbeEvidence } from './evidence.js';
import { formProbeDriver, readProbeForms, setFormProbeEnabled, type ProbeForm, type ProbeFormDriver } from './forms/probe.js';
import { openSeer, type ProbeHidden, type Seer } from './seen.js';
import { surfaceOrigin } from './surface.js';

export type { ProbeHidden } from './seen.js';
export type { ProbeForm, ProbeFormCell, ProbeFormControl, ProbeFormDriver, ProbeFormOpenOptions } from './forms/probe.js';

/** Version of the probe's shape. Bump when a reader must read it differently: `access form-gates` refuses any other. A truer value keeps it. */
export const PROBE_VERSION = 19;

/** Name prefix of helper marks that are not data marks (the grammar's facet placeholders, which draw nothing; a map's halos); not reported. */
export const KEEPER_MARK = 'rfm_keep';

/** Name prefix of the marks drawing nested header bands: `rfm_header_<shelf>_<field>_marks` (labels) and `…_box_marks`. */
export const HEADER_MARK = 'rfm_header_';

/** Name prefix of the Vega-Lite unit drawing a chart-grammar layer: `rfm_layer_<i>_<n>` (`n` makes it unique), so Vega names its marks `rfm_layer_<i>_<n>_marks`. */
export const LAYER_MARK = 'rfm_layer_';

/** Name prefix of the units drawing reference line `k` (`rfm_ref_line_<k>_<n>`) and reference band `k` (`rfm_ref_band_<k>_<n>`). */
export const REFERENCE_MARK = 'rfm_ref_';

/**
 * Datum key of value `i` (0 for a line or a band's `from`, 1 for a band's `to`) of the reference whose units are
 * named `mark` (`__rfm_ref_line_0_0`). Each reference has its own: Vega-Lite merges aggregates that group alike.
 */
export function referenceValueField(mark: string, i: number): string {
  return `__${mark}_${i}`;
}

/** A JSON value. Dates become ISO-8601 strings; non-finite numbers become "NaN", "Infinity", "-Infinity". */
export type ProbeValue = null | boolean | number | string | ProbeValue[] | { [key: string]: ProbeValue };

/** A rectangle in CSS pixels. */
export interface ProbeRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** One drawn item of a data mark. */
export interface ProbeItem {
  /** The data object bound to the item (after the spec's transforms), with Vega's internal id removed. */
  datum: ProbeValue;
  /** Item bounds in chart pixels: origin at the top-left of the chart's SVG, padding included. */
  bounds: ProbeRect;
  /**
   * Only in a snapshot read with `{ seen: true }`: why a viewer cannot see the item (it paints
   * nothing, or lies wholly under something on the page that is not the kit's); null when it can,
   * or when that is not known (see `seen.ts`).
   */
  hidden?: ProbeHidden | null;
}

/** One data-mark layer: a Vega mark that draws data (not an axis, legend or title). */
export interface ProbeLayer {
  /** Vega mark name, e.g. `marks` for Vega-Lite output or `rfm_layer_0_0_marks` for a Chart's layer 0; null when unnamed. */
  name: string | null;
  /** Vega mark type: `rect`, `line`, `area`, `symbol`, `arc`, `text`, `rule`, `trail`, `image`, `shape`, `path`. */
  markType: string;
  /** Items in drawing order (later items paint over earlier ones). */
  items: ProbeItem[];
}

/** A top-level scale and its current domain. */
export interface ProbeScale {
  name: string;
  /** Vega scale type, e.g. `band`, `linear`, `time`, `ordinal`. */
  type: string;
  domain: ProbeValue[];
}

/** An axis as drawn. */
export interface ProbeAxis {
  /** Name of the scale the axis draws. */
  scale: string;
  title: string | null;
  /** Tick labels in drawing order, as rendered (formatted, after any label overlap removal). */
  labels: string[];
}

/** A legend as drawn. */
export interface ProbeLegend {
  /** Legend channels and the scales behind them, e.g. `{ fill: "color" }`. */
  scales: Record<string, string>;
  /** `symbol`, `gradient` or `discrete`. */
  type: string;
  title: string | null;
  /** Entry labels in drawing order. */
  labels: string[];
}

/** A field bound to a channel or position, as declared. */
export interface GrammarBinding {
  channel: string;
  field: string;
  kind: 'discrete' | 'continuous';
}

export interface GrammarShelfField {
  field: string;
  kind: 'discrete' | 'continuous';
  role: 'dimension' | 'measure';
  dualAxis: { axis: 'primary' | 'secondary'; synchronized: boolean } | null;
}

export interface GrammarLayer {
  mark: string;
  measure: string | null;
  stack: 'on' | 'off' | 'percent';
  encodings: GrammarBinding[];
  /** The mark label's text: literal text and the fields whose values it shows, in order; `null`: no label drawn. */
  label: (string | { field: string })[] | null;
  /** The declared style of each part of `label`, in order; `null` for a part that sets none. */
  labelStyles: (ProbeTextStyle | null)[] | null;
  /** The layer's declared label style; `null` when there is neither a label nor a label style. */
  labelBase: ProbeTextStyle | null;
  /** The tooltip's text: likewise; `null`: no tooltip. */
  tooltip: (string | { field: string })[] | null;
  /** The style of each part of `tooltip`, in order; `null` for a part that sets none. */
  tooltipStyles: (ProbeTextStyle | null)[] | null;
}

export interface GrammarPaneMark {
  /** Index into `ProbeGrammar.layers`. */
  layer: number;
  mark: string;
  /** Drawn against the secondary axis of a dual axis. */
  secondary: boolean;
  /** Position bindings (x, y) of this pane followed by the layer's channel bindings. */
  encodings: GrammarBinding[];
}

export interface GrammarPane {
  row: number;
  column: number;
  x: GrammarBinding | null;
  y: GrammarBinding | null;
  marks: GrammarPaneMark[];
}

export interface GrammarReference {
  kind: 'line' | 'band';
  axis: string;
  scope: 'table' | 'pane' | 'cell';
  /**
   * One value for a line, `from` and `to` for a band: a constant (dates as ISO strings), a field the query
   * computed, or `aggregate` of a field over the marks in scope.
   */
  values: { field: string | null; value: number | string | null; aggregate: 'average' | 'median' | 'minimum' | 'maximum' | 'sum' | null }[];
  /** Name prefix of the units drawing it; their marks are `<mark>_<n>_marks` (see `REFERENCE_MARK`). */
  mark: string;
  /** The line, or a band's edges (null: no edges), with defaults applied. */
  stroke: GrammarStroke | null;
  /** A band's fill, with defaults applied; null for a line. */
  fill: { color: string; opacity: number } | null;
}

export interface GrammarStroke {
  color: string;
  opacity: number;
  width: number;
  pattern: 'solid' | 'dashed' | 'dotted';
}

/** One band of headers: the members of one discrete field, each spanning a run of facet cells. */
export interface GrammarHeaderLevel {
  field: string;
  visible: boolean;
  /** The band's height in pixels a column header level stores (absent: 20). */
  height?: number;
  /** In header order; `start` and `end` are the first and last facet cell (0-based, across or down) the member spans. */
  members: { value: string | number | boolean | null; label: string; start: number; end: number }[];
}

/** The most members {@link GrammarOrderSide} lists on one side: as many header members as Tableau's evidence reads per zone. */
export const ORDER_CAP = 10_000;

/**
 * One side's discrete headers in the order the chart lays them out: every member, those outside the
 * chart's window included, in the shape of Tableau's display order (`rfm_ir::oracle::OrderSide`).
 */
export interface GrammarOrderSide {
  /** The side's discrete fields, outer to inner: its facet levels, then the field of its band axis. */
  levels: { field: string; visible: boolean }[];
  /**
   * Every member of every level, depth first: a member is followed by its own members of the next level.
   * `parent` is the index in this list of the member it is nested in (null at level 0); `label` its text.
   */
  members: { level: number; parent: number | null; label: string }[];
  /** False when the side has more than {@link ORDER_CAP} members, and the list stops there. */
  complete: boolean;
}

/** A grammar chart as declared, before compilation. */
export interface ProbeGrammar {
  rows: GrammarShelfField[];
  columns: GrammarShelfField[];
  layers: GrammarLayer[];
  panes: GrammarPane[];
  /** Header levels of the facet on each shelf, outer to inner ([] without one). */
  headers: { rows: GrammarHeaderLevel[]; columns: GrammarHeaderLevel[] };
  /** Each side's discrete headers in display order, all of them. */
  order: { rows: GrammarOrderSide; columns: GrammarOrderSide };
  references: GrammarReference[];
  selectBy: string[];
}

/** Everything the probe reports for one chart. */
export interface ProbeChart {
  id: string;
  /** `pending` until the first render completes; `error` if compiling, parsing or rendering failed. */
  status: 'pending' | 'rendered' | 'error';
  /** The first error message when `status` is `error`, otherwise null. */
  error: string | null;
  /** Warnings logged by the grammar compiler, Vega-Lite and Vega, in order. */
  warnings: string[];
  /** Id of the enclosing zone, or null outside one. */
  zone: string | null;
  /** The chart container in viewport CSS pixels (`getBoundingClientRect`); null when detached. */
  rect: ProbeRect | null;
  layers: ProbeLayer[];
  scales: ProbeScale[];
  axes: ProbeAxis[];
  legends: ProbeLegend[];
  /** Every non-empty text item Vega drew, in drawing order (axis and legend text, text marks). */
  texts: string[];
  /** A `Chart`'s title, drawn above the plot; null when it has none, and for a `VegaChart`. */
  title: ProbeTextContent | null;
  /** The declared grammar of a `Chart`; null for a `VegaChart`. */
  grammar: ProbeGrammar | null;
  /** Which of its rows a `Chart` draws; null when it draws all of them, and for a `VegaChart`. */
  window: ProbeWindow | null;
}

/** The rows a chart draws: a scrolling table's rows in view, or the first rows within the mark budget. */
export interface ProbeWindow {
  by: 'headers' | 'rows';
  first: number;
  shown: number;
  total: number;
}

export interface ProbeLegendEntry {
  value: ProbeValue;
  label: string;
  color: string | null;
  size: number | null;
  shape: string | null;
}

export interface ProbeLegendContent {
  field: string;
  title: string;
  type: 'discrete' | 'continuous';
  entries: ProbeLegendEntry[];
  ramp: { min: number; max: number; minLabel: string; maxLabel: string; stops: { value: number; color: string }[] } | null;
  selected: ProbeValue[];
}

export interface ProbeTextRun {
  text: string;
  bold: boolean;
  italic: boolean;
  underline: boolean;
  fontFamily: string | null;
  fontSize: number | null;
  color: string | null;
}

/** A style as a template part sets it; `null` where it does not. */
export interface ProbeTextStyle {
  bold: boolean | null;
  italic: boolean | null;
  underline: boolean | null;
  fontFamily: string | null;
  fontSize: number | null;
  color: string | null;
  align: 'left' | 'center' | 'right' | null;
}

export interface ProbeTextContent {
  text: string;
  runs: ProbeTextRun[];
}

export interface ProbeImageContent {
  src: string;
  alt: string;
  fit: 'fit' | 'stretch' | 'none';
  center: boolean;
}

export interface ProbeKpiContent {
  label: string;
  value: string;
  secondary: { label: string; value: string } | null;
}

export interface ProbeButtonContent {
  action: 'navigate' | 'toggle';
  /** For a navigation button, the dashboard id its link goes to, read from the element. */
  target: string | null;
  /** For a show/hide button, whether the zones it toggles are shown. */
  shown: boolean | null;
  caption: string | null;
  image: string | null;
  tooltip: string | null;
}
export interface ProbeControlContent {
  kind: 'filter' | 'parameter';
  title: string | null;
  mode: 'dropdown' | 'list' | 'slider' | 'typeIn';
  multiple: boolean | null;
  shownValue: string | null;
  members: { label: string; selected: boolean }[];
  readouts: string[];
  /** Whether a search box is offered; null when the control does not say. */
  search: boolean | null;
}

interface ComponentBase {
  id: string;
  zone: string | null;
  rect: ProbeRect | null;
}

/** A non-chart component: a legend, a text block, an image, a KPI card, a button or a control. */
export type ProbeComponent =
  | (ComponentBase & { kind: 'color-legend' | 'size-legend' | 'shape-legend'; content: ProbeLegendContent })
  | (ComponentBase & { kind: 'text'; content: ProbeTextContent })
  | (ComponentBase & { kind: 'image'; content: ProbeImageContent })
  | (ComponentBase & { kind: 'kpi'; content: ProbeKpiContent })
  | (ComponentBase & { kind: 'button'; content: ProbeButtonContent })
  | (ComponentBase & { kind: 'control'; content: ProbeControlContent });

export type ProbeComponentKind = ProbeComponent['kind'];

/** The result of `__rfmProbe.snapshot()`. Charts and components are listed in document order (detached ones last, in mount order). */
export interface ProbeSnapshot {
  version: typeof PROBE_VERSION;
  /** Present, and true, when read with `{ seen: true }`: every item then says whether it can be seen. */
  seen?: true;
  charts: ProbeChart[];
  components: ProbeComponent[];
  forms?: ProbeForm[];
}

/** How to read a snapshot. */
export interface SnapshotOptions {
  /**
   * Also say of every drawn item whether a viewer can see it (`ProbeItem.hidden`). Slower (it reads
   * computed styles and hit-tests the page): read once, after the page has settled.
   */
  readonly seen?: boolean | undefined;
}

/** The object installed as `globalThis.__rfmProbe`. */
export interface RfmProbe {
  version: typeof PROBE_VERSION;
  snapshot(options?: SnapshotOptions): ProbeSnapshot;
  /** Reads the rendered-view evidence; rectangles relative to the element `origin` selects. */
  evidence(origin: string): ProbeEvidence;
  /** Shows only what the charts paint as marks, or everything again; see `evidence.ts`. */
  isolateMarks(on: boolean): void;
  forms?: ProbeFormDriver;
}

declare global {
  var __rfmProbe: RfmProbe | undefined;
}

/** Messages collected while a chart compiled and rendered. */
export interface RenderLog {
  readonly warnings: readonly string[];
  readonly errors: readonly string[];
}

/** What a chart component reports to the probe over its lifetime. */
export interface ChartRegistration {
  /** The chart rendered. If `log.errors` is non-empty the chart is reported as failed. */
  rendered(view: View, scaleNames: readonly string[], log: RenderLog): void;
  failed(error: unknown, log: RenderLog): void;
  dispose(): void;
}

interface Entry {
  id: string;
  element: () => Element | null;
  zone: string | null;
  grammar: () => ProbeGrammar | null;
  title: () => ProbeTextContent | null;
  window: () => ProbeWindow | null;
  tooltips: ChartInfo['tooltips'];
  judgedByLabel: () => JudgedByLabel | null;
  view: View | null;
  scaleNames: readonly string[];
  status: ProbeChart['status'];
  error: string | null;
  log: RenderLog;
}

interface ComponentEntry {
  kind: ProbeComponentKind;
  id: string;
  zone: string | null;
  element: () => Element | null;
  content: () => ProbeComponent['content'];
}

/** What a chart reports besides its rendering. */
export interface ChartInfo {
  /** Id of the enclosing zone. */
  readonly zone?: string | null | undefined;
  /** The declared grammar, read at snapshot time. */
  readonly grammar?: (() => ProbeGrammar | null) | undefined;
  /** The title as drawn, read at snapshot time. */
  readonly title?: (() => ProbeTextContent | null) | undefined;
  /** Which of its rows the chart draws, read at snapshot time; null: all of them. */
  readonly window?: (() => ProbeWindow | null) | undefined;
  /**
   * Draws every distinct tooltip of the drawn marks into `into`, as the chart shows them, for the
   * evidence reader; returns how many marks have a tooltip, the cleanup and, when the chart reports
   * them, its drawn marks with their values and tooltips.
   */
  readonly tooltips?: EvidenceChart['tooltips'] | undefined;
  /**
   * A map's data marks (`…_marks`) whose items paint nothing of their own and are judged by their
   * labels (`…_label_marks`), matched by the datum key `row`; read at snapshot time.
   */
  readonly judgedByLabel?: (() => JudgedByLabel | null) | undefined;
}

/** Data marks judged by their labels: the marks' names, and the datum key that ties a mark to its label. */
export interface JudgedByLabel {
  readonly marks: readonly string[];
  readonly row: string;
}

type ContentOf<K extends ProbeComponentKind> = Extract<ProbeComponent, { kind: K }>['content'];

const NO_LOG: RenderLog = { warnings: [], errors: [] };
const NOOP: ChartRegistration = { rendered() {}, failed() {}, dispose() {} };
const entries = new Set<Entry>();
const components = new Set<ComponentEntry>();
let enabled = false;

/** Turns the probe on and installs `globalThis.__rfmProbe`. Charts mounted earlier are not reported. */
export function enableProbe(): void {
  enabled = true;
  setFormProbeEnabled(true);
  globalThis.__rfmProbe = { version: PROBE_VERSION, snapshot, evidence, isolateMarks, forms: formProbeDriver };
}

/** Turns the probe off, forgets every registered chart and component and removes `globalThis.__rfmProbe`. */
export function disableProbe(): void {
  enabled = false;
  entries.clear();
  components.clear();
  setFormProbeEnabled(false);
  globalThis.__rfmProbe = undefined;
}

export function isProbeEnabled(): boolean {
  return enabled;
}

/** Registers a chart; a no-op while the probe is disabled. Duplicate ids are kept and reported as is. */
export function registerChart(id: string, element: () => Element | null, info: ChartInfo = {}): ChartRegistration {
  if (!enabled) return NOOP;
  const entry: Entry = {
    id,
    element,
    zone: info.zone ?? null,
    grammar: info.grammar ?? (() => null),
    title: info.title ?? (() => null),
    window: info.window ?? (() => null),
    tooltips: info.tooltips,
    judgedByLabel: info.judgedByLabel ?? (() => null),
    view: null,
    scaleNames: [],
    status: 'pending',
    error: null,
    log: NO_LOG,
  };
  entries.add(entry);
  return {
    rendered(view, scaleNames, log) {
      entry.view = view;
      entry.scaleNames = scaleNames;
      entry.log = log;
      const first = log.errors[0];
      entry.status = first === undefined ? 'rendered' : 'error';
      entry.error = first ?? null;
    },
    failed(error, log) {
      entry.view = null;
      entry.log = log;
      entry.status = 'error';
      entry.error = errorMessage(error);
    },
    dispose() {
      entries.delete(entry);
    },
  };
}

/**
 * Registers a non-chart component; a no-op while the probe is disabled. `content` is read at
 * snapshot time. Returns the function that unregisters it.
 */
export function registerComponent<K extends ProbeComponentKind>(
  kind: K,
  id: string,
  zone: string | null,
  element: () => Element | null,
  content: () => ContentOf<K>,
): () => void {
  if (!enabled) return () => {};
  const entry: ComponentEntry = { kind, id, zone, element, content };
  components.add(entry);
  return () => {
    components.delete(entry);
  };
}

/** Reads every registered chart and component; with `seen`, also whether each drawn item can be seen. */
export function snapshot(options: SnapshotOptions = {}): ProbeSnapshot {
  const seer = options.seen === true ? openSeer([...[...entries].map((e) => e.element()), ...[...components].map((c) => c.element())]) : null;
  try {
    const forms = readProbeForms();
    return {
      version: PROBE_VERSION,
      ...(seer ? { seen: true as const } : {}),
      charts: inDocumentOrder([...entries]).map((e) => readChart(e, seer)),
      components: inDocumentOrder([...components]).map(
        (c) => ({ kind: c.kind, id: c.id, zone: c.zone, rect: readRect(c.element()), content: c.content() }) as ProbeComponent,
      ),
      ...(forms.length ? { forms } : {}),
    };
  } finally {
    seer?.dispose();
  }
}

function evidenceCharts(): EvidenceChart[] {
  return inDocumentOrder([...entries]).map((e) => ({
    id: e.id,
    zone: e.zone,
    element: e.element(),
    view: e.view,
    rowHeaders: e.window()?.by === 'headers' ? (e.grammar()?.order.rows ?? null) : null,
    tooltips: e.tooltips ?? null,
  }));
}

/** Reads the rendered-view evidence of every registered chart and component. */
export function evidence(origin: string): ProbeEvidence {
  return readEvidence(
    evidenceCharts(),
    inDocumentOrder([...components]).map((c) => ({ kind: c.kind, zone: c.zone, element: c.element(), content: c.content() })),
    document.querySelector(origin),
  );
}

/**
 * Sorts registrations by the position of their elements in the document, so that the order does not
 * depend on which query answered first. Stable: detached elements keep their mount order, at the end.
 */
function inDocumentOrder<E extends { element: () => Element | null }>(list: E[]): E[] {
  const placed = list.map((entry, index) => ({ entry, index, el: entry.element() }));
  placed.sort((a, b) => {
    if (!a.el || !b.el || !a.el.isConnected || !b.el.isConnected) return Number(!a.el?.isConnected) - Number(!b.el?.isConnected) || a.index - b.index;
    if (a.el === b.el) return a.index - b.index;
    return a.el.compareDocumentPosition(b.el) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1;
  });
  return placed.map((p) => p.entry);
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function readChart(entry: Entry, seer: Seer | null): ProbeChart {
  const chart: ProbeChart = {
    id: entry.id,
    status: entry.status,
    error: entry.error,
    warnings: [...entry.log.warnings],
    zone: entry.zone,
    rect: readRect(entry.element()),
    layers: [],
    scales: [],
    axes: [],
    legends: [],
    texts: [],
    title: entry.title(),
    grammar: entry.grammar(),
    window: entry.window(),
  };
  const view = entry.view;
  if (!view) return chart;
  for (const name of entry.scaleNames) {
    const scale = view.scale(name) as { type?: string; domain?: () => unknown[] } | undefined;
    if (!scale?.domain) continue;
    chart.scales.push({ name, type: scale.type ?? 'unknown', domain: scale.domain().map((v) => toValue(v)) });
  }
  const [ox, oy] = surfaceOrigin(view);
  // vega-typings declare scenegraph() as a Scene item; at runtime it is a Scenegraph with a root mark.
  readScene((view.scenegraph() as unknown as { root: SgMark }).root, ox, oy, chart, seer);
  if (seer) judgeByLabels(chart, entry.judgedByLabel());
  return chart;
}

/**
 * Says of each item of the marks `judged` whether a viewer can see what Tableau draws for it, its
 * label: the label's own `hidden`, "clipped" when the label lies wholly outside the chart, and null
 * when the item has no label drawn. The items' own (transparent) elements are not judged.
 */
export function judgeByLabels(chart: ProbeChart, judged: JudgedByLabel | null): void {
  if (judged === null || judged.marks.length === 0) return;
  const rowOf = (item: ProbeItem): ProbeValue | undefined =>
    item.datum !== null && typeof item.datum === 'object' && !Array.isArray(item.datum) ? item.datum[judged.row] : undefined;
  const rect = chart.rect;
  const outside = (b: ProbeRect): boolean =>
    rect !== null && (b.x + b.width <= 0 || b.y + b.height <= 0 || b.x >= rect.width || b.y >= rect.height);
  for (const layer of chart.layers) {
    const name = layer.name;
    if (name === null || !judged.marks.includes(name) || !name.endsWith('_marks')) continue;
    const labelName = `${name.slice(0, -'_marks'.length)}_label_marks`;
    const labels = new Map<ProbeValue | undefined, ProbeItem>();
    for (const label of chart.layers.find((l) => l.name === labelName)?.items ?? []) labels.set(rowOf(label), label);
    for (const item of layer.items) {
      const label = rowOf(item) === undefined ? undefined : labels.get(rowOf(item));
      item.hidden = label === undefined ? null : (label.hidden ?? (outside(label.bounds) ? 'clipped' : null));
    }
  }
}

function readRect(el: Element | null): ProbeRect | null {
  if (!el?.isConnected) return null;
  const r = el.getBoundingClientRect();
  return { x: r.x, y: r.y, width: r.width, height: r.height };
}

// The subset of the Vega scenegraph the probe reads.
interface SgBounds {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}
interface SgItem {
  x?: number;
  y?: number;
  bounds?: SgBounds;
  datum?: unknown;
  text?: unknown;
  items?: SgMark[];
  /** The element Vega's SVG renderer draws the item with. */
  _svg?: unknown;
}
interface SgMark {
  marktype: string;
  role?: string;
  name?: string;
  items?: SgItem[];
}

function readScene(root: SgMark, ox: number, oy: number, chart: ProbeChart, seer: Seer | null): void {
  const readRuns = (items: SgItem[], dx: number, dy: number): ProbeItem[] | null => {
    const groups = new Map<number, { datum: Record<string, unknown>; text: string; runs: SgItem[] }>();
    for (const item of items) {
      const datum = item.datum as Record<string, unknown> | null | undefined;
      // The row index `ROW_FIELD` in grammar/compile.ts, which imports this module.
      const row = datum?.['__rfm_row'];
      const text = datum?.['__rfm_run_label'];
      // Other marks share the source row index; only folded runs have the calculated label.
      if (!datum || typeof row !== 'number' || typeof text !== 'string') return null;
      const group = groups.get(row);
      if (group) group.runs.push(item);
      else groups.set(row, { datum, text, runs: [item] });
    }
    return Array.from(groups.values(), ({ datum, text, runs }) => {
      if (text !== '') chart.texts.push(text);
      const first = runs[0]!;
      const bounds = toRect(first, dx, dy);
      let { x, y } = bounds;
      let right = x + bounds.width;
      let bottom = y + bounds.height;
      let hidden = seer?.hidden(first._svg) ?? null;
      for (let i = 1; i < runs.length; i++) {
        const run = runs[i]!;
        const r = toRect(run, dx, dy);
        x = Math.min(x, r.x);
        y = Math.min(y, r.y);
        right = Math.max(right, r.x + r.width);
        bottom = Math.max(bottom, r.y + r.height);
        const reason = seer?.hidden(run._svg) ?? null;
        if (reason === null) hidden = null;
        else if (reason === 'covered' && hidden !== null) hidden = reason;
      }
      return {
        datum: toValue(Object.fromEntries(Object.entries(datum).filter(([key]) => !key.startsWith('__rfm_run')))),
        bounds: runs.length === 1 ? bounds : { x, y, width: right - x, height: bottom - y },
        ...(seer ? { hidden } : {}),
      };
    });
  };
  const visit = (mark: SgMark, dx: number, dy: number): void => {
    const role = mark.role ?? '';
    const items = mark.items ?? [];
    const dataMark = mark.marktype !== 'group' && role === 'mark' && !(mark.name ?? '').startsWith(KEEPER_MARK);
    const runs = dataMark && mark.marktype === 'text' ? readRuns(items, dx, dy) : null;
    if (mark.marktype === 'text' && runs === null) {
      for (const item of items) {
        const text = textOf(item.text);
        if (text !== '') chart.texts.push(text);
      }
    }
    if (role === 'axis') {
      for (const item of items) chart.axes.push(readAxis(item));
    } else if (role === 'legend') {
      for (const item of items) chart.legends.push(readLegend(item));
    } else if (dataMark) {
      chart.layers.push({
        name: mark.name ?? null,
        markType: mark.marktype,
        items: runs ?? items.map((item) => ({
          datum: toValue(item.datum),
          bounds: toRect(item, dx, dy),
          ...(seer ? { hidden: seer.hidden(item._svg) } : {}),
        })),
      });
    }
    if (mark.marktype !== 'group') return;
    for (const item of items) {
      for (const child of item.items ?? []) visit(child, dx + (item.x ?? 0), dy + (item.y ?? 0));
    }
  };
  visit(root, ox, oy);
}

function readAxis(item: SgItem): ProbeAxis {
  const datum = (item.datum ?? {}) as { scale?: unknown };
  return {
    scale: typeof datum.scale === 'string' ? datum.scale : '',
    title: firstText(item, 'axis-title'),
    labels: textsWithRole(item, 'axis-label'),
  };
}

function readLegend(item: SgItem): ProbeLegend {
  const datum = (item.datum ?? {}) as { scales?: unknown; type?: unknown };
  const scales: Record<string, string> = {};
  if (datum.scales && typeof datum.scales === 'object') {
    for (const [channel, scale] of Object.entries(datum.scales)) {
      if (typeof scale === 'string') scales[channel] = scale;
    }
  }
  return {
    scales,
    type: typeof datum.type === 'string' ? datum.type : 'unknown',
    title: firstText(item, 'legend-title'),
    labels: textsWithRole(item, 'legend-label'),
  };
}

/** Text of every text item with the given role below a guide group, in drawing order. */
function textsWithRole(group: SgItem, role: string): string[] {
  const out: string[] = [];
  const visit = (mark: SgMark): void => {
    for (const item of mark.items ?? []) {
      if (mark.role === role && mark.marktype === 'text') out.push(textOf(item.text));
      for (const child of item.items ?? []) visit(child);
    }
  };
  for (const child of group.items ?? []) visit(child);
  return out;
}

function firstText(group: SgItem, role: string): string | null {
  const texts = textsWithRole(group, role).filter((t) => t !== '');
  return texts[0] ?? null;
}

function textOf(text: unknown): string {
  if (text === undefined || text === null) return '';
  if (Array.isArray(text)) return text.map((t) => String(t)).join('\n');
  if (typeof text === 'string') return text;
  return typeof text === 'number' || typeof text === 'boolean' ? String(text) : '';
}

function toRect(item: SgItem, dx: number, dy: number): ProbeRect {
  const b = item.bounds;
  if (!b || b.x2 < b.x1) return { x: dx + (item.x ?? 0), y: dy + (item.y ?? 0), width: 0, height: 0 };
  return { x: dx + b.x1, y: dy + b.y1, width: b.x2 - b.x1, height: b.y2 - b.y1 };
}

/** Converts a value to JSON as the snapshot reports it. */
export function toProbeValue(value: unknown): ProbeValue {
  return toValue(value);
}

/** Converts a value to JSON, dropping functions, symbols and cycles. */
function toValue(value: unknown, seen = new Set<object>()): ProbeValue {
  if (value === null || value === undefined) return null;
  if (typeof value === 'number') return Number.isFinite(value) ? value : String(value);
  if (typeof value === 'string' || typeof value === 'boolean') return value;
  if (typeof value === 'bigint') return value.toString();
  if (value instanceof Date) return Number.isNaN(value.getTime()) ? 'Invalid Date' : value.toISOString();
  if (typeof value !== 'object') return null;
  if (seen.has(value)) return null;
  seen.add(value);
  try {
    if (Array.isArray(value)) return value.map((v: unknown) => toValue(v, seen));
    const out: Record<string, ProbeValue> = {};
    for (const [k, v] of Object.entries(value)) {
      if (typeof v !== 'function') out[k] = toValue(v, seen);
    }
    return out;
  } finally {
    seen.delete(value);
  }
}
