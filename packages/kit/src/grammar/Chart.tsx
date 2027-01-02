import {
  Children,
  Fragment,
  isValidElement,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactElement,
  type ReactNode,
} from 'react';
import type { ScenegraphEvent, View } from 'vega';
import { belowTitle, ChartFailure, UNSEEN } from '../ChartFailure.js';
import { TABLE_FILL } from '../evidence.js';
import { isFieldUse, type Field, type ShelfItem } from '../fields.js';
import { drawWithFonts, fontWarning } from '../fonts.js';
import { useZoneId, useZoneSize } from '../layout.js';
import { errorMessage, HEADER_MARK, LAYER_MARK, registerChart, type ChartRegistration } from '../probe.js';
import { CollectingLogger, createChartView, type Row } from '../render.js';
import { dropHighlight, noteHighlight } from '../state/probe.js';
import { resolveRuns, TEXT_DEFAULTS, textContent, TitleView, type Paragraph } from '../text.js';
import { markStage } from '../timing.js';
import { compileGrammar, DATASET, FOCUS_SIGNAL, PLACEHOLDER_FIELD, ROW_FIELD, SELECTED_SIGNAL, type CompiledGrammar, type CompileOptions } from './compile.js';
import { memberKey, type Member } from './scales.js';
import { hasTile } from './tiles.js';
import { drawAllTooltips, focusTooltip, pathRows, pointerTooltip, TooltipBox, type TooltipState } from './tooltip.js';
import { isTotalRow, totalRows, type ChartTotal } from './totals.js';
import type {
  AxisDescription,
  ChartDescription,
  DividerDescription,
  HeaderDescription,
  LayerDescription,
  ReferenceBandDescription,
  ReferenceLineDescription,
} from './types.js';
import { OrderRowsContext, RowWindowContext, ScrollClipContext, rowHeaders, rowTable, withinBudget, type RowWindow } from './window.js';

/** The field values of one selected mark (or legend entry), by field name. */
export type SelectionTuple = Readonly<Record<string, Member>>;
/** A selection: one tuple per selected mark. Empty: nothing selected. */
export type Selection = readonly SelectionTuple[];

/** A selected mark as the chart drew it, one per tuple of the {@link Selection} it comes with. */
export interface SelectedMark {
  /**
   * The chart's layer that drew it (the index of its `Layer` child); `null` when the chart cannot
   * say (a mark chosen by the keyboard on a chart whose layers draw the same rows).
   */
  readonly layer: number | null;
  /** Its row's values by field name; on a line or area, the nearest drawn point's that tied points agree on. */
  readonly values: SelectionTuple;
}

/** Default size outside a zone when no `width`/`height` is given. */
export const DEFAULT_CHART_SIZE = { width: 400, height: 300 } as const;

/** A marks card. Renders nothing by itself; {@link Chart} reads it. */
export function Layer(props: LayerDescription): null {
  void props;
  return null;
}

/** Formatting and range of a continuous axis. Renders nothing by itself. */
export function Axis(props: AxisDescription): null {
  void props;
  return null;
}

/** Formatting and member order of a discrete field's headers. Renders nothing by itself. */
export function Header(props: HeaderDescription): null {
  void props;
  return null;
}

/** A reference line on a continuous axis. Renders nothing by itself. */
export function ReferenceLine(props: ReferenceLineDescription): null {
  void props;
  return null;
}

/** A reference band on a continuous axis. Renders nothing by itself. */
export function ReferenceBand(props: ReferenceBandDescription): null {
  void props;
  return null;
}

/** Lines between a shelf's header groups. Renders nothing by itself. */
export function Divider(props: DividerDescription): null {
  void props;
  return null;
}

export interface ChartProps {
  /** Stable, unique chart id; the probe reports the chart under it. */
  id: string;
  /** The query's rows, in the order the query returns them. */
  data: readonly Row[];
  /**
   * The Measure Names titles a control keeps: explicit Measure Names scales list only these,
   * keeping each member's colour, shape or size. Absent: no mask.
   */
  keptMeasureNames?: readonly string[] | undefined;
  /** Rows shelf: discrete fields first (outer to inner), then continuous fields or dual axes. */
  rows?: readonly ShelfItem[] | undefined;
  /** Columns shelf, same rules as rows. */
  columns?: readonly ShelfItem[] | undefined;
  /**
   * The column saying which grain each row is at, when the query returns several grains as one
   * result; each `Layer` then names the `grain` whose rows it draws.
   */
  grain?: Field | undefined;
  /**
   * Drawn above the plot, which takes the rest of the height: one line of text, or paragraphs of
   * styled runs as a {@link TextBlock} takes them, from the same base style.
   */
  title?: string | readonly Paragraph[] | undefined;
  /**
   * What Tableau shows and this chart does not, in the app's words. A mark of 16 px in the plot's
   * top right corner, which takes no room, shows them under the pointer, with the focus and on a
   * tap. A plot smaller than the mark has them only in the chart's description.
   */
  omission?: string | undefined;
  /** Fields a selected mark reports. Default: the dimensions used discretely on shelves, color, size, shape and detail. */
  selectBy?: readonly Field[] | undefined;
  /**
   * The fill behind the table (headers, axes and panes; not the title), a CSS colour: Tableau's
   * worksheet shading, `transparent` for its "None". Default white. It is part of what the chart
   * paints, so the probe's marks render keeps it, as Tableau's canvas keeps the sheet's fill.
   */
  background?: string | undefined;
  /** A 1 px line round each pane, a CSS colour, as Tableau's clean theme draws it. Default none. */
  paneBorder?: string | undefined;
  /**
   * Called when the user selects marks (click, Shift/Ctrl/Cmd-click to add, Enter/Space on the
   * focused mark) or clears the selection, with the marks the tuples come from. A string it returns
   * refuses the selection: the chart shows it and keeps the selection it had.
   */
  onSelect?: ((selection: Selection, marks: readonly SelectedMark[]) => unknown) | undefined;
  /**
   * Marks to highlight: matching marks keep their opacity, the others are dimmed. A tuple matches a
   * mark when every field it names (and the chart has) is equal. Given: controlled; omitted: the
   * chart highlights its own selection.
   */
  selected?: Selection | undefined;
  /** Marks an action highlights in addition to the chart's own selection. */
  highlight?: Selection | undefined;
  /** Size in pixels. Default: the enclosing zone's inner size, else {@link DEFAULT_CHART_SIZE}. */
  width?: number | undefined;
  height?: number | undefined;
  /**
   * Placed with Tableau's Standard fit: columns of one discrete field over continuous rows take
   * Tableau's fixed width per column and leave the rest of the zone blank, as Tableau does on a
   * worksheet's own tab with no fit chosen. Default: the chart fills its zone.
   */
  standard?: boolean | undefined;
  /**
   * Grand totals drawn after the chart's rows, each from its own query's rows, under a header of
   * its label: a row of totals below the table, a column of totals to its right.
   */
  totals?: readonly ChartTotal[] | undefined;
  className?: string | undefined;
  /** `Layer`, `Axis`, `Header`, `ReferenceLine`, `ReferenceBand` and `Divider` elements, in any order (fragments allowed). */
  children?: ReactNode;
}

/** Reads the descriptor children into a chart description. */
export function describeChart(props: Pick<ChartProps, 'id' | 'rows' | 'columns' | 'grain' | 'selectBy' | 'background' | 'paneBorder' | 'children'>): ChartDescription {
  return describeChartWithKeptMeasureNames(props, undefined);
}

/** Reads the descriptor used by the chart and its scrolling table. */
export function describeChartWithKeptMeasureNames(
  props: Parameters<typeof describeChart>[0],
  keptMeasureNames: readonly string[] | undefined,
): ChartDescription {
  const layers: LayerDescription[] = [];
  const axes: AxisDescription[] = [];
  const headers: HeaderDescription[] = [];
  const referenceLines: ReferenceLineDescription[] = [];
  const referenceBands: ReferenceBandDescription[] = [];
  const dividers: DividerDescription[] = [];
  const visit = (node: ReactNode): void => {
    for (const child of Children.toArray(node)) {
      if (!isValidElement(child)) continue;
      if (child.type === Fragment) visit((child.props as { children?: ReactNode }).children);
      else if (child.type === Layer) layers.push(child.props as LayerDescription);
      else if (child.type === Axis) axes.push(child.props as AxisDescription);
      else if (child.type === Header) headers.push(child.props as HeaderDescription);
      else if (child.type === ReferenceLine) referenceLines.push(child.props as ReferenceLineDescription);
      else if (child.type === ReferenceBand) referenceBands.push(child.props as ReferenceBandDescription);
      else if (child.type === Divider) dividers.push(child.props as DividerDescription);
      else throw new Error(`chart ${props.id}: unexpected child; use Layer, Axis, Header, ReferenceLine, ReferenceBand or Divider`);
    }
  };
  visit(props.children);
  return {
    id: props.id,
    rows: props.rows,
    columns: props.columns,
    ...(keptMeasureNames === undefined ? {} : { keptMeasureNames }),
    layers,
    axes,
    headers,
    referenceLines,
    referenceBands,
    dividers,
    selectBy: props.selectBy,
    grain: props.grain,
    background: props.background,
    paneBorder: props.paneBorder,
  };
}

/** Row indexes matched by a selection; fields the rows do not have are ignored. */
export function matchRows(rows: readonly Row[], selection: Selection): number[] {
  if (selection.length === 0) return [];
  const present = new Set<string>();
  for (const r of rows) for (const k of Object.keys(r)) present.add(k);
  const tests = selection
    .map((t) => Object.entries(t).filter(([k]) => present.has(k)).map(([k, v]) => [k, memberKey(v)] as const))
    .filter((t) => t.length > 0);
  if (tests.length === 0) return [];
  const out: number[] = [];
  rows.forEach((r, i) => {
    if (r[PLACEHOLDER_FIELD] === true || isTotalRow(r)) return;
    if (tests.some((t) => t.every(([k, v]) => memberKey(r[k]) === v))) out.push(i);
  });
  return out;
}

// SELECT_TEST in compile.ts dims all marks when the signal is non-empty but matches no row.
const DIM_ALL = [-1];

/** The rows an action highlights, or DIM_ALL when its fields are present but nothing matches. */
export function highlightRows(rows: readonly Row[], highlight: Selection | undefined): number[] {
  if (highlight === undefined || highlight.length === 0) return [];
  const present = new Set<string>();
  for (const r of rows) {
    if (r[PLACEHOLDER_FIELD] !== true && !isTotalRow(r)) for (const k of Object.keys(r)) present.add(k);
  }
  const tests = highlight
    .map((t) => Object.entries(t).filter(([k]) => present.has(k)).map(([k, v]) => [k, memberKey(v)] as const))
    .filter((t) => t.length > 0);
  if (tests.length === 0) return [];
  const out: number[] = [];
  rows.forEach((r, i) => {
    if (r[PLACEHOLDER_FIELD] === true || isTotalRow(r)) return;
    if (tests.some((t) => t.every(([k, v]) => memberKey(r[k]) === v))) out.push(i);
  });
  return out.length === 0 ? DIM_ALL : out;
}

function sameTuple(a: SelectionTuple, b: SelectionTuple): boolean {
  const ka = Object.keys(a);
  return ka.length === Object.keys(b).length && ka.every((k) => memberKey(a[k]) === memberKey(b[k]));
}

/** A stable string identifying a description by content (see the use in {@link Chart}). */
export function descriptionKey(desc: ChartDescription): string {
  return JSON.stringify(desc, (_key, value: unknown) => {
    const mv = (value as {
      measureValues?: { measures: readonly { name: string; title: string; format?: { id: string } }[] };
    } | null)?.measureValues;
    if (mv && typeof value === 'object') return { ...value, measures: mv.measures.map((m) => [m.name, m.title, m.format?.id]) };
    return value;
  });
}

/**
 * Total drawn size of a rendered view, padding included. The root group's bounds, not the `width`
 * and `height` signals: those are 0 or one cell's size for facet and concat layouts.
 */
function measure(view: View): { width: number; height: number } {
  const p = view.padding() as { left?: number; right?: number; top?: number; bottom?: number };
  const b = (view.scenegraph() as unknown as { root: { bounds: { x1: number; x2: number; y1: number; y2: number } } }).root.bounds;
  return { width: Math.ceil(b.x2 - b.x1) + (p.left ?? 0) + (p.right ?? 0), height: Math.ceil(b.y2 - b.y1) + (p.top ?? 0) + (p.bottom ?? 0) };
}

const FIT_PASSES = 3;

interface FitSceneMark {
  readonly name?: string;
  readonly role?: string;
  readonly marktype?: string;
  readonly bounds: { readonly y1: number };
  readonly items?: readonly {
    readonly y?: number;
    readonly y2?: number;
    readonly orient?: string;
    readonly text?: unknown;
    readonly fontSize?: number;
    readonly bounds: { readonly y1: number; readonly y2: number };
    readonly datum?: { readonly start?: number };
    readonly items?: readonly FitSceneMark[];
  }[];
}

function unfittedRows(view: View, clipHeight: number, pitch = Infinity): number | undefined {
  const { root } = view.scenegraph() as unknown as { root: FitSceneMark };
  let minimum = 0;
  let belowClip = false;
  const visit = (mark: FitSceneMark, y: number, orient?: string): void => {
    for (const item of mark.items ?? []) {
      if (mark.marktype === 'group') {
        for (const child of item.items ?? []) visit(child, y + (item.y ?? 0), item.orient ?? orient);
      } else if (mark.marktype === 'text' && item.text && item.fontSize &&
        (mark.name?.startsWith(LAYER_MARK) || mark.name?.startsWith(`${HEADER_MARK}rows_`) ||
          (mark.role === 'axis-label' && (orient === 'left' || orient === 'right')))) {
        minimum = Math.max(minimum, item.fontSize, item.bounds.y2 - item.bounds.y1);
        belowClip ||= y + item.bounds.y2 > clipHeight;
      } else if (mark.marktype !== 'text' && mark.name?.startsWith(LAYER_MARK)) {
        const height = item.bounds.y2 - item.bounds.y1;
        if (height > pitch) {
          minimum = Math.max(minimum, height);
          belowClip = true;
        }
      }
    }
  };
  const padding = view.padding();
  visit(root, (typeof padding === 'number' ? padding : padding.top ?? 0) - Math.floor(Math.min(0, root.bounds.y1)));
  return belowClip && minimum > 0 ? Math.ceil(minimum) : undefined;
}

/** Unshared ascent, measured from facet and band origins rather than estimating axis text geometry. */
function rowBandAscent(view: View): number {
  let band = Infinity;
  let body = Infinity;
  let topAxis = false;
  const visit = (mark: FitSceneMark, y: number): void => {
    for (const item of mark.items ?? []) {
      const iy = y + (item.y ?? 0);
      if (mark.marktype === 'group') {
        if (mark.role === 'scope' && /(?:^|_)cell$/.test(mark.name ?? '')) body = Math.min(body, iy);
        if (mark.role === 'axis' && item.orient === 'top' &&
            item.items?.some((part) => (part.role === 'axis-label' || part.role === 'axis-title') && part.items?.length)) topAxis = true;
        for (const child of item.items ?? []) visit(child, iy);
      } else if (mark.marktype === 'rect' && /^rfm_header_rows_.*_box_marks$/.test(mark.name ?? '') && item.datum?.start === 0) {
        band = Math.min(band, iy, y + (item.y2 ?? item.y ?? 0));
      }
    }
  };
  visit((view.scenegraph() as unknown as { root: FitSceneMark }).root, 0);
  return topAxis && Number.isFinite(body) && Number.isFinite(band) ? Math.max(0, body - band) : 0;
}

/**
 * More columns than fit at 20 px each with room between them: cells that touch, as wide as the zone leaves
 * room for; null when the chart stays too wide at 1 px (a long label, say). The rows' height is kept.
 */
async function compactColumns(desc: ChartDescription, rows: readonly Row[], options: CompileOptions, height: number): Promise<CompiledGrammar | null> {
  for (let width = 20, first = true; width >= 1; first = false) {
    const trial = { ...options, cell: { width, height, compact: true } };
    const compiled = compileGrammar(desc, rows, trial);
    const probe = await createChartView({ spec: compiled.spec, data: compiled.data });
    // One pixel over is the panes' transparent border, as where the refit above ends.
    const over = measure(probe.view).width - options.width - 1;
    const ascent = 'hconcat' in compiled.spec ? rowBandAscent(probe.view) : 0;
    probe.view.finalize();
    if (!first && over <= 0) return ascent > 0 ? compileGrammar(desc, rows, { ...trial, rowBandAscent: ascent }) : compiled;
    // Whole pixels: Vega's layout rounds each column up to one, and the header bands would drift off their columns.
    width = Math.floor(width - over / compiled.layout.columns);
  }
  return null;
}

/**
 * Compiles, then for composite layouts (facets, several panes) renders headless, measures, and
 * compiles again with resized pane cells until it fits or reaches the resize limit. The final
 * measurement can also align the row header bands. Deterministic for the same inputs.
 */
export async function compileToFit(
  desc: ChartDescription,
  rows: readonly Row[],
  width: number,
  height: number,
  standard = false,
  orderRows: readonly Row[] = rows,
  totals: readonly Row[] = [],
  wholeViewRows?: readonly Row[],
): Promise<CompiledGrammar> {
  const options = { width, height, standard, orderRows, totals, wholeViewRows };
  let compiled = compileGrammar(desc, rows, options);
  for (let pass = 0; ; pass++) {
    const cell = compiled.layout.cell;
    if (!compiled.layout.composite || !cell) return compiled;
    const mayHaveRowBands = 'hconcat' in compiled.spec;
    const atFloor = cell.width === 20 && compiled.layout.columns > 1;
    if (pass === FIT_PASSES && !mayHaveRowBands && !atFloor) return compiled;
    const probe = await createChartView({ spec: compiled.spec, data: compiled.data });
    const size = measure(probe.view);
    const dw = width - size.width;
    const dh = height - size.height;
    const next = {
      width: Math.max(20, Math.floor(cell.width + dw / compiled.layout.columns)),
      height: Math.max(20, Math.floor(cell.height + dh / compiled.layout.rows)),
    };
    const fits = dw >= 0 && dh >= 0 && dw < compiled.layout.columns && dh < compiled.layout.rows;
    const done = pass === FIT_PASSES || fits || (next.width === cell.width && next.height === cell.height);
    const ascent = done && mayHaveRowBands ? rowBandAscent(probe.view) : 0;
    probe.view.finalize();
    const compact = done && atFloor && dw < -1 ? await compactColumns(desc, rows, options, cell.height) : null;
    if (compact) return compact;
    if (done) return ascent > 0 ? compileGrammar(desc, rows, { ...options, cell, rowBandAscent: ascent }) : compiled;
    compiled = compileGrammar(desc, rows, { ...options, cell: next });
  }
}

/** Refit only a clipped terminal window whose facet cells each hold at most one logical row. */
export async function compileScrollTail(
  desc: ChartDescription,
  rows: readonly Row[],
  width: number,
  height: number,
  standard: boolean,
  orderRows: readonly Row[],
  totals: readonly Row[],
  clip: number,
  wholeViewRows?: readonly Row[],
): Promise<CompiledGrammar> {
  const compiled = await compileToFit(desc, rows, width, height, standard, orderRows, totals, wholeViewRows);
  const cell = compiled.layout.cell;
  const table = rowTable(desc.rows);
  if (!table || table.fields.length < 2 || cell?.height !== 20) return compiled;
  const lines = rowHeaders(rows, table.fields, desc).total * table.lines;
  // When the innermost shelf stays a band, several logical rows share one facet cell.
  if (compiled.layout.rows !== lines) return compiled;
  const probe = await createChartView({ spec: compiled.spec, data: compiled.data });
  const minimum = unfittedRows(probe.view, clip);
  const size = measure(probe.view);
  probe.view.finalize();
  if (minimum === undefined) return compiled;
  const pitch = Math.floor(cell.height + (clip - size.height) / compiled.layout.rows);
  if (pitch < minimum || pitch >= cell.height) return compiled;
  const resized = { width, height, standard, orderRows, totals, wholeViewRows, cell: { ...cell, height: pitch } };
  let fitted = compileGrammar(desc, rows, resized);
  let next = await createChartView({ spec: fitted.spec, data: fitted.data });
  const ascent = 'hconcat' in fitted.spec ? rowBandAscent(next.view) : 0;
  if (ascent > 0) {
    next.view.finalize();
    fitted = compileGrammar(desc, rows, { ...resized, rowBandAscent: ascent });
    next = await createChartView({ spec: fitted.spec, data: fitted.data });
  }
  const stillClipped = unfittedRows(next.view, clip, pitch);
  next.view.finalize();
  return stillClipped === undefined ? fitted : compiled;
}

/** The mark each selected tuple came from, held as long as its selection, so also after a reload draws the chart anew. */
const markOf = new WeakMap<SelectionTuple, SelectedMark>();

/**
 * A chart in the grammar: shelves on the chart, one {@link Layer} per marks card, and formatting
 * children. Compiles to a Vega-Lite spec rendered with the CSP-safe interpreter. A compile or render
 * error is reported to the probe and stated in the plot's place ({@link ChartFailure}), with
 * `data-rfm-error` on the root, until the next good draw; it is never thrown.
 */
export function Chart(props: ChartProps): ReactElement {
  const { id, data, onSelect, selected, highlight, className, standard = false } = props;
  const zone = useZoneId();
  const zoneSize = useZoneSize();
  const width = props.width ?? zoneSize?.width ?? DEFAULT_CHART_SIZE.width;
  const height = props.height ?? zoneSize?.height ?? DEFAULT_CHART_SIZE.height;
  const ref = useRef<HTMLDivElement>(null);
  const viewRef = useRef<View | null>(null);
  const liveId = useId();
  const tooltipId = useId();
  const [pointerTip, setPointerTip] = useState<TooltipState | null>(null);
  const [focusTip, setFocusTip] = useState<TooltipState | null>(null);

  const title = typeof props.title === 'string' ? [{ runs: [{ text: props.title }] }] : props.title;
  const titleKey = JSON.stringify(title ?? null);
  const titleRuns = useMemo(() => (title ? resolveRuns(title, {}, TEXT_DEFAULTS.worksheetTitle) : null), [titleKey]);
  const titleContent = useRef<ReturnType<typeof textContent> | null>(null);
  titleContent.current = titleRuns ? textContent(titleRuns) : null;
  const titleRef = useRef<HTMLDivElement>(null);
  // The plot is drawn once the title's height is known.
  const [titleHeight, setTitleHeight] = useState<number | null>(() => (title ? null : 0));
  useLayoutEffect(() => {
    const el = titleRef.current;
    if (!el) {
      setTitleHeight(0);
      return undefined;
    }
    const read = (): void => setTitleHeight(Math.ceil(el.getBoundingClientRect().height));
    read();
    if (typeof ResizeObserver === 'undefined') return undefined;
    const observer = new ResizeObserver(read);
    observer.observe(el);
    return () => observer.disconnect();
  }, [titleKey]);

  let description: ChartDescription | null = null;
  let describeError: string | null = null;
  try {
    description = describeChartWithKeptMeasureNames(props, props.keptMeasureNames);
  } catch (e) {
    describeError = errorMessage(e);
  }
  // The description holds formatter objects and field references; its JSON (formatter ids and the
  // folded measures of Measure Values fields included) identifies it.
  const descKey = description ? descriptionKey(description) : '';
  const descRef = useRef({ key: descKey, value: description });
  if (descRef.current.key !== descKey) descRef.current = { key: descKey, value: description };

  // A scrolling table passes only the rows in view; any other chart draws what the mark budget allows.
  const scrolling = useContext(RowWindowContext);
  const scrollClip = useContext(ScrollClipContext);
  const bounded = useMemo(
    () => (scrolling || !description ? { rows: data, window: scrolling } : withinBudget(data, description)),
    // descKey stands for the description, as in the render effect below.
    [data, descKey, scrolling],
  );
  // Rows without a tile are counted before the drawing, which leaves their note a line below the tiles.
  const untiled = useMemo(() => {
    const desc = descRef.current.value;
    const tile = desc?.layers.find((l) => l.mark === 'tile');
    if (!desc || !isFieldUse(tile?.size)) return 0;
    const { name, measureValues: mv } = tile.size.field;
    // Measure Values are folded only when the chart is compiled: here the sizes are still in the query's own columns.
    const sizes = !mv ? [name] : mv.unpivoted ? [mv.unpivoted.values?.name ?? name] : mv.measures.map((m) => m.name);
    const rows = bounded.rows.filter((r) => !desc.grain || r[desc.grain.name] === tile.grain);
    return rows.flatMap((r) => sizes.filter((size) => !hasTile(r[size]))).length;
  }, [bounded]);
  const noteHeight = untiled > 0 ? NOTE_LINE : 0;
  // At least 1 px above the note: Vega-Lite draws a height of 0 at its default of 300 px.
  const plotHeight = titleHeight === null ? null : Math.max(noteHeight > 0 ? 1 : 0, height - titleHeight - noteHeight);
  // A computed member order is taken from all the rows, so that the part drawn is ordered as the whole is.
  const wholeViewRows = useContext(OrderRowsContext) ?? undefined;
  const orderRows = wholeViewRows ?? data;
  // The totals are compared by content: an app passes new arrays on each render.
  const totalsKey = JSON.stringify(props.totals ?? [], (_key, value: unknown) => (isFieldUse(value) ? value.field.name : value));
  const totalsRef = useRef(props.totals);
  totalsRef.current = props.totals;
  const drawnTotals = useMemo(() => {
    const rowsShelf = (descRef.current.value?.rows ?? []).flatMap((item) => (isFieldUse(item) && item.kind === 'discrete' ? [item.field.name] : []));
    return totalRows(totalsRef.current ?? [], bounded.rows, bounded.window, rowsShelf);
    // descKey stands for the shelves, totalsKey for the totals.
  }, [totalsKey, bounded, descKey]);
  const windowRef = useRef<RowWindow | null>(bounded.window);
  windowRef.current = bounded.window;

  const [compiled, setCompiled] = useState<CompiledGrammar | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [rendered, setRendered] = useState(0);
  const [internal, setInternal] = useState<Selection>([]);
  const [focus, setFocus] = useState(-1);
  const [refusal, setRefusal] = useState<string | null>(null);
  const current = selected ?? internal;
  const compiledRef = useRef<CompiledGrammar | null>(null);
  const currentRef = useRef(current);
  currentRef.current = current;
  // The marks of the last selection committed, in selection order.
  const marksRef = useRef<readonly { readonly tuple: SelectionTuple; readonly mark: SelectedMark }[]>([]);
  const marksOf = (selection: Selection): SelectedMark[] =>
    selection.map((t, i) => {
      const cached = marksRef.current[i];
      const match = cached && sameTuple(cached.tuple, t) ? cached : marksRef.current.find((m) => sameTuple(m.tuple, t));
      return markOf.get(t) ?? match?.mark ?? { layer: null, values: t };
    });

  const commit = useCallback(
    (next: Selection, marks: readonly SelectedMark[]) => {
      const answer = onSelect?.(next, marks);
      if (typeof answer === 'string') {
        setRefusal(answer);
        return;
      }
      setRefusal(null);
      marksRef.current = next.map((tuple, i) => ({ tuple, mark: marks[i] ?? { layer: null, values: tuple } }));
      for (const { tuple, mark } of marksRef.current) markOf.set(tuple, mark);
      if (selected === undefined) setInternal(next);
    },
    [selected, onSelect],
  );
  const commitRef = useRef(commit);
  commitRef.current = commit;

  useEffect(() => {
    const el = ref.current;
    const desc = descRef.current.value;
    if (!el || plotHeight === null) return undefined;
    let latest: CompiledGrammar | null = null;
    let view: View | null = null;
    const register = (): ChartRegistration =>
      registerChart(id, () => ref.current, {
        zone,
        grammar: () => latest?.structure ?? null,
        title: () => titleContent.current,
        window: () => windowRef.current,
        tooltips: (into) => (latest && view ? drawAllTooltips(latest, view, into) : { rows: 0, dispose: () => {}, empty: 'notDrawn' }),
      });
    let registration = register();
    let log = new CollectingLogger();
    let disposed = false;
    if (!desc) {
      registration.failed(new Error(describeError ?? 'invalid chart'), log);
      markStage('chart', id, 'drawn');
      setError(describeError);
      return () => registration.dispose();
    }
    const draw = async (missingFonts: readonly string[]): Promise<void> => {
      if (missingFonts.length > 0) log.warnings.push(fontWarning(missingFonts));
      const c = await (scrollClip === null
        ? compileToFit(desc, bounded.rows, width, plotHeight, standard, orderRows, drawnTotals, wholeViewRows)
        : compileScrollTail(desc, bounded.rows, width, plotHeight, standard, orderRows, drawnTotals, Math.max(0, scrollClip - (titleHeight ?? 0)), wholeViewRows));
      latest = c;
      log.warnings.push(...c.warnings);
      if (disposed) return;
      const chart = await createChartView({ spec: c.spec, data: c.data }, { container: el, logger: log });
      if (disposed) {
        chart.view.finalize();
        return;
      }
      view = chart.view;
      viewRef.current = view;
      compiledRef.current = c;
      view.addEventListener('click', (event: ScenegraphEvent, item: unknown) => onMarkClick(chart.view, event, item));
      view.tooltip((_handler: unknown, event: MouseEvent, item: unknown, value: unknown) =>
        setPointerTip(value === null || value === undefined ? null : pointerTooltip(c, event, item)),
      );
      // Vega's tooltip call names no item between a line's points; its event does, as a click's.
      view.addEventListener('pointermove', (event: ScenegraphEvent, item: unknown) => {
        const path = pathRows(c, chart.view, event as MouseEvent, item);
        if (path) setPointerTip(pointerTooltip(c, event as MouseEvent, item, path[0] ?? -1));
      });
      setCompiled(c);
      setError(log.errors[0] ?? null);
      setRendered((n) => n + 1);
      registration.rendered(chart.view, chart.compiled.scaleNames, log);
      markStage('chart', id, 'drawn');
    };
    // Laid out again with fonts that arrived late: the first layout leaves the probe at once.
    const redrawing = (): void => {
      registration.dispose();
      registration = register();
      log = new CollectingLogger();
      view?.finalize();
      view = null;
      viewRef.current = null;
      el.replaceChildren();
    };
    drawWithFonts(draw, redrawing, () => !disposed).catch((e: unknown) => {
      if (disposed) return;
      registration.failed(e, log);
      markStage('chart', id, 'drawn');
      setError(errorMessage(e));
    });
    return () => {
      disposed = true;
      view?.finalize();
      dropHighlight(id);
      setPointerTip(null);
      viewRef.current = null;
      compiledRef.current = null;
      registration.dispose();
      el.replaceChildren();
    };
    // descKey stands for the description (compared by content, not identity); describeError derives from it.
  }, [id, zone, descKey, bounded, drawnTotals, orderRows, wholeViewRows, width, plotHeight, standard, scrollClip, titleHeight]);

  const onMarkClick = (view: View, event: ScenegraphEvent, item: unknown): void => {
    const c = compiledRef.current;
    if (!c) return;
    const mouse = event as MouseEvent;
    const additive = mouse.shiftKey || mouse.ctrlKey || mouse.metaKey;
    const datum = (item as { datum?: Record<string, unknown> } | null)?.datum;
    const path = pathRows(c, view, mouse, item);
    const markName = (item as { mark?: { name?: string } } | null)?.mark?.name;
    const index = path ? path[0] ?? -1 : (typeof datum?.[ROW_FIELD] === 'number' ? datum[ROW_FIELD] : -1);
    if (index < 0) {
      if (!additive && currentRef.current.length > 0) commitRef.current([], []);
      return;
    }
    const drawn = typeof markName === 'string' ? LAYER_NAME.exec(markName) : null;
    select(index, additive, drawn ? Number(drawn[1]) : undefined, path);
  };

  const select = (index: number, additive: boolean, layer?: number, path: readonly number[] | null = null): void => {
    const c = compiledRef.current;
    const row = c?.data[DATASET][index];
    if (!c || !row || row[PLACEHOLDER_FIELD] === true || isTotalRow(row)) return;
    const drop = new Set(path ? c.selection.positionFields : []);
    const tuple: Record<string, Member> = {};
    for (const f of c.selection.fields) if (!drop.has(f)) tuple[f] = (row[f] ?? null) as Member;
    const desc = descRef.current.value;
    // Points the pointer cannot tell apart give only what they agree on: an action that reads more refuses.
    const agreed = Object.entries(rowValues(row)).filter(([f, v]) => (path ?? []).map((i) => c.data[DATASET][i]?.[f]).every((u) => typeof u === typeof v && memberKey(u) === memberKey(v)));
    const mark: SelectedMark = { layer: layer ?? layerOfRow(desc, row), values: Object.fromEntries(agreed) };
    const prev = currentRef.current;
    const marks = marksOf(prev);
    const pointFields = [...(desc?.rows ?? []), ...(desc?.columns ?? [])]
      .flatMap((u) => isFieldUse(u) ? [u] : [u.primary, u.secondary])
      .filter((u) => u.kind === 'continuous' && u.field.role === 'dimension')
      .map((u) => u.field.name);
    const same = (t: SelectionTuple, i: number): boolean => sameTuple(t, tuple) && [...drop, ...pointFields].every((f) => {
      const values = marks[i]?.values;
      return !Object.hasOwn(row, f) || (values !== undefined && Object.hasOwn(values, f) === Object.hasOwn(mark.values, f) && memberKey(values[f]) === memberKey(mark.values[f]));
    });
    if (!additive) {
      if (prev.length === 1 && prev[0] && same(prev[0], 0)) commitRef.current([], []);
      else commitRef.current([tuple], [mark]);
      return;
    }
    const keep = prev.map((t, i) => !same(t, i));
    if (keep.includes(false)) commitRef.current(prev.filter((_, i) => keep[i]), marks.filter((_, i) => keep[i]));
    else commitRef.current([...prev, tuple], [...marks, mark]);
  };

  // Highlight: the rows matched by the selection or by a highlight action, in the view's signal.
  const highlightKey = JSON.stringify([current, highlight].map((s) => s?.map((t) => Object.entries(t).map(([k, v]) => [k, memberKey(v)]))));
  useEffect(() => {
    const view = viewRef.current;
    if (!view || !compiled) return;
    const rows = compiled.data[DATASET];
    const selectedRows = [...new Set([...matchRows(rows, current), ...highlightRows(rows, highlight)])].sort((a, b) => a - b);
    view.signal(SELECTED_SIGNAL, selectedRows);
    noteHighlight(id, selectedRows.length > 0, selectedRows.flatMap((index) => {
      const row = rows[index];
      return row && row[PLACEHOLDER_FIELD] !== true ? [rowValues(row)] : [];
    }));
    view.signal(FOCUS_SIGNAL, focus);
    void view.runAsync();
    // `current` and `highlight` are compared by highlightKey.
  }, [compiled, rendered, highlightKey, focus]);

  // The focused mark shows its tooltip, as hovering it would.
  useEffect(() => {
    const view = viewRef.current;
    const svg = ref.current;
    setFocusTip(view && svg && compiled && focus >= 0 ? focusTooltip(compiled, view, svg, focus) : null);
  }, [compiled, rendered, focus]);
  const failure = describeError ?? error;
  const tooltip = failure === null ? pointerTip ?? focusTip : null;

  const focusable = useMemo(
    () => (compiled ? compiled.data[DATASET].flatMap((r, i) => (r[PLACEHOLDER_FIELD] === true || isTotalRow(r) ? [] : [i])) : []),
    [compiled],
  );

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (focusable.length === 0 || (failure !== null && e.key !== 'Escape')) return;
    const at = focusable.indexOf(focus);
    let next: number;
    switch (e.key) {
      case 'ArrowRight':
      case 'ArrowDown':
        next = focusable[at < 0 ? 0 : Math.min(at + 1, focusable.length - 1)] ?? -1;
        break;
      case 'ArrowLeft':
      case 'ArrowUp':
        next = focusable[at < 0 ? 0 : Math.max(at - 1, 0)] ?? -1;
        break;
      case 'Home':
        next = focusable[0] ?? -1;
        break;
      case 'End':
        next = focusable.at(-1) ?? -1;
        break;
      case 'Enter':
      case ' ':
        if (focus >= 0) select(focus, e.shiftKey || e.ctrlKey || e.metaKey);
        e.preventDefault();
        return;
      case 'Escape':
        if (currentRef.current.length > 0) commit([], []);
        setPointerTip(null);
        setFocusTip(null);
        return;
      default:
        return;
    }
    e.preventDefault();
    setFocus(next);
  };

  const announcement = compiled && focus >= 0 && failure === null ? describeRow(compiled, focus) : '';
  const omission = failure === null ? props.omission : undefined;
  const notes = [omission && `${liveId}-omission`, untiled > 0 && failure === null && `${liveId}-note`, liveId].filter(Boolean);
  return (
    <div
      className={className}
      data-rfm-chart={id}
      style={{ position: 'relative', width, height }}
      tabIndex={0}
      role="group"
      aria-roledescription="chart"
      aria-label={titleContent.current?.text.replace(/\s+/g, ' ').trim() || id}
      aria-describedby={notes.join(' ')}
      onKeyDown={onKeyDown}
      onBlur={() => setFocus(-1)}
      {...(failure === null ? {} : { 'data-rfm-error': failure })}
    >
      {title && titleRuns ? <TitleView paragraphs={title} resolved={titleRuns} innerRef={titleRef} /> : null}
      {omission ? (
        <OmissionMark
          id={`${liveId}-omission`}
          text={omission}
          top={titleHeight ?? 0}
          width={width}
          fits={width >= OMISSION_SIZE && height - (titleHeight ?? 0) - noteHeight >= OMISSION_SIZE}
        />
      ) : null}
      <div ref={ref} style={failure === null ? undefined : UNSEEN} {...(props.background !== undefined ? { [TABLE_FILL]: '' } : {})} />
      {failure === null ? null : <ChartFailure message={failure} style={belowTitle(titleHeight ?? 0)} />}
      {bounded.window?.by === 'rows' && failure === null ? <BudgetNote window={bounded.window} bottom={noteHeight + 4} /> : null}
      {untiled > 0 && failure === null ? <TileNote id={`${liveId}-note`} rows={untiled} /> : null}
      {refusal === null || failure !== null ? null : (
        <div role="status" data-rfm-refusal={refusal} style={REFUSAL_NOTE}>
          {refusal}
        </div>
      )}
      <div id={liveId} aria-live="polite" style={VISUALLY_HIDDEN}>
        {announcement}
      </div>
      {tooltip ? <TooltipBox id={tooltipId} tooltip={tooltip} /> : null}
    </div>
  );
}

const VISUALLY_HIDDEN = {
  position: 'absolute',
  width: 1,
  height: 1,
  overflow: 'hidden',
  clip: 'rect(0 0 0 0)',
  whiteSpace: 'nowrap',
} as const;

/** The chart's statement that it draws only its first rows: Tableau draws them all. */
function BudgetNote({ window, bottom }: { window: RowWindow; bottom: number }): ReactElement {
  const statement = `Draws the first ${window.shown.toLocaleString('en-US')} of ${window.total.toLocaleString('en-US')} rows`;
  return (
    <div data-rfm-omission={statement} style={{ ...BUDGET_NOTE, bottom }}>
      {statement}
    </div>
  );
}

const BUDGET_NOTE = {
  position: 'absolute',
  right: 4,
  bottom: 4,
  padding: '1px 4px',
  background: 'rgba(255, 255, 255, 0.85)',
  color: '#555555',
  font: '11px Arial, sans-serif',
  pointerEvents: 'none',
} as const;

/** The chart's statement of its rows without a tile, on the line left below the tiles. */
function TileNote({ id, rows }: { id: string; rows: number }): ReactElement {
  const statement = `${rows.toLocaleString('en-US')} ${rows === 1 ? 'row has' : 'rows have'} no tile: a tile needs a value above zero`;
  return (
    <div id={id} data-rfm-omission={statement} style={TILE_NOTE}>
      {statement}
    </div>
  );
}

const NOTE_LINE = 16;
const TILE_NOTE = {
  ...BUDGET_NOTE, left: 0, right: 0, bottom: 0, padding: '0 4px', font: `11px/${NOTE_LINE}px Arial, sans-serif`,
  maxHeight: '100%', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis',
} as const;

/**
 * The app's `omission`: a mark over the plot's top right corner whose name is the words, and which
 * shows them under the pointer, with the focus and on a tap. Where it does not fit, only the words
 * for the chart's description are left.
 */
function OmissionMark({ id, text, top, width, fits }: { id: string; text: string; top: number; width: number; fits: boolean }): ReactElement {
  const [open, setOpen] = useState(false);
  // A mark that loses its room is gone without a leave or a blur.
  if (open && !fits) setOpen(false);
  if (!fits) {
    return (
      <div id={id} data-rfm-omission={text} style={VISUALLY_HIDDEN}>
        {text}
      </div>
    );
  }
  return (
    <div
      data-rfm-omission={text}
      style={{ position: 'absolute', top, right: 0, width: OMISSION_SIZE, height: OMISSION_SIZE }}
      onMouseEnter={() => setOpen(true)}
      onMouseLeave={(e) => {
        if (!e.currentTarget.contains(document.activeElement)) setOpen(false);
      }}
    >
      <button
        type="button"
        id={id}
        aria-label={text}
        style={OMISSION_MARK}
        onFocus={() => setOpen(true)}
        onBlur={() => setOpen(false)}
        onClick={(e) => {
          // Safari does not give a clicked button the focus.
          e.currentTarget.focus();
          setOpen(true);
        }}
        onKeyDown={(e) => {
          // The chart's keys do nothing here, but Escape reaches the chart once the words are closed.
          if (e.key === 'Escape' && !open) return;
          e.stopPropagation();
          if (e.key === 'Escape') setOpen(false);
        }}
      >
        i
      </button>
      {open ? (
        <TooltipBox
          id={`${id}-words`}
          tooltip={{ lines: resolveRuns([{ runs: [{ text }] }], {}, TEXT_DEFAULTS.tooltip).map((runs) => ({ runs })), x: 0, y: 0 }}
          style={{ ...OMISSION_WORDS, maxWidth: width }}
        />
      ) : null}
    </div>
  );
}

const OMISSION_SIZE = 16;
/** The focus ring is drawn inside the mark: the page cuts what is outside its edge. */
const OMISSION_MARK = {
  display: 'block', boxSizing: 'border-box', width: '100%', height: '100%', padding: 0, border: '1px solid #555555', borderRadius: '50%',
  background: '#ffffff', color: '#555555', font: 'bold 11px/14px Arial, sans-serif', cursor: 'help', outlineOffset: -2,
} as const;
/** Below the mark and no wider than the chart, so that the page's sides do not cut the words. */
const OMISSION_WORDS = {
  position: 'absolute', left: 'auto', right: 0, top: '100%', width: 'max-content', boxSizing: 'border-box', whiteSpace: 'normal', pointerEvents: 'auto',
} as const;

/** A refused selection's statement, over the top of the chart. */
const REFUSAL_NOTE = { ...BUDGET_NOTE, bottom: undefined, top: 4, color: '#a33a00' } as const;

/** `rfm_layer_<i>_…`: the name of a mark layer `i` drew. */
const LAYER_NAME = new RegExp(`^${LAYER_MARK}(\\d+)_`);

/** A row's values, without the chart's own columns. */
function rowValues(row: Row): SelectionTuple {
  const out: Record<string, Member> = {};
  for (const [k, v] of Object.entries(row)) if (!k.startsWith('__rfm_')) out[k] = (v ?? null) as Member;
  return out;
}

/** The layer that draws a row: the one of its grain, or the chart's only layer; `null` otherwise. */
function layerOfRow(desc: ChartDescription | null, row: Row): number | null {
  if (!desc) return null;
  const grain = desc.grain;
  if (grain) {
    const at = desc.layers.flatMap((l, i) => (l.grain === row[grain.name] ? [i] : []));
    return at.length === 1 ? (at[0] ?? null) : null;
  }
  return desc.layers.length === 1 ? 0 : null;
}

/** The text read out for a focused mark: its first tooltip, else its selection fields. */
function describeRow(c: CompiledGrammar, index: number): string {
  const row = c.data[DATASET][index];
  if (!row) return '';
  for (const [k, v] of Object.entries(row)) if (k.startsWith('__rfm_tooltip_') && typeof v === 'string' && v !== '') return v.replaceAll('\n', ', ').replaceAll('\t', ' ');
  return c.selection.fields.map((f) => `${f}: ${memberKey(row[f])}`).join(', ');
}
