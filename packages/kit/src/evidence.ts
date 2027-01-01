// The app's side of the rendered-view evidence: what a viewer of the app sees, read from the page
// in the shapes Tableau's evidence reader produces (`crates/validate/src/oracle/assets/evidence.js`),
// so that the render gates compare like with like. Read once, after the page has settled, through
// `__rfmProbe.evidence()`; see the probe's header for the shape.
//
// Text is read from the DOM with computed styles exactly as Tableau's reader reads Tableau's: a line
// is a block element (or a `<br>`-separated part of one), a run a text node with the computed style
// of its element. Axis tick labels, axis titles and header labels are drawn by Vega, so they are read
// from the scenegraph; their sides come from the axis's orient and the header group's role.

import type { View } from 'vega';
import type { DrawnMark, DrawnTooltipsEmpty } from './grammar/tooltip.js';
import type { GrammarOrderSide, ProbeRect } from './probe.js';
import { shownBox, surfaceOrigin } from './surface.js';

/** A run of text as displayed: Tableau's `TextRun`. */
export interface EvidenceRun {
  text: string;
  fontFamily: string;
  fontSizePx: number;
  fontWeight: number;
  italic: boolean;
  underline: boolean;
  color: string;
  cell: number | null;
}

/** A line of runs: Tableau's `TextLine`. */
export interface EvidenceLine {
  align: string | null;
  runs: EvidenceRun[];
  /** How many rows the line takes on screen (more than one when it wraps); absent when not measured. */
  rows?: number;
}

/** A text block as displayed; `zone` is the DOM id of the enclosing zone. */
export interface EvidenceText {
  zone: string;
  role: 'text' | 'worksheetTitle' | 'legendTitle';
  shown: boolean;
  lines: EvidenceLine[];
}

export interface EvidenceLegend {
  zone: string;
  kind: 'color' | 'size' | 'shape';
  title: string | null;
  content:
    | { type: 'categorical'; entries: { label: string; color: string | null; image: boolean; selected: boolean }[]; scrollable: boolean }
    | { type: 'quantitative'; minLabel: string | null; maxLabel: string | null; centerMark: boolean; stops: string[] };
}

/**
 * Axes, axis titles, headers and field labels of one chart. One entry in `axes` per axis drawn (an
 * axis repeated for each pane is several), its tick labels in screen order (top to bottom, left to
 * right), its rectangle relative to the origin and its length along its direction (the extent of
 * its scale's range: the pane it spans, without the labels' overhang).
 */
export interface EvidenceAxes {
  zone: string;
  chart: string;
  axes: { position: string; ticks: string[]; rect?: ProbeRect; length?: number }[];
  titles: { position: string; text: string }[];
  /**
   * Header labels per side. `levels`, given only for a scrolling table's row headers, which list every
   * row, those out of view too: how many of `labels` each level lists, outer first.
   */
  headers: { position: string; labels: string[]; levels?: number[] }[];
  fieldLabels: { position: string; labels: string[] }[];
  /**
   * When the chart is a map (inside an element marked `data-rfm-map`): whether it draws a background
   * under its marks (an element marked `data-rfm-map-background`, hidden in the marks render as
   * Tableau's basemap is), and its scale in ground metres per CSS pixel along the parallel at its
   * centre, from the map's `data-rfm-metres-per-pixel` when the map states it; the view's extent in
   * degrees (`data-rfm-map-extent="west,south,east,north"`, the plot's corners inverted through the
   * projection; west and east in [-180, 180), so east is less than west across the antimeridian)
   * and the projection's name (`data-rfm-map-projection`) when the map states them.
   */
  map?: {
    basemap: boolean;
    metresPerPixel?: number;
    extent?: { west: number; south: number; east: number; north: number };
    projection?: string;
  };
}

/** Every distinct tooltip a chart shows, one per drawn mark row, as displayed. */
export interface EvidenceTooltips {
  zone: string;
  chart: string;
  /** Marks whose rows have a tooltip. */
  rows: number;
  tooltips: { lines: EvidenceLine[]; actions: string[] }[];
  /**
   * Why `tooltips` is empty: `noRenderer` (the chart draws no tooltip at all), `unreachable` (every
   * mark tried lies under something else on the page), or what the chart's renderer says
   * ({@link DrawnTooltipsEmpty}: not drawn, no marks, no template, blank). Absent when the list is
   * not empty, or when the renderer does not say.
   */
  empty?: 'noRenderer' | 'unreachable' | DrawnTooltipsEmpty;
  /** The fields of each mark's `values`, in order: the chart's own fields. */
  fields?: string[];
  /**
   * Each mark drawn (one per layer and row): its layer, its row's values in the order of `fields`,
   * the index in `tooltips` of the tooltip a pointer on it shows (`null` for none), and whether the
   * page's element at its centre is the chart's (`null` when its centre is outside the viewport or
   * past the marks tried), so that a tooltip can be tied to the mark Tableau hovered by its values.
   * The centre is that of the part its pane shows, or of its whole box when it shows none; it is
   * stated (`x`, `y`, relative to the origin as `plots[].rect` is) when the chart has a surface;
   * on a map, a point's radius without its stroke (`r`, symbols) and the latitude and longitude it
   * was placed at (`lat`, `lon`, points; absent for filled areas, which are placed by outline).
   */
  marks?: {
    layer: number;
    values: unknown[];
    tooltip: number | null;
    reach: boolean | null;
    x?: number;
    y?: number;
    r?: number;
    lat?: number;
    lon?: number;
  }[];
  /** False when the chart draws more marks than are listed. */
  marksComplete?: boolean;
}

/**
 * Where a chart draws its marks, relative to the origin: the data area (the union of the panes),
 * without axes, headers, titles or legends; the whole Vega surface when it has no data area, and
 * for a map (inside an element marked `data-rfm-map`), whose pane is its whole surface.
 */
export interface EvidencePlot {
  zone: string;
  chart: string;
  rect: ProbeRect;
}

/**
 * What the app says it leaves out of a zone that Tableau shows (a map's "Streets not shown"): an
 * element marked `data-rfm-omission` (its value, or its text when the value is empty) or
 * `data-rfm-map-note` (its text). It is the app's own statement, not Tableau's text: never read as
 * text, hidden in the marks render, and reported here so that the scorecard lists it.
 */
export interface EvidenceOmission {
  zone: string;
  text: string;
}

export interface ProbeEvidence {
  texts: EvidenceText[];
  legends: EvidenceLegend[];
  controls: EvidenceControl[];
  axes: EvidenceAxes[];
  tooltips: EvidenceTooltips[];
  plots: EvidencePlot[];
  omissions: EvidenceOmission[];
}

/** The app's statements of an omission (see `EvidenceOmission`). */
export const OMISSION = '[data-rfm-omission], [data-rfm-map-note]';

/** What a map draws in its corners besides its marks: Tableau draws them off its mark canvases. */
const MAP_INDICATORS = '[data-rfm-unknown]';

/** Marks the element holding a chart whose table has a fill of its own (`Chart`'s `background`). */
export const TABLE_FILL = 'data-rfm-table-fill';

/**
 * A filter or parameter control as displayed: Tableau's `Control`. The app's control components
 * report it themselves (a probe component of kind `control`, whose content has this shape without
 * `zone`, `membersComplete` and `classes`): the members as listed, in order (`(All)` first when the
 * list offers it), a slider's readouts formatted as displayed, and whether a search box is offered.
 */
export interface EvidenceControl {
  zone: string;
  kind: 'filter' | 'parameter';
  title: string | null;
  mode: 'dropdown' | 'list' | 'slider' | 'typeIn';
  multiple: boolean | null;
  shownValue: string | null;
  members: { label: string; selected: boolean }[];
  /** Always true: the app reports every member, scrolled into view or not. */
  membersComplete: boolean;
  readouts: string[];
  /** Whether a search box is offered; null when the control does not say. */
  search: boolean | null;
  classes: string[];
}

/** What the evidence reader needs of a registered chart. */
export interface EvidenceChart {
  id: string;
  zone: string | null;
  element: Element | null;
  view: View | null;
  /**
   * A scrolling table's row headers in display order, every one of them, when it draws only the rows
   * in view, so that a gate can tell which rows Tableau's own view holds. Absent or null when the
   * chart draws all its rows.
   */
  rowHeaders?: GrammarOrderSide | null;
  /**
   * Renders every distinct tooltip of the drawn marks into `into`; returns the cleanup, the row
   * count, when the chart reports them its marks with their values and tooltips, and when it drew
   * none, why.
   */
  tooltips:
    | ((into: HTMLElement) => {
        rows: number;
        dispose: () => void;
        marks?: readonly DrawnMark[];
        marksComplete?: boolean;
        empty?: DrawnTooltipsEmpty;
      })
    | null;
}

/** What the evidence reader needs of a registered component. */
export interface EvidenceComponent {
  kind: string;
  zone: string | null;
  element: Element | null;
  /** The component's probe content, read when the evidence is read; a control's is its evidence. */
  content?: unknown;
}

const BLOCK = 'div, p, li, tr, h1, h2, h3, h4, h5, h6';

function round(n: number): number {
  return Math.round(n * 100) / 100;
}

function hex(css: string | null | undefined): string | null {
  const m = /rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:[,\s/]+([\d.]+))?/.exec(css ?? '');
  if (m) {
    if (m[4] !== undefined && Number(m[4]) === 0) return null;
    return '#' + [m[1], m[2], m[3]].map((c) => Math.round(Number(c)).toString(16).padStart(2, '0')).join('');
  }
  const short = /^#([0-9a-f]{3})$/i.exec(css ?? '');
  if (short?.[1]) return '#' + [...short[1]].map((c) => c + c).join('').toLowerCase();
  return /^#[0-9a-f]{6}$/i.test(css ?? '') ? (css as string).toLowerCase() : null;
}

/** Tableau's rule: a weight named in the family wins over the CSS weight. */
function weight(family: string, cssWeight: string): number {
  if (/semi-?bold/i.test(family)) return 600;
  if (/bold/i.test(family)) return 700;
  if (/medium/i.test(family)) return 500;
  if (/light/i.test(family)) return 300;
  if (cssWeight === 'bold') return 700;
  const n = parseInt(cssWeight, 10);
  return Number.isFinite(n) ? n : 400;
}

function firstFamily(css: string): string {
  return (css.split(',')[0] ?? '').trim().replace(/^["']|["']$/g, '');
}

/**
 * How many rows of text `nodes` take on screen: the distinct line boxes of their client rectangles,
 * told apart by vertical centre (Tableau's reader counts them the same way). 0 when not measurable.
 */
function rowsOf(nodes: readonly Text[]): number {
  const rects: DOMRect[] = [];
  for (const node of nodes) {
    const range = document.createRange();
    range.selectNodeContents(node);
    if (typeof range.getClientRects !== 'function') return 0;
    for (const r of range.getClientRects()) if (r.width > 0 && r.height > 0) rects.push(r);
  }
  rects.sort((a, b) => a.top + a.height / 2 - (b.top + b.height / 2));
  let rows = 0;
  let bottom = -Infinity;
  for (const r of rects) {
    const centre = r.top + r.height / 2;
    if (centre > bottom) {
      rows++;
      bottom = r.bottom;
    } else bottom = Math.max(bottom, r.bottom);
  }
  return rows;
}

/**
 * Formatted text as lines of styled runs, as Tableau's reader reads it. With `rows`, each line also
 * says how many rows it takes where it is laid out (not for text drawn offscreen at another width).
 */
export function richText(root: Element, rows = false): EvidenceLine[] {
  const lines: EvidenceLine[] = [];
  const nodes = new Map<EvidenceLine, Text[]>();
  let line: EvidenceLine | null = null;
  let container: Element | null = null;
  const open = (block: Element | null): EvidenceLine => {
    const opened: EvidenceLine = { align: (block ? getComputedStyle(block).textAlign : '') || null, runs: [] };
    lines.push(opened);
    nodes.set(opened, []);
    container = block;
    return opened;
  };
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
    acceptNode(node) {
      const element = node instanceof Element ? node : node.parentElement;
      return element?.closest(`.sr-only, script, style, svg, [data-rfm-visually-hidden], ${OMISSION}`) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT;
    },
  });
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (node instanceof Element) {
      // A break ends the line it follows; consecutive breaks do not make empty lines.
      if (node.tagName === 'BR') {
        const block = node.parentElement?.closest(BLOCK) ?? null;
        if (!line || block !== container || line.runs.length) line = open(block);
      }
      continue;
    }
    const text = (node.nodeValue ?? '').replace(/\u00a0/g, ' ');
    const element = node.parentElement;
    if (!text || !element) continue;
    const block = element.closest(BLOCK);
    const inside = block && root.contains(block) ? block : root;
    if (!line || inside !== container) line = open(inside);
    const style = getComputedStyle(element);
    const family = firstFamily(style.fontFamily);
    const cell = element.closest('td');
    if (node instanceof Text) nodes.get(line)?.push(node);
    line.runs.push({
      text,
      fontFamily: family,
      fontSizePx: round(parseFloat(style.fontSize)),
      fontWeight: weight(family, style.fontWeight),
      italic: style.fontStyle === 'italic' || style.fontStyle === 'oblique',
      underline: (style.textDecorationLine || style.textDecoration || '').includes('underline'),
      color: hex(style.color) ?? '#000000',
      cell: cell && root.contains(cell) ? cell.cellIndex : null,
    });
  }
  while (lines.length && !lines[lines.length - 1]?.runs.length) lines.pop();
  if (rows) {
    for (const l of lines) {
      const r = rowsOf(nodes.get(l) ?? []);
      if (r) l.rows = r;
    }
  }
  return lines;
}

function plain(root: Element): string {
  return richText(root)
    .map((l) => l.runs.map((r) => r.text).join(''))
    .join('\n')
    .trim();
}

function readTexts(charts: readonly EvidenceChart[], components: readonly EvidenceComponent[]): EvidenceText[] {
  const out: EvidenceText[] = [];
  for (const c of components) {
    if (c.kind !== 'text' || c.zone === null || !c.element?.isConnected) continue;
    out.push({ zone: c.zone, role: 'text', shown: true, lines: richText(c.element, true) });
  }
  for (const c of charts) {
    if (c.zone === null || !c.element?.isConnected) continue;
    const title = (c.element.closest('[data-rfm-chart]') ?? c.element).querySelector('[data-rfm-chart-title]');
    out.push({ zone: c.zone, role: 'worksheetTitle', shown: title !== null, lines: title ? richText(title, true) : [] });
  }
  for (const c of components) {
    if (!c.kind.endsWith('-legend') || c.zone === null || !c.element?.isConnected) continue;
    const title = c.element.querySelector('[data-rfm-legend-title]');
    if (title) out.push({ zone: c.zone, role: 'legendTitle', shown: true, lines: richText(title, true) });
  }
  return out;
}

/** The colour at `t` (0 to 1) along an SVG gradient's stops, interpolated in sRGB as SVG does. */
function gradientAt(stops: { offset: number; color: [number, number, number] }[], t: number): string {
  const rgb = (c: [number, number, number]): string => '#' + c.map((v) => Math.round(v).toString(16).padStart(2, '0')).join('');
  const first = stops[0];
  if (!first) return '#000000';
  if (t <= first.offset) return rgb(first.color);
  for (let i = 1; i < stops.length; i++) {
    const a = stops[i - 1];
    const b = stops[i];
    if (!a || !b || t > b.offset) continue;
    const f = b.offset === a.offset ? 1 : (t - a.offset) / (b.offset - a.offset);
    return rgb([0, 1, 2].map((k) => (a.color[k] ?? 0) + ((b.color[k] ?? 0) - (a.color[k] ?? 0)) * f) as [number, number, number]);
  }
  return rgb((stops.at(-1) ?? first).color);
}

function readLegends(components: readonly EvidenceComponent[]): EvidenceLegend[] {
  const out: EvidenceLegend[] = [];
  for (const c of components) {
    if (!c.kind.endsWith('-legend') || c.zone === null || !c.element?.isConnected) continue;
    const root = c.element;
    const title = root.querySelector('[data-rfm-legend-title]');
    const kind = c.kind.slice(0, -'-legend'.length) as EvidenceLegend['kind'];
    const gradient = root.querySelector('linearGradient');
    let content: EvidenceLegend['content'];
    if (gradient) {
      const stops = [...gradient.querySelectorAll('stop')].flatMap((s) => {
        const color = hex(s.getAttribute('stop-color')) ?? hex(getComputedStyle(s).stopColor);
        const m = color ? /^#(..)(..)(..)$/.exec(color) : null;
        if (!m) return [];
        return [{ offset: Number(s.getAttribute('offset') ?? 0), color: [1, 2, 3].map((k) => parseInt(m[k] ?? '0', 16)) as [number, number, number] }];
      });
      const labels = [...root.querySelectorAll('[data-rfm-legend-ramp-label]')].map((e) => (e.textContent ?? '').trim());
      content = {
        type: 'quantitative',
        minLabel: labels[0] ?? null,
        maxLabel: labels[1] ?? null,
        centerMark: false,
        stops: stops.length ? [0, 0.25, 0.5, 0.75, 1].map((t) => gradientAt(stops, t)) : [],
      };
    } else {
      content = {
        type: 'categorical',
        entries: [...root.querySelectorAll('li')].map((item) => {
          const swatch = item.querySelector('svg');
          const fill = kind === 'color' ? swatch?.querySelector('rect') : null;
          return {
            label: (item.querySelector('[data-rfm-legend-label]')?.textContent ?? item.textContent ?? '').replace(/\u00a0/g, ' ').trim(),
            color: fill ? hex(fill.getAttribute('fill')) ?? hex(getComputedStyle(fill).fill) : null,
            image: kind !== 'color',
            selected: item.getAttribute('aria-selected') === 'true',
          };
        }),
        scrollable: false,
      };
    }
    out.push({ zone: c.zone, kind, title: title ? plain(title) : null, content });
  }
  return out;
}

const CONTROL_MODES: readonly string[] = ['dropdown', 'list', 'slider', 'typeIn'];

/**
 * The controls the app's control components report (kind `control`). A content that is not a
 * control's shape is skipped: the gate then finds Tableau's control missing, never a pass.
 */
function readControls(components: readonly EvidenceComponent[]): EvidenceControl[] {
  const out: EvidenceControl[] = [];
  for (const c of components) {
    if (c.kind !== 'control' || c.zone === null || !c.element?.isConnected) continue;
    const content = c.content as Partial<Record<keyof EvidenceControl, unknown>> | null | undefined;
    if (!content || (content.kind !== 'filter' && content.kind !== 'parameter') || !CONTROL_MODES.includes(String(content.mode))) continue;
    const text = (v: unknown): string | null => (typeof v === 'string' ? v : null);
    const flag = (v: unknown): boolean | null => (typeof v === 'boolean' ? v : null);
    const members = Array.isArray(content.members) ? (content.members as { label?: unknown; selected?: unknown }[]) : [];
    out.push({
      zone: c.zone,
      kind: content.kind,
      title: text(content.title),
      mode: content.mode as EvidenceControl['mode'],
      multiple: flag(content.multiple),
      shownValue: text(content.shownValue),
      members: members.map((m) => ({ label: text(m.label) ?? '', selected: m.selected === true })),
      membersComplete: true,
      readouts: Array.isArray(content.readouts) ? content.readouts.map(String) : [],
      search: flag(content.search),
      classes: [],
    });
  }
  return out;
}

// The subset of the Vega scenegraph read here.
interface SgItem {
  x?: number;
  y?: number;
  width?: number;
  height?: number;
  orient?: unknown;
  text?: unknown;
  datum?: Record<string, unknown>;
  bounds?: { x1: number; y1: number; x2: number; y2: number };
  items?: SgMark[];
}
interface SgMark {
  marktype: string;
  role?: string;
  name?: string;
  clip?: boolean;
  group?: SgItem;
  items?: SgItem[];
}

function textOf(text: unknown): string {
  if (text === undefined || text === null) return '';
  if (Array.isArray(text)) return text.map((t) => String(t)).join(' ');
  return typeof text === 'string' || typeof text === 'number' || typeof text === 'boolean' ? String(text) : '';
}

/** Non-empty texts of the text marks with `role` below `item`, with their absolute positions. */
function placedTexts(item: SgItem, role: string | null, x0: number, y0: number): { text: string; x: number; y: number }[] {
  const out: { text: string; x: number; y: number }[] = [];
  const visit = (mark: SgMark, dx: number, dy: number): void => {
    for (const child of mark.items ?? []) {
      if (mark.marktype === 'text' && (role === null || mark.role === role)) {
        const text = textOf(child.text).trim();
        if (text) out.push({ text, x: dx + (child.x ?? 0), y: dy + (child.y ?? 0) });
      }
      if (mark.marktype === 'group') for (const m of child.items ?? []) visit(m, dx + (child.x ?? 0), dy + (child.y ?? 0));
    }
  };
  for (const m of item.items ?? []) visit(m, x0 + (item.x ?? 0), y0 + (item.y ?? 0));
  return out;
}

const HEADER_SIDE: Readonly<Record<string, string>> = {
  'column-header': 'top',
  'column-footer': 'bottom',
  'row-header': 'left',
  'row-footer': 'right',
};
const FIELD_LABEL_SIDE: Readonly<Record<string, string>> = { 'column-title': 'top', 'row-title': 'left' };
const BAND = /^rfm_header_(rows|columns)_/;
/** Everything nested headers draw beside the panes: bands, their field labels, a strip that holds labels. */
const BESIDE_PANES = /^rfm_header_/;
/** A nested header band's field label (only row levels draw one). */
const BAND_FIELD_LABEL = /^rfm_header_label_(rows|columns)_/;

/** Appends `texts` to the group of `list` on `position`, creating it when needed. */
function onSide(list: { position: string; labels: string[] }[], position: string, texts: readonly string[]): void {
  if (!texts.length) return;
  const group = list.find((g) => g.position === position);
  if (group) group.labels.push(...texts);
  else list.push({ position, labels: [...texts] });
}

/** Whether an axis draws a band or point scale (a discrete field). */
function discreteAxis(view: View, axis: SgItem): boolean {
  const scale = axis.datum?.['scale'];
  if (typeof scale !== 'string') return false;
  try {
    return typeof (view.scale(scale) as { bandwidth?: unknown } | undefined)?.bandwidth === 'function';
  } catch {
    return false;
  }
}

/**
 * An axis's length along its direction: the extent of its scale's range (the pane it spans), not
 * its bounds, which also hold the overhang of the first and last labels. Null when unknown.
 */
function axisLength(view: View, axis: SgItem): number | null {
  const scale = axis.datum?.['scale'];
  if (typeof scale !== 'string') return null;
  try {
    const range = (view.scale(scale) as { range?: () => unknown } | undefined)?.range?.();
    if (!Array.isArray(range) || range.length < 2) return null;
    const [a, b] = [Number(range[0]), Number(range[range.length - 1])];
    return Number.isFinite(a) && Number.isFinite(b) ? round(Math.abs(b - a)) : null;
  } catch {
    return null;
  }
}

/** Where the Vega surface's coordinates start, relative to the origin; null without a surface. */
type Offset = { x: number; y: number } | null;

function readAxes(chart: EvidenceChart, offset: Offset): EvidenceAxes | null {
  if (!chart.view || chart.zone === null) return null;
  const axes: EvidenceAxes['axes'] = [];
  const titles: { position: string; text: string }[] = [];
  const fieldLabels: { position: string; labels: string[] }[] = [];
  // Header labels with their side, level (bands in order of appearance, outer first; a facet's own
  // header after them) and place along the side.
  const headers: { side: string; level: number; text: string; at: number }[] = [];
  const bands: string[] = [];
  const panes = dataArea(chart.view, BESIDE_PANES);
  // A column band's side, from where its label lies; one drawn over the panes is on neither side.
  const columnSide = (y: number): string => (panes && y <= panes.y1 ? 'top' : panes && y >= panes.y2 ? 'bottom' : 'unknown');
  const visit = (mark: SgMark, dx: number, dy: number): void => {
    const role = mark.role ?? '';
    const name = mark.name ?? '';
    const fieldLabel = BAND_FIELD_LABEL.exec(name);
    if (fieldLabel && mark.marktype === 'text') {
      for (const item of mark.items ?? []) onSide(fieldLabels, fieldLabel[1] === 'rows' ? 'left' : 'top', [textOf(item.text).trim()].filter(Boolean));
      return;
    }
    const band = BAND.exec(name);
    if (band && mark.marktype === 'text') {
      if (!bands.includes(name)) bands.push(name);
      for (const item of mark.items ?? []) {
        const [text, x, y] = [textOf(item.text).trim(), dx + (item.x ?? 0), dy + (item.y ?? 0)];
        if (text) headers.push({ level: bands.indexOf(name), text, ...(band[1] === 'rows' ? { side: 'left', at: y } : { side: columnSide(y), at: x }) });
      }
      return;
    }
    for (const item of mark.items ?? []) {
      if (role === 'axis') {
        const orient = typeof item.orient === 'string' ? item.orient : 'unknown';
        const labels = placedTexts(item, 'axis-label', dx, dy);
        const axisTitles = placedTexts(item, 'axis-title', dx, dy);
        if (discreteAxis(view, item)) {
          // A discrete field's axis is what Tableau draws as headers, its title as the field label.
          const across = orient === 'left' || orient === 'right';
          for (const t of labels) headers.push({ side: orient, level: Number.MAX_SAFE_INTEGER, text: t.text, at: across ? t.y : t.x });
          for (const t of axisTitles) {
            // A column field label drawn above the plot, though its headers lie below it.
            const side = orient === 'bottom' && t.y < dy + (item.y ?? 0) ? 'top' : orient;
            if (fieldLabels.find((g) => g.position === side)?.labels.at(-1) !== t.text) onSide(fieldLabels, side, [t.text]);
          }
        } else if (labels.length) {
          // One axis per axis drawn, its labels in screen order, placed by its bounds.
          const vertical = orient === 'left' || orient === 'right';
          const ordered = [...labels].sort((a, b) => (vertical ? a.y - b.y : a.x - b.x));
          const b = item.bounds;
          const placed = offset && b && [b.x1, b.y1, b.x2, b.y2].every(Number.isFinite) && b.x2 >= b.x1 && b.y2 >= b.y1;
          const length = axisLength(view, item);
          axes.push({
            position: orient,
            ticks: ordered.map((t) => t.text),
            ...(length !== null ? { length } : {}),
            ...(placed ? { rect: { x: round(offset.x + dx + b.x1), y: round(offset.y + dy + b.y1), width: round(b.x2 - b.x1), height: round(b.y2 - b.y1) } } : {}),
          });
          for (const t of axisTitles) titles.push({ position: orient, text: t.text });
        } else {
          for (const t of axisTitles) titles.push({ position: orient, text: t.text });
        }
        continue;
      }
      const fieldSide = FIELD_LABEL_SIDE[role];
      if (fieldSide !== undefined) {
        onSide(fieldLabels, fieldSide, placedTexts(item, null, dx, dy).map((t) => t.text));
        continue;
      }
      const side = HEADER_SIDE[role];
      if (side !== undefined) {
        // A header cell's label is its group's title; axes in a header group are read as axes below.
        const cell = { ...item, items: (item.items ?? []).filter((m) => m.role !== 'axis') };
        for (const t of placedTexts(cell, 'title-text', dx, dy)) {
          headers.push({ side, level: Number.MAX_SAFE_INTEGER, text: t.text, at: side === 'left' || side === 'right' ? t.y : t.x });
        }
      }
      if (mark.marktype === 'group') for (const child of item.items ?? []) visit(child, dx + (item.x ?? 0), dy + (item.y ?? 0));
    }
  };
  const view = chart.view;
  const [ox, oy] = surfaceOrigin(view);
  visit((view.scenegraph() as unknown as { root: SgMark }).root, ox, oy);
  const headerGroups: EvidenceAxes['headers'] = [];
  const rowHeaders = chart.rowHeaders;
  for (const side of new Set(headers.map((h) => h.side))) {
    if (rowHeaders && side === 'left') {
      // The rows in view are a window of the table's: list every header, each visible level in turn,
      // with each level's count, so that a gate can tell Tableau's own window of the same rows.
      const levels = rowHeaders.levels.flatMap((level, i) =>
        level.visible ? [rowHeaders.members.filter((m) => m.level === i && m.label.trim()).map((m) => m.label.trim())] : [],
      );
      if (levels.some((labels) => labels.length)) headerGroups.push({ position: side, labels: levels.flat(), levels: levels.map((labels) => labels.length) });
      continue;
    }
    const ofSide = headers.filter((h) => h.side === side);
    const levels = [...new Set(ofSide.map((h) => h.level))].sort((a, b) => a - b);
    onSide(
      headerGroups,
      side,
      levels.flatMap((level) =>
        ofSide
          .filter((h) => h.level === level)
          .sort((a, b) => a.at - b.at)
          .map((h) => h.text),
      ),
    );
  }
  const map = readMap(chart.element);
  return {
    zone: chart.zone,
    chart: chart.id,
    axes,
    titles,
    headers: headerGroups,
    fieldLabels,
    ...(map ? { map } : {}),
  };
}

/** What a map states about itself (see `EvidenceAxes.map`); null when the chart is not a map. */
function readMap(element: Element | null): EvidenceAxes['map'] | null {
  const root = element?.closest('[data-rfm-map]');
  if (!root) return null;
  const metres = Number(root.getAttribute('data-rfm-metres-per-pixel'));
  const corners = (root.getAttribute('data-rfm-map-extent') ?? '').split(',').map((v) => (v.trim() === '' ? NaN : Number(v)));
  const [west, south, east, north] = corners;
  const extent =
    corners.length === 4 && corners.every(Number.isFinite) && west !== undefined && south !== undefined && east !== undefined && north !== undefined
      ? { west, south, east, north }
      : null;
  const projection = root.getAttribute('data-rfm-map-projection');
  return {
    basemap: root.querySelector('[data-rfm-map-background]') !== null,
    ...(Number.isFinite(metres) && metres > 0 ? { metresPerPixel: metres } : {}),
    ...(extent ? { extent } : {}),
    ...(projection ? { projection } : {}),
  };
}

/** Centres of the marks a view draws (not its guides), each of the part its pane shows, in the view's coordinates. */
function markCentres(view: View): { x: number; y: number }[] {
  const out: { x: number; y: number }[] = [];
  const visit = (mark: SgMark, dx: number, dy: number): void => {
    for (const item of mark.items ?? []) {
      const b = shownBox(mark, item.bounds);
      if (mark.role === 'mark' && mark.marktype !== 'group' && b) out.push({ x: dx + (b.x1 + b.x2) / 2, y: dy + (b.y1 + b.y2) / 2 });
      if (mark.marktype === 'group') for (const m of item.items ?? []) visit(m, dx + (item.x ?? 0), dy + (item.y ?? 0));
    }
  };
  const [ox, oy] = surfaceOrigin(view);
  visit((view.scenegraph() as unknown as { root: SgMark }).root, ox, oy);
  return out;
}

/**
 * The whole surface a view draws on, padding included, in the view's coordinates. A map's pane is
 * its surface, as Tableau's is its zone: the frame inside the padding is only what the projection
 * fits, and the map draws past it to the surface's edges.
 */
function surfaceArea(view: View): { x1: number; y1: number; x2: number; y2: number } {
  const [ox, oy] = surfaceOrigin(view);
  const padding = view.padding();
  const [right, bottom] = typeof padding === 'number' ? [padding, padding] : [padding.right ?? 0, padding.bottom ?? 0];
  return { x1: 0, y1: 0, x2: ox + view.width() + right, y2: oy + view.height() + bottom };
}

/**
 * The data area: the union of the frames of the groups that draw marks themselves (the panes), in
 * the view's coordinates; null when no group does. Marks named as `beside` are not panes: header bands.
 */
function dataArea(view: View, beside = BAND): { x1: number; y1: number; x2: number; y2: number } | null {
  let area: { x1: number; y1: number; x2: number; y2: number } | null = null;
  const visit = (mark: SgMark, dx: number, dy: number): void => {
    if (mark.marktype !== 'group') return;
    for (const item of mark.items ?? []) {
      const x = dx + (item.x ?? 0);
      const y = dy + (item.y ?? 0);
      const children = item.items ?? [];
      const pane = children.some((m) => m.role === 'mark' && m.marktype !== 'group' && !beside.test(m.name ?? ''));
      const [w, h] = [item.width ?? 0, item.height ?? 0];
      if (pane && w > 0 && h > 0) {
        area = area
          ? { x1: Math.min(area.x1, x), y1: Math.min(area.y1, y), x2: Math.max(area.x2, x + w), y2: Math.max(area.y2, y + h) }
          : { x1: x, y1: y, x2: x + w, y2: y + h };
      }
      for (const m of children) visit(m, x, y);
    }
  };
  const [ox, oy] = surfaceOrigin(view);
  visit((view.scenegraph() as unknown as { root: SgMark }).root, ox, oy);
  return area;
}

/** How many of a chart's marks are tried for a pointer: spread evenly over them. */
const REACH_SAMPLE = 64;

/**
 * Whether a pointer can reach the chart's marks: false when every mark tried lies under something
 * else on the page (a floating zone above it, say), where a viewer's hover never shows its
 * tooltips, as Tableau's never show there either. Marks outside the viewport are not tried; with
 * none tried the chart counts as reachable.
 */
function reachable(chart: EvidenceChart): boolean {
  const surface = chart.element?.querySelector('svg.marks');
  if (!chart.view || !chart.element || !surface || typeof document.elementFromPoint !== 'function') return true;
  const origin = surface.getBoundingClientRect();
  const centres = markCentres(chart.view);
  const step = Math.max(1, Math.ceil(centres.length / REACH_SAMPLE));
  let tried = 0;
  for (let i = 0; i < centres.length; i += step) {
    const x = origin.left + (centres[i]?.x ?? 0);
    const y = origin.top + (centres[i]?.y ?? 0);
    if (x < 0 || y < 0 || x >= window.innerWidth || y >= window.innerHeight) continue;
    tried++;
    const hit = document.elementFromPoint(x, y);
    if (hit && chart.element.contains(hit)) return true;
  }
  return tried === 0;
}

/** The marks whose reach is tried, per chart: past these, a mark's reach is not stated. */
const REACH_MARKS = 2000;

/**
 * A chart's drawn marks as the evidence reports them: the fields in order, each mark's values in
 * that order, and whether the page's element at its centre is the chart's.
 */
function drawnMarks(chart: EvidenceChart, marks: readonly DrawnMark[], offset: Offset): Pick<EvidenceTooltips, 'fields' | 'marks'> {
  const fields = [...new Set(marks.flatMap((m) => Object.keys(m.values)))].sort();
  const element = chart.element;
  const surface = element?.querySelector('svg.marks');
  const origin = surface?.getBoundingClientRect();
  const canHit = !!origin && !!element && typeof document.elementFromPoint === 'function';
  return {
    fields,
    marks: marks.map((m, i) => {
      let reach: boolean | null = null;
      if (canHit && i < REACH_MARKS) {
        const x = origin.left + m.x;
        const y = origin.top + m.y;
        if (x >= 0 && y >= 0 && x < window.innerWidth && y < window.innerHeight) {
          const hit = document.elementFromPoint(x, y);
          reach = !!hit && element.contains(hit);
        }
      }
      const finite = (v: number | undefined): v is number => typeof v === 'number' && Number.isFinite(v);
      return {
        layer: m.layer,
        values: fields.map((f) => m.values[f] ?? null),
        tooltip: m.tooltip,
        reach,
        ...(offset ? { x: round(offset.x + m.x), y: round(offset.y + m.y) } : {}),
        ...(finite(m.r) && m.r >= 0 ? { r: round(m.r) } : {}),
        ...(finite(m.lat) && finite(m.lon) ? { lat: m.lat, lon: m.lon } : {}),
      };
    }),
  };
}

/** The app's statements of an omission in the zones of the charts and components (see `EvidenceOmission`). */
function readOmissions(charts: readonly EvidenceChart[], components: readonly EvidenceComponent[]): EvidenceOmission[] {
  const out: EvidenceOmission[] = [];
  const zones = new Set([...charts, ...components].flatMap((c) => (c.zone === null ? [] : [c.zone])));
  for (const at of document.querySelectorAll('[data-rfm-zone]')) {
    const zone = at.getAttribute('data-rfm-zone');
    if (zone === null || !zones.has(zone)) continue;
    for (const el of at.querySelectorAll(OMISSION)) {
      if (el.closest('[data-rfm-zone]') !== at) continue;
      const stated = el.getAttribute('data-rfm-omission');
      const text = (stated || el.textContent || '').replace(/\s+/g, ' ').trim();
      if (text) out.push({ zone, text });
    }
  }
  return out;
}

function relative(el: Element, origin: DOMRect): ProbeRect {
  const r = el.getBoundingClientRect();
  return { x: round(r.left - origin.left), y: round(r.top - origin.top), width: round(r.width), height: round(r.height) };
}

/** Reads the evidence of every chart and component; rectangles are relative to `origin`. */
export function readEvidence(charts: readonly EvidenceChart[], components: readonly EvidenceComponent[], origin: Element | null): ProbeEvidence {
  const box = origin?.getBoundingClientRect() ?? new DOMRect(0, 0, 0, 0);
  const evidence: ProbeEvidence = {
    texts: readTexts(charts, components),
    legends: readLegends(components),
    controls: readControls(components),
    axes: [],
    tooltips: [],
    plots: [],
    omissions: readOmissions(charts, components),
  };
  const holder = document.createElement('div');
  holder.setAttribute('aria-hidden', 'true');
  holder.style.position = 'fixed';
  holder.style.left = '-10000px';
  holder.style.top = '0';
  document.body.appendChild(holder);
  try {
    for (const chart of charts) {
      if (chart.zone === null || !chart.element?.isConnected) continue;
      const surface = chart.element.querySelector('svg.marks');
      const at = surface?.getBoundingClientRect();
      const offset: Offset = at ? { x: at.left - box.left, y: at.top - box.top } : null;
      const axes = readAxes(chart, offset);
      if (axes) evidence.axes.push(axes);
      if (surface && offset) {
        const area = chart.view ? (chart.element.closest('[data-rfm-map]') ? surfaceArea(chart.view) : dataArea(chart.view)) : null;
        const rect = area
          ? { x: round(offset.x + area.x1), y: round(offset.y + area.y1), width: round(area.x2 - area.x1), height: round(area.y2 - area.y1) }
          : relative(surface, box);
        evidence.plots.push({ zone: chart.zone, chart: chart.id, rect });
      }
      if (!chart.tooltips) {
        evidence.tooltips.push({ zone: chart.zone, chart: chart.id, rows: 0, tooltips: [], empty: 'noRenderer' });
        continue;
      }
      if (!reachable(chart)) {
        evidence.tooltips.push({ zone: chart.zone, chart: chart.id, rows: 0, tooltips: [], empty: 'unreachable' });
        continue;
      }
      const into = document.createElement('div');
      holder.appendChild(into);
      const drawn = chart.tooltips(into);
      try {
        const tooltips = [...into.querySelectorAll('[data-rfm-tooltip]')].map((t) => ({ lines: richText(t), actions: [] }));
        const entry: EvidenceTooltips = { zone: chart.zone, chart: chart.id, rows: drawn.rows, tooltips };
        if (tooltips.length === 0 && drawn.empty) entry.empty = drawn.empty;
        if (drawn.marks) Object.assign(entry, drawnMarks(chart, drawn.marks, offset), { marksComplete: drawn.marksComplete !== false });
        evidence.tooltips.push(entry);
      } finally {
        drawn.dispose();
      }
    }
  } finally {
    holder.remove();
  }
  return evidence;
}

/** The text a chart draws outside its marks: axis labels and titles, header and field labels. */
export const GUIDE_TEXT = ['.role-axis-label text', '.role-axis-title text', '.role-title-text text', '[class*="rfm_header_"] text'].join(', ');

/** An axis's tick marks. */
const AXIS_TICKS = '.role-axis-tick';

const ISOLATE_ID = 'rfm-isolate-marks';

/**
 * Shows only what Tableau draws on the canvases its mark colours are counted on (or, with `on`
 * false, everything again): the page's backgrounds become transparent, images are hidden and the
 * text a chart draws outside its marks is hidden, with the axes' tick marks (Tableau draws those
 * with the axes, outside the panes). Rulers, gridlines, zero lines, reference lines and mark labels
 * stay: Tableau draws them in the panes, and they are counted there as guides. A map's background
 * (`data-rfm-map-background`) is hidden, as Tableau's basemap is, and so are its corner indicators
 * and the app's statements of an omission (`OMISSION`), which Tableau does not draw on its mark
 * canvases, nor a failed chart's statement (`data-rfm-failure`).
 * A table's own fill (`TABLE_FILL`) stays: Tableau paints a worksheet's shading on its
 * canvases too. A screenshot with a
 * transparent page background then has opaque pixels only where a chart paints.
 */
export function isolateMarks(on: boolean): void {
  document.getElementById(ISOLATE_ID)?.remove();
  if (!on) return;
  const style = document.createElement('style');
  style.id = ISOLATE_ID;
  style.textContent = [
    `html, body, body *:not([${TABLE_FILL}] > svg) { background: transparent !important; border-color: transparent !important; box-shadow: none !important; }`,
    `${GUIDE_TEXT}, ${AXIS_TICKS}, img, [data-rfm-map-background], ${MAP_INDICATORS}, ${OMISSION}, [data-rfm-failure] { visibility: hidden !important; }`,
  ].join('\n');
  document.head.appendChild(style);
}