/**
 * The chart grammar's compiler: a pure function from a {@link ChartDescription} and its rows to a
 * Vega-Lite spec, one named dataset, and the structure the probe reports. Deterministic: the same
 * description, rows and size give the same spec, byte for byte.
 *
 * Data shaping that Vega-Lite would otherwise do with defaults happens here, in JavaScript, so it is
 * explicit and testable: Measure Values folding, member orders, label and tooltip text (through the
 * kit's formatters), Gantt bar ends, stack orders, placeholder rows for empty headers. The spec then
 * only references fields.
 *
 * Shelf model (Tableau → Vega-Lite):
 * - On a shelf, discrete fields come first. Without a continuous field, the innermost discrete field
 *   is the band axis (x for columns, y for rows) and the others are headers (facet row/column).
 *   With a continuous field, every discrete field is a header.
 * - One header field per shelf is a facet; several are combined into one header level (Vega-Lite
 *   cannot nest facets), with a warning.
 * - Several continuous fields on one shelf are side-by-side panes (hconcat for columns, vconcat for
 *   rows) sharing the other shelf's axis; the shared axis is drawn once.
 * - A dual axis is a layer of two groups with their own scales (or one shared scale when synchronized).
 * - Each pane draws the layers whose `measure` is one of its measures, or else the layers without one.
 */

import * as vega from 'vega';
import type { TopLevelSpec } from 'vega-lite';
import { fontStack, PT_TO_PX } from '../fonts.js';
import { isFieldUse, type DualAxis, type Field, type FieldUse, type MeasureValues, type ShelfItem } from '../fields.js';
import {
  AUTOMATIC_DATE,
  AUTOMATIC_PERCENT,
  DATE_TICKS_FUNCTION,
  DATE_TICK_LABEL_FUNCTION,
  DATE_UNIT_MS,
  DOMAIN_PADDING,
  FORMAT_TYPE,
  MARK_X,
  TICK_COUNT_FUNCTION,
  TICK_DOMAIN,
  TICK_VALUES_FUNCTION,
  automaticNumberFormat,
  automaticPercentFormat,
  automaticPercentTicks,
  automaticTicks,
  defaultFormat,
  formats,
  type Formatter,
} from '../format.js';
import {
  HEADER_MARK,
  KEEPER_MARK,
  LAYER_MARK,
  ORDER_CAP,
  REFERENCE_MARK,
  referenceValueField,
  type GrammarBinding,
  type GrammarHeaderLevel,
  type GrammarOrderSide,
  type GrammarPane,
  type GrammarPaneMark,
  type GrammarReference,
  type GrammarShelfField,
  type GrammarStroke,
  type ProbeGrammar,
  type ProbeTextRun,
  type ProbeTextStyle,
} from '../probe.js';
import type { Row } from '../render.js';
import {
  DEFAULT_NULL_COLOR,
  colorScale,
  combinationKey,
  domainValue,
  drawnRows,
  memberKey,
  orderedMembers,
  resolveScaleWithKeptMeasureNames,
  shapeScale,
  sizeScale,
  unpivotedMeasureNames,
  type AnyScale,
  type ColorScale,
  type Member,
  type ResolvedScale,
  type ShapeScale,
  type SizeScale,
} from './scales.js';
import { MemberOrders } from './order.js';
import { isComputation } from './reference.js';
import { isTotalRow, TOTAL_FIELD, TOTAL_MEMBER } from './totals.js';
import { isTemplate, isTemplateValue, linesOf, renderLines, renderTemplate, tooltipLinesOf, type Template, type TemplateLine, type TemplatePart, type TextStyle } from './template.js';
import type {
  AxisDescription,
  ChartDescription,
  DividerDescription,
  HeaderDescription,
  LayerDescription,
  LinePattern,
  LineStyle,
  MajorTicks,
  MarkType,
  ReferenceAggregate,
  ReferenceBandDescription,
  ReferenceScope,
  ReferenceStroke,
  ReferenceValue,
  RulerStyle,
  StackMode,
} from './types.js';
import { tilesOf } from './tiles.js';

type Json = Record<string, unknown>;

/** Name of the chart's dataset in the compiled spec. */
export const DATASET = 'rows';
/** Row index added to every row; the key of selection and highlight. */
export const ROW_FIELD = '__rfm_row';
/** Marks rows added only to give an empty header its pane. */
export const PLACEHOLDER_FIELD = '__rfm_placeholder';
/** Vega signal holding the row indexes to highlight (empty: no highlight). */
export const SELECTED_SIGNAL = 'rfm_selected';
/** Vega signal holding the row index with keyboard focus (-1: none). */
export const FOCUS_SIGNAL = 'rfm_focus';
/** Color of a layer without a color field or fixed color (Tableau's default blue). Text marks use their label color. */
export const DEFAULT_MARK_COLOR = '#4e79a7';
/** Opacity factor of marks outside the highlighted selection. */
export const DIM_FACTOR = 0.2;

const SELECT_TEST = `length(${SELECTED_SIGNAL}) == 0 || indexof(${SELECTED_SIGNAL}, datum.${ROW_FIELD}) >= 0`;
const FOCUS_TEST = `datum.${ROW_FIELD} === ${FOCUS_SIGNAL}`;
const MS_PER_DAY = 86_400_000;

/** Default size ranges per mark when a size field has no explicit scale. */
export const DEFAULT_SIZE_RANGES: Readonly<Record<MarkType, readonly [number, number]>> = {
  bar: [4, 24],
  gantt: [4, 24],
  line: [1, 8],
  area: [1, 8],
  // Only to fill the Record type: a polygon has no size, and a tile's size is its area.
  polygon: [1, 8],
  tile: [1, 8],
  text: [9, 24],
  pie: [12, 60],
  circle: [16, 400],
  square: [16, 400],
  shape: [16, 400],
};

/**
 * The size scale a layer of `mark` draws a size field with when it is given the field rather than a scale:
 * the mark's {@link DEFAULT_SIZE_RANGES}, continuously or in equal steps over the members in `rows`.
 */
export function sizeScaleFor(use: FieldUse, mark: MarkType, rows: readonly Row[]): SizeScale {
  const [lo, hi] = DEFAULT_SIZE_RANGES[mark];
  if (use.kind === 'continuous') return sizeScale.continuous(use, { range: [lo, hi] });
  const n = orderedMembers(rows, use.field.name, undefined).length;
  const sizes = Array.from({ length: Math.max(1, n) }, (_, k) => (n <= 1 ? hi : lo + ((hi - lo) * k) / (n - 1)));
  return sizeScale.discrete(use, { sizes });
}

export interface CompileOptions {
  /** Total size the chart must fill, in CSS pixels. */
  readonly width: number;
  readonly height: number;
  /**
   * Size of one pane cell for composite layouts (facets, several panes). Omitted: estimated from
   * the total size; the `Chart` component measures the first render and compiles again (two-pass fit).
   * `compact`: no room between columns, and a column's header cut to its cell, for more columns than fit
   * at 20 px each.
   */
  readonly cell?: { readonly width: number; readonly height: number; readonly compact?: boolean | undefined } | undefined;
  /** Downward shift of the row header bands to align with the fitted facet body. */
  readonly rowBandAscent?: number | undefined;
  /**
   * The view is placed with Tableau's Standard fit (a worksheet's own tab, or a dashboard zone,
   * with no fit chosen). Columns that are one discrete field over continuous rows then take
   * Tableau's fixed width per column ({@link STANDARD_STEPS}), and the view is left narrower than
   * the zone. Any other chart, or one whose columns do not fit at the narrowest width, fills the zone.
   */
  readonly standard?: boolean | undefined;
  /** The rows a computed member order takes its values from. Default the rows compiled. */
  readonly orderRows?: readonly Row[] | undefined;
  /**
   * Rows used for automatic number text and continuous mark colour and size ranges (default: the
   * rows compiled); results are cached by description and row-array identity.
   */
  readonly wholeViewRows?: readonly Row[] | undefined;
  /**
   * Rows of grand totals, drawn after the rows compiled ({@link totalRows}): in no scale, selection or
   * order, and in units of their own, named as the layer's with `_total` after them.
   */
  readonly totals?: readonly Row[] | undefined;
}

/**
 * The width of a column under Tableau's Standard fit, widest first: the first at which every column
 * fits the zone. Measured on the evidence of the samples and two public workbooks: 60 px for 3 to 18
 * columns, 40 px for 27 nominal columns and 20 px for 35 to 40 (zones about 1,380 px wide); a date
 * part's 24 columns stay at 60 px and overflow the zone.
 */
const STANDARD_STEPS = { nominal: [60, 40, 20], ordinal: [60] } as const;
/** The room Standard fit leaves beside the columns for the row axis, as the composite layout does. */
const STANDARD_AXIS_ROOM = 90;
/**
 * The room an axis title takes beyond its labels: Vega's title padding (4 px) and the line of an
 * 11 px title. An axis of a stored size gives its labels the rest.
 */
const AXIS_TITLE_ROOM = 15;
/** The axis line's stroke, which Vega draws half a pixel either side of the pane's edge beyond the extent. */
const AXIS_LINE_ROOM = 1;

export interface CompiledLayout {
  /** True when the spec is a facet or concat; it then needs the two-pass fit. */
  readonly composite: boolean;
  /** Pane cells across and down (panes × facet members). */
  readonly columns: number;
  readonly rows: number;
  /** Cell size used (composite layouts only). */
  readonly cell: { readonly width: number; readonly height: number } | null;
}

export interface SelectionModel {
  /** Fields a selected mark reports. */
  readonly fields: readonly string[];
  /** Fields on band axes and line paths: dropped when a whole line or area is clicked. */
  readonly positionFields: readonly string[];
}

export interface CompiledGrammar {
  readonly spec: TopLevelSpec;
  /** The shaped rows, under {@link DATASET}. Row `i` has `__rfm_row: i`. */
  readonly data: { readonly [DATASET]: readonly Row[] };
  readonly warnings: readonly string[];
  readonly structure: ProbeGrammar;
  /** Each layer's tooltip text, by layer index: `null` where it has none. */
  readonly tooltips: readonly (Template | null)[];
  readonly layout: CompiledLayout;
  readonly selection: SelectionModel;
}

class GrammarError extends Error {
  constructor(chart: string, message: string) {
    super(`chart ${chart}: ${message}`);
    this.name = 'GrammarError';
  }
}

interface ShelfInfo {
  readonly name: 'rows' | 'columns';
  readonly outer: readonly FieldUse[];
  readonly band: FieldUse | null;
  readonly continuous: readonly (FieldUse | DualAxis)[];
  /** The band is drawn as the facet's innermost header level, one cell per combination present ({@link Compiler.nestBand}). */
  readonly nested: boolean;
}

/** A pie drawn in each cell of a header's members ({@link Compiler.placedPie}). */
interface PlacedPie {
  /** The fields of each wedge's start and end, as shares of its pie's whole turn. */
  readonly start: string;
  readonly end: string;
  /** The stack of wedges per cell and, for a sized pie, the cell's total: run after the unit's filters. */
  readonly transforms: readonly Json[];
  /** The pie's radius where all are one size. */
  readonly outerRadius?: number | Json | undefined;
  /** The radius encoding where a field sizes them. */
  readonly radius?: Json | undefined;
}

/**
 * A pie's diameter as a share of its band where no size is written: half of it, as for a circle.
 * Within a pixel on the one captured zone of pies of no written size in a header's cells (23 px in
 * a 43 px band).
 */
const DEFAULT_PIE_SHARE = 0.5;

/** How far out from a pie's centre its labels sit, as a share of its radius. */
const PIE_LABEL_RADIUS = 0.72;

interface Slot {
  readonly x: FieldUse | null;
  readonly y: FieldUse | null;
  readonly measures: readonly Field[];
  readonly secondary: boolean;
  /** The continuous position channel marks stack along and labels sit at; null without one. */
  readonly value: 'x' | 'y' | null;
}

interface PaneInfo {
  readonly row: number;
  readonly column: number;
  readonly rowItem: FieldUse | DualAxis | null;
  readonly colItem: FieldUse | DualAxis | null;
}

interface FacetInfo {
  readonly field: string;
  readonly type: 'nominal' | 'ordinal';
  readonly title: string | null;
  readonly format: Formatter;
  readonly sortField: string | null;
  readonly visible: boolean;
  readonly members: number;
  readonly labelAngle: number | undefined;
  /** The height of a column header's band the worksheet stores (undefined: {@link COLUMN_HEADER_BAND}). */
  readonly height: number | undefined;
  /** Header levels, outer to inner; each member spans a run of facet cells. */
  readonly levels: GrammarHeaderLevel[];
  /** Each level's field label; null where the worksheet hides it. */
  readonly labels: readonly (string | null)[];
  /** Each level's row band width the worksheet stores; undefined where it stores none. */
  readonly widths: readonly (number | undefined)[];
  /** The index of the facet cell a row falls in. */
  readonly cellOf: (row: Record<string, unknown>) => number;
}

/** Where a shelf's divider draws its lines. */
interface DividerCells {
  readonly color: string;
  readonly pattern: LinePattern | undefined;
  /** The derived field saying which of a facet cell's sides are ruled ({@link DIVIDER_FIELD}); null without a facet. */
  readonly field: string | null;
  readonly start: boolean;
  readonly end: boolean;
  /** The groups of the band axis's members are divided too: its grid lies on the bands' boundaries. */
  readonly band: boolean;
  /** The shelf's several axes are divided: a line between each two panes, which then lie a pixel apart. */
  readonly axes: boolean;
}

const isDual = (item: ShelfItem | null): item is DualAxis => item !== null && !isFieldUse(item);
const fieldOf = (f: Field | FieldUse): Field => (isFieldUse(f) ? f.field : f);
const asArray = <T>(v: T | readonly T[] | undefined): readonly T[] => (v === undefined ? [] : Array.isArray(v) ? (v as readonly T[]) : [v as T]);

/** A Vega-Lite field reference: dots, brackets and backslashes in names are escaped. */
export function vlField(name: string): string {
  return name.replace(/[.[\]\\]/g, (c) => `\\${c}`);
}

function formatRef(fmt: Formatter): Json {
  return { format: fmt.id, formatType: FORMAT_TYPE };
}

/** `f` with `format` as its own, still carrying what the field holds beside its data (its Measure Values). */
function withFormat(f: Field, format: Formatter): Field {
  return Object.create(f, { format: { value: format, enumerable: true } }) as Field;
}

/** Vega-Lite's properties for one of an axis's lines: whether it is drawn, and in which color. */
/** An axis line's Vega-Lite properties: `drawn` turns it on or off, `${style}Color` and `${style}Dash` style it. */
function axisLine(line: boolean | LineStyle | undefined, drawn: string, style: string): Json {
  if (line === undefined) return {};
  return typeof line === 'boolean' ? { [drawn]: line } : { [drawn]: true, [`${style}Color`]: line.color, ...dash(line.pattern, `${style}Dash`) };
}
/**
 * An axis's ruler. Tableau draws it inside the pane: a horizontal one on the pane's last rows (first, on top)
 * at its width, a vertical one on the pane's first column 1 px wide. Vega draws a bottom ruler just outside
 * the pane; an offset moves it in, and the labels keep their place. A ruler the workbook does not set is
 * not drawn: Tableau draws none.
 */
function ruler(line: boolean | RulerStyle | undefined, channel: 'x' | 'y', top: boolean): Json {
  if (line === undefined || line === false) return { domain: false };
  const lines = axisLine(line, 'domain', 'domain');
  if (channel === 'y') return lines;
  const width = typeof line === 'object' ? (line.width ?? 1) : 1;
  const offset = top ? (1 - width) / 2 : -(width + 1) / 2;
  if (offset === 0) return lines;
  return { ...lines, offset, labelPadding: LABEL_PADDING - offset, ...(width !== 1 ? { domainWidth: width } : {}) };
}
function vlTime(value: number | Date): number {
  return value instanceof Date ? value.getTime() : value;
}

/** Compiles a chart description against its rows. Throws a descriptive error for an unsupported or inconsistent description. */
export function compileGrammar(desc: ChartDescription, input: readonly Row[], options: CompileOptions): CompiledGrammar {
  return new Compiler(desc, input, options).run();
}

interface WholeView {
  data?: readonly Row[];
  formats: Map<string, Formatter | undefined>;
  scales: Map<string, ResolvedScale>;
}

// Scroll slices and fit passes reuse both inputs; a new description or filtered row array needs new results.
const wholeViews = new WeakMap<ChartDescription, WeakMap<readonly Row[], WholeView>>();

function wholeView(desc: ChartDescription, rows: readonly Row[]): WholeView {
  let views = wholeViews.get(desc);
  if (!views) wholeViews.set(desc, views = new WeakMap());
  let view = views.get(rows);
  if (!view) views.set(rows, view = { formats: new Map(), scales: new Map() });
  return view;
}

const isDataRow = (r: Row): boolean => r[PLACEHOLDER_FIELD] !== true && !isTotalRow(r);

class Compiler {
  readonly warnings: string[] = [];
  readonly rows: Record<string, unknown>[];
  readonly derived = new Map<string, number>();
  readonly orders: MemberOrders;
  readonly rowsShelf: ShelfInfo;
  readonly colsShelf: ShelfInfo;
  readonly layerUsed: boolean[];
  readonly resolved = new Map<number, { color?: ResolvedScale; size?: ResolvedScale; shape?: ResolvedScale }>();
  readonly gridPanes: GrammarPane[] = [];
  readonly tableFields = new Map<string, string>();
  private unitNames = 0;
  /** Whether headers are drawn as bands beside the facet (nested headers on a shelf) rather than by the facet. */
  private headerBands = false;
  /** The room above a column header's labels, which the view keeps as its top padding (see facetChannel). */
  private headerRoom = 0;
  private composite = false;
  private headerLevels: { rows: GrammarHeaderLevel[]; columns: GrammarHeaderLevel[] } = { rows: [], columns: [] };
  /** All the rows the chart's member orders take, when the chart compiles only some of them (see {@link CompileOptions.orderRows}). */
  private readonly windowedFrom: readonly Row[] | null;
  private readonly wholeView: WholeView | undefined;
  /** Each measure's automatic format in mark text ({@link automaticNumberFormat}), by field name. */
  private readonly automaticFormats = new Map<string, Formatter | undefined>();
  /** Domains of dual-axis measures computed over every cell of a facet, so that each cell draws the same axis. */
  private readonly sharedDomains = new Map<string, { domain: [number, number]; nice: boolean }>();
  /** Each pane's size in a composite chart; `null` for a single pane, which fits the chart. */
  private cell: { width: number; height: number } | null = null;
  private readonly dividerCells = new Map<'rows' | 'columns', DividerCells>();
  /** The header text of {@link TOTAL_MEMBER} in each field a total is taken across, by field name. */
  private readonly totalLabels: ReadonlyMap<string, string>;

  constructor(
    readonly desc: ChartDescription,
    input: readonly Row[],
    readonly options: CompileOptions,
  ) {
    if (desc.layers.length === 0) this.fail('a chart needs at least one layer');
    const rows = this.analyzeShelf('rows', desc.rows ?? []);
    const columns = this.analyzeShelf('columns', desc.columns ?? []);
    this.layerUsed = desc.layers.map(() => false);
    this.orders = new MemberOrders(desc.headers ?? [], options.orderRows ?? input);
    this.rows = this.fold(options.totals && options.totals.length > 0 ? [...input, ...options.totals] : input);
    this.windowedFrom = options.orderRows !== undefined && options.orderRows !== input ? options.orderRows : null;
    this.wholeView = options.wholeViewRows === undefined ? undefined : wholeView(desc, options.wholeViewRows);
    this.rowsShelf = this.nestBand(rows, columns);
    this.colsShelf = this.nestBand(columns, rows);
    this.totalLabels = this.labelTotals();
  }

  fail(message: string): never {
    throw new GrammarError(this.desc.id, message);
  }

  /**
   * The header text of a total in each field it is taken across: its label in the outermost of them on
   * a shelf, which Tableau writes across the levels within it, and nothing in those within.
   */
  labelTotals(): Map<string, string> {
    const out = new Map<string, string>();
    const totals = this.rows.filter(isTotalRow);
    if (totals.length === 0) return out;
    for (const shelf of [this.rowsShelf, this.colsShelf]) {
      const fields = [...shelf.outer, ...(shelf.band ? [shelf.band] : [])].map((u) => u.field.name);
      for (const r of totals) {
        const held = fields.filter((name) => r[name] === TOTAL_MEMBER);
        held.forEach((name, k) => {
          if (k === 0) out.set(name, r[TOTAL_FIELD] as string);
          else if (!out.has(name)) out.set(name, '');
        });
      }
    }
    return out;
  }

  /** A member's header text: the total's label for {@link TOTAL_MEMBER}, else `format`'s. */
  headerText(f: Field, m: Member, format: Formatter): string {
    return m === TOTAL_MEMBER ? (this.totalLabels.get(f.name) ?? '') : format.format(m);
  }

  /** Vega's `labelExpr` writing the total's label for {@link TOTAL_MEMBER} in `field`'s headers; none without a total. */
  totalLabelExpr(field: string): Json {
    const label = this.totalLabels.get(field);
    return label === undefined ? {} : { labelExpr: `datum.value === ${JSON.stringify(TOTAL_MEMBER)} ? ${JSON.stringify(label)} : datum.label` };
  }

  hasTotals(): boolean {
    return this.rows.some(isTotalRow);
  }

  /** The rows of data: neither the placeholders of empty headers nor the rows of totals, which are in no scale or computed value. */
  dataRows(): Record<string, unknown>[] {
    return this.rows.filter(isDataRow);
  }

  wholeDataRows(): readonly Row[] {
    const input = this.options.wholeViewRows;
    if (input === undefined || !this.wholeView) return this.dataRows();
    return this.wholeView.data ??= this.fold(input).filter(isDataRow);
  }

  /** The columns and their fixed width under Standard fit ({@link CompileOptions.standard}); null where the chart fills its zone. */
  standardStep(): { members: number; width: number } | null {
    const cols = this.colsShelf;
    const rows = this.rowsShelf;
    if (!this.options.standard || !cols.band || cols.nested || cols.outer.length > 0 || cols.continuous.length > 0) return null;
    if (rows.band || rows.outer.length > 0 || rows.continuous.length === 0) return null;
    const members = this.shownMembers(cols.band.field);
    if (members === 0) return null;
    const room = this.options.width - STANDARD_AXIS_ROOM;
    const steps = cols.band.field.type === 'string' ? STANDARD_STEPS.nominal : STANDARD_STEPS.ordinal;
    const width = steps.find((s) => members * s <= room);
    return width === undefined ? null : { members, width };
  }

  run(): CompiledGrammar {
    const { desc } = this;
    this.validateLayers();
    const rowFacet = this.facetFor(this.rowsShelf);
    const colFacet = this.facetFor(this.colsShelf);
    this.addPlaceholders();
    this.planDividers(this.rowsShelf, rowFacet);
    this.planDividers(this.colsShelf, colFacet);
    this.rows.forEach((r, i) => (r[`${ROW_FIELD}`] = i));
    this.deriveLayerFields();

    const rc = this.rowsShelf.continuous;
    const cc = this.colsShelf.continuous;
    if (rc.length > 1 && cc.length > 1) this.fail('several continuous fields on both rows and columns (a grid of axes) is not supported yet');
    if (rc.length > 1 && rowFacet) this.fail('discrete headers on rows together with several continuous fields on rows are not supported yet');
    if (cc.length > 1 && colFacet) this.fail('discrete headers on columns together with several continuous fields on columns are not supported yet');
    const direction: 'h' | 'v' | null = rc.length > 1 ? 'v' : cc.length > 1 ? 'h' : null;
    const panes: PaneInfo[] =
      direction === 'v'
        ? rc.map((item, i) => ({ row: i, column: 0, rowItem: item, colItem: cc[0] ?? null }))
        : direction === 'h'
          ? cc.map((item, i) => ({ row: 0, column: i, rowItem: rc[0] ?? null, colItem: item }))
          : [{ row: 0, column: 0, rowItem: rc[0] ?? null, colItem: cc[0] ?? null }];

    const nCols = (direction === 'h' ? panes.length : 1) * (colFacet?.members ?? 1);
    const nRows = (direction === 'v' ? panes.length : 1) * (rowFacet?.members ?? 1);
    const composite = panes.length > 1 || rowFacet !== null || colFacet !== null;
    this.composite = composite;
    // Divided axes' panes lie a pixel apart, the width of the line between them, as Tableau's do.
    const axesDivided = direction !== null && this.dividerCells.get(direction === 'v' ? 'rows' : 'columns')?.axes === true;
    const paneSpacing = axesDivided ? 1 : this.options.cell?.compact && direction === 'h' ? 0 : FACET_SPACING;
    // Nested headers on either shelf: every header level of both shelves is drawn as a band beside the cells.
    this.headerBands = (rowFacet?.levels.length ?? 0) > 1 || (colFacet?.levels.length ?? 0) > 1;
    const rowBandWidths = this.headerBands ? visibleLevels(rowFacet).map(rowBandWidth) : [];
    const colBandsHeight = this.headerBands ? bandsHeight(colFacet?.levels ?? []) + fieldLabelStrip(rowFacet, this.columnBands(colFacet).above, this.columnFieldLabel(colFacet)) : 0;
    const bandsWidth = rowBandWidths.reduce((a, b) => a + b, 0);
    const cellSpacing = this.facetSpacing();
    const cell = composite
      ? (this.options.cell ?? {
          width: Math.max(20, Math.floor((this.options.width - 90 - bandsWidth - (direction === 'h' ? paneSpacing : cellSpacing) * (nCols - 1)) / nCols)),
          height: Math.max(20, Math.floor((this.options.height - 60 - colBandsHeight - (direction === 'v' ? paneSpacing : cellSpacing) * (nRows - 1)) / nRows)),
        })
      : null;
    this.cell = cell;

    const paneSpecs = panes.map((pane, i) => {
      const last = i === panes.length - 1;
      const showY = direction !== 'h' || i === 0;
      const showX = direction !== 'v' || last;
      const faceted = rowFacet !== null || colFacet !== null;
      const dual = isDual(pane.rowItem) ? 'y' : isDual(pane.colItem) ? 'x' : null;
      const synchronized = (isDual(pane.rowItem) && pane.rowItem.synchronized) || (isDual(pane.colItem) && pane.colItem.synchronized);
      if (faceted && dual) this.shareDualDomains(pane);
      const spec = this.buildPane(pane, showX, showY);
      if (!cell) return spec;
      const showRowHeaders = direction !== 'h' || i === 0;
      const showColHeaders = direction !== 'v' || i === 0;
      return this.wrapFacet(spec, rowFacet, colFacet, showRowHeaders, showColHeaders, cell, faceted && !synchronized ? dual : null);
    });

    const top: Json = {
      $schema: 'https://vega.github.io/schema/vega-lite/v6.json',
      data: { name: DATASET },
      params: [
        { name: SELECTED_SIGNAL, value: [] },
        { name: FOCUS_SIGNAL, value: -1 },
      ],
      // Tableau draws the panes and their axes to the zone's inner edge; any space around them is the zone's
      // own padding, which the zone draws. Vega-Lite's default would add 5 px on every side.
      padding: 0,
      // Tableau's default theme draws no border around a pane. A transparent one keeps the pane's bounds as
      // the fit to the zone measures them.
      config: {
        customFormatTypes: true,
        font: fontStack(null),
        view: this.desc.paneBorder !== undefined ? { stroke: this.desc.paneBorder, strokeWidth: 1 } : { stroke: 'transparent' },
        axis: { labelColor: '#333333', titleColor: '#333333', gridColor: GRID_COLOR, domainColor: RULER_COLOR },
      },
      ...(this.desc.background !== undefined ? { background: this.desc.background } : {}),
    };
    const invalid = this.invalidOutputs();
    if (invalid) (top['config'] as Json)['scale'] = { invalid };
    if (this.headerRoom > 0) {
      const side = top['padding'] as number;
      top['padding'] = { top: side + this.headerRoom, left: side, right: side, bottom: side };
    }

    let body: Json;
    const step = composite ? null : this.standardStep();
    if (step !== null) {
      // The plot's width as a number, not Vega-Lite's `{step}`, which warns that it drops "fit-x".
      body = { ...paneSpecs[0], width: step.members * step.width, height: this.options.height, autosize: { type: 'fit-y', contains: 'padding' } };
    } else if (!composite) {
      body = { ...paneSpecs[0], width: this.options.width, height: this.options.height, autosize: { type: 'fit', contains: 'padding' } };
    } else if (direction === null) {
      body = { ...paneSpecs[0], autosize: { type: 'pad' } };
    } else {
      const shared = direction === 'h' ? 'y' : 'x';
      body = {
        [direction === 'h' ? 'hconcat' : 'vconcat']: paneSpecs,
        spacing: paneSpacing,
        resolve: { scale: { [shared]: 'shared' } },
        autosize: { type: 'pad' },
      };
    }
    if (this.headerBands && cell) body = this.withHeaderBands(body, rowFacet, colFacet, cell);
    this.headerLevels = { rows: rowFacet?.levels ?? [], columns: colFacet?.levels ?? [] };
    const unused = this.layerUsed.findIndex((u) => !u);
    if (unused >= 0) {
      const l = desc.layers[unused];
      this.fail(`layer ${unused} (${l?.mark ?? ''}${l?.measure ? ` for ${l.measure.name}` : ''}) draws no pane`);
    }
    const spec = { ...top, ...body } as unknown as TopLevelSpec;
    return {
      spec,
      data: { [DATASET]: this.rows },
      warnings: this.warnings,
      structure: this.structure(),
      tooltips: desc.layers.map((_, i) => this.tooltipTemplate(i)),
      layout: { composite, columns: nCols, rows: nRows, cell },
      selection: this.selectionModel(),
    };
  }

  // ---- shelves ---------------------------------------------------------------------------------

  analyzeShelf(name: 'rows' | 'columns', items: readonly ShelfItem[]): ShelfInfo {
    const discrete: FieldUse[] = [];
    const continuous: (FieldUse | DualAxis)[] = [];
    for (const item of items) {
      if (isDual(item) || item.kind === 'continuous') {
        const uses = isDual(item) ? [item.primary, item.secondary] : [item];
        for (const u of uses) if (u.field.type === 'string') this.fail(`${u.field.name} is text and cannot be continuous`);
        continuous.push(item);
      } else {
        if (continuous.length > 0) {
          this.fail(`${name}: discrete field ${item.field.name} comes after a continuous field; put discrete fields first (headers inside axes are not supported)`);
        }
        discrete.push(item);
      }
    }
    if (continuous.length > 0) return { name, outer: discrete, band: null, continuous, nested: false };
    return { name, outer: discrete.slice(0, -1), band: discrete.at(-1) ?? null, continuous, nested: false };
  }

  /**
   * Tableau draws one row (or column) per combination of a shelf's discrete fields that has data. A band
   * scale shared by the facet's cells gives every outer member every inner member, so where the inner
   * members differ between outer members the cells hold empty bands and thin marks. There the band becomes
   * the facet's innermost level: one cell per combination present, its headers drawn as bands. A cell is then
   * no longer a pane, so a reference computed per pane is computed before the split ({@link paneField}). Not
   * for marks along a path (a line or area runs along the band), nor with empty members shown, nor across an
   * axis whose range is independent per pane, which Vega-Lite would make independent per cell. Decided on the
   * rows drawn unless ows says otherwise.
   */
  nestBand(shelf: ShelfInfo, other: ShelfInfo, rows: readonly Row[] = this.rows): ShelfInfo {
    const { band } = shelf;
    if (!band || shelf.outer.length === 0) return shelf;
    if (this.desc.layers.some((l) => l.mark === 'line' || l.mark === 'area')) return shelf;
    if ([...shelf.outer, band].some((u) => this.header(u.field)?.showEmpty === true)) return shelf;
    // A band ordered within each outer member has an order per member, which only a cell per combination draws.
    if (this.orders.nested(band.field)) return { ...shelf, nested: true };
    if ((this.desc.axes ?? []).some((a) => a.independent && other.continuous.some((u) => usesField(u, fieldOf(a.field).name)))) return shelf;
    const outerKeys = new Set<string>();
    const bandKeys = new Set<string>();
    const combinations = new Set<string>();
    for (const r of rows) {
      const o = JSON.stringify(shelf.outer.map((u) => memberKey(r[u.field.name])));
      const b = JSON.stringify(memberKey(r[band.field.name]));
      outerKeys.add(o);
      bandKeys.add(b);
      combinations.add(`${o}|${b}`);
    }
    return combinations.size < outerKeys.size * bandKeys.size ? { ...shelf, nested: true } : shelf;
  }

  // ---- data shaping ------------------------------------------------------------------------------

  /**
   * Copies rows and, when Measure Names/Values are used, folds them: one row per measure. A
   * {@link combine}d field is derived on every row.
   */
  fold(input: readonly Row[]): Record<string, unknown>[] {
    const mvs = new Set<MeasureValues>();
    const combined = new Map<string, readonly Field[]>();
    const visit = (u: FieldUse | Field | undefined): void => {
      const f = u === undefined ? undefined : fieldOf(u);
      if (f?.measureValues) mvs.add(f.measureValues);
      if (f?.combination) combined.set(f.name, f.combination);
    };
    for (const item of [...(this.desc.rows ?? []), ...(this.desc.columns ?? [])]) {
      if (isDual(item)) {
        visit(item.primary);
        visit(item.secondary);
      } else visit(item);
    }
    for (const l of this.desc.layers) {
      for (const u of this.layerUses(l)) visit(u);
      if (l.measure) visit(l.measure);
    }
    for (const a of this.desc.axes ?? []) visit(a.field);
    for (const h of this.desc.headers ?? []) visit(h.field);
    if (mvs.size > 1) this.fail('two different measureValues(...) groups in one chart');
    const mv = [...mvs][0];
    const out: Record<string, unknown>[] = [];
    if (mv?.unpivoted) {
      const { names, values } = mv.unpivoted;
      const titles = new Map(mv.measures.map((m) => [m.name, m.title]));
      for (const r of input) {
        const key = r[names.name];
        // A row without a member is a row of another grain: it keeps its place without one.
        const title = key === null || key === undefined ? null : titles.get(typeof key === 'string' ? key : JSON.stringify(key));
        if (title === undefined) this.fail(`${names.name}: no member of Measure Values has the key ${JSON.stringify(key)}`);
        out.push({ ...r, [mv.names.name]: title, [mv.values.name]: title === null || values === undefined ? null : (r[values.name] ?? null) });
      }
    } else {
      for (const r of input) {
        if (mv) for (const m of mv.measures) out.push({ ...r, [mv.names.name]: m.title, [mv.values.name]: r[m.name] ?? null });
        else out.push({ ...r });
      }
    }
    for (const [name, parts] of combined) for (const r of out) r[name] = combinationKey(parts, r);
    return out;
  }

  layerUses(l: LayerDescription): FieldUse[] {
    const out: FieldUse[] = [];
    const scaleUse = (v: unknown): void => {
      if (isFieldUse(v)) out.push(v);
      else if (typeof v === 'object' && v !== null && 'use' in v) out.push((v as { use: FieldUse }).use);
    };
    scaleUse(l.color);
    scaleUse(l.size);
    scaleUse(l.shape);
    for (const t of [l.label, l.labelText, l.tooltip, l.tooltipText]) {
      if (isTemplate(t)) {
        for (const p of t.parts) if (isTemplateValue(p)) out.push(p.field.discrete);
      } else out.push(...asArray(t));
    }
    out.push(...asArray(l.detail));
    if (l.path) out.push(l.path);
    if (l.angle) out.push(l.angle);
    return out;
  }

  /** A numeric field added to every row; returns its name. */
  derive(name: string, value: (row: Record<string, unknown>, index: number) => unknown): string {
    this.derived.set(name, this.derived.size);
    this.rows.forEach((r, i) => {
      r[name] = value(r, i);
    });
    return name;
  }

  header(f: Field): HeaderDescription | undefined {
    return this.desc.headers?.find((h) => fieldOf(h.field).name === f.name);
  }

  axis(f: Field): AxisDescription | undefined {
    return this.desc.axes?.find((a) => fieldOf(a.field).name === f.name);
  }

  /**
   * The ruler of a header's edge: that of the chart's first axis, on the header's own shelf before the other
   * (a dual axis's primary). A text table has no axis, so its headers are not ruled.
   */
  headerRuler(channel: 'x' | 'y'): boolean | RulerStyle | undefined {
    const [own, other] = channel === 'x' ? [this.colsShelf, this.rowsShelf] : [this.rowsShelf, this.colsShelf];
    const first = [...own.continuous, ...other.continuous][0];
    return first === undefined ? undefined : this.axis(isDual(first) ? first.primary.field : first.field)?.ruler;
  }

  /** The axis whose range a field's scale takes: a synchronized secondary axis follows its primary. */
  scaleAxis(f: Field): AxisDescription | undefined {
    const dual = [...this.rowsShelf.continuous, ...this.colsShelf.continuous].find((item) => isDual(item) && item.synchronized && item.secondary.field.name === f.name);
    return this.axis(dual && isDual(dual) ? dual.primary.field : f);
  }

  /**
   * Whether an axis is fixed to a range on one side of zero: its scale keeps the range and its pane clips
   * what runs past it. Below zero an unstacked bar or area would stand on the range's low end, so an axis
   * of a chart that has one keeps zero.
   */
  leavesOutZero(use: FieldUse | null): boolean {
    if (use?.kind !== 'continuous' || use.field.type !== 'number' || this.isEmpty()) return false;
    const a = this.scaleAxis(use.field);
    if (a?.scale === 'log' || typeof a?.min !== 'number' || typeof a.max !== 'number' || a.min >= a.max) return false;
    return a.min > 0 || (a.max < 0 && !this.desc.layers.some((l) => fromZero(l) && this.stackOf(l) === 'off'));
  }

  /** Member order of a discrete field; null for the data order. Unpivoted Measure Names defaults to its members' order. */
  explicitOrder(f: Field): readonly Member[] | null {
    const order = this.header(f)?.order;
    const measureValues = unpivotedMeasureNames(f);
    if (order === undefined && measureValues) return measureValues.measures.map((m) => m.title);
    return this.orders.list(f);
  }

  /** A sort for a discrete field: `null` (data order) or by a derived index field. */
  sortFor(f: Field): Json | null {
    const order = this.explicitOrder(f);
    if (!order) return null;
    const members = orderedMembers(this.rows, f.name, order);
    const index = new Map(members.map((m, i) => [memberKey(m), i]));
    const name = `__rfm_ord_${f.name.replace(/[^A-Za-z0-9_]/g, '_')}`;
    if (!this.derived.has(name)) this.derive(name, (r) => index.get(memberKey(r[f.name])) ?? members.length);
    return { field: name, op: 'min' };
  }

  facetFor(shelf: ShelfInfo): FacetInfo | null {
    const outer = shelf.nested && shelf.band ? [...shelf.outer, shelf.band] : shelf.outer;
    if (outer.length === 0) return null;
    if (outer.length === 1) {
      const use = outer[0] as FieldUse;
      const f = use.field;
      const h = this.header(f);
      const sort = this.sortFor(f);
      // In header order: an explicit order (members without data only with showEmpty), else the data order.
      const present = new Set(this.rows.map((r) => memberKey(r[f.name])));
      const members = orderedMembers(this.rows, f.name, this.explicitOrder(f) ?? undefined).filter((m) => h?.showEmpty === true || present.has(memberKey(m)));
      const format = h?.format ?? f.format ?? defaultFormat(f.type);
      const level: GrammarHeaderLevel = {
        field: f.name,
        visible: h?.visible ?? true,
        ...(h?.height !== undefined ? { height: h.height } : {}),
        members: members.map((m, i) => ({ value: domainValue(m), label: this.headerText(f, m, format), start: i, end: i })),
      };
      const cells = new Map(members.map((m, i) => [memberKey(m), i]));
      const title = h?.title === undefined ? f.title : h.title;
      return {
        field: f.name,
        type: f.type === 'string' ? 'nominal' : 'ordinal',
        title,
        format: h?.format ?? f.format ?? defaultFormat(f.type),
        sortField: sort ? (sort['field'] as string) : null,
        visible: h?.visible ?? true,
        members: Math.max(1, members.length),
        labelAngle: h?.labelAngle,
        height: h?.height,
        levels: [level],
        labels: [title],
        widths: [h?.width],
        cellOf: (r) => cells.get(memberKey(r[f.name])) ?? -1,
      };
    }
    // Vega-Lite cannot nest facets. The facet splits by the combination of the fields (one cell per
    // combination present, in header order), and the headers are drawn as bands beside it (`withHeaderBands`).
    const fields = outer.map((u) => u.field);
    const { members: distinct, of } = this.orders.combinations(this.rows, fields, (f) => this.explicitOrder(f));
    const key = this.derive(`__rfm_hdr_${shelf.name}`, (_r, i) => of[i] ?? 0);
    const levels = fields.map((f, depth): GrammarHeaderLevel => {
      const h = this.header(f);
      const format = h?.format ?? f.format ?? defaultFormat(f.type);
      const spans: GrammarHeaderLevel['members'] = [];
      distinct.forEach((t, i) => {
        const last = spans.at(-1);
        const prev = distinct[i - 1];
        if (last && prev && t.slice(0, depth + 1).every((v, k) => memberKey(v) === memberKey(prev[k]))) last.end = i;
        else {
          const m = t[depth] ?? null;
          spans.push({ value: domainValue(m), label: this.headerText(f, m, format), start: i, end: i });
        }
      });
      return { field: f.name, visible: h?.visible ?? true, ...(h?.height !== undefined ? { height: h.height } : {}), members: spans };
    });
    return {
      field: key,
      type: 'ordinal',
      title: null,
      format: formats.text,
      sortField: key,
      visible: false,
      members: Math.max(1, distinct.length),
      labelAngle: undefined,
      height: undefined,
      levels,
      labels: fields.map((f) => {
        const title = this.header(f)?.title;
        return title === undefined ? f.title : title;
      }),
      widths: fields.map((f) => this.header(f)?.width),
      cellOf: (r) => r[key] as number,
    };
  }

  /**
   * Every member of a shelf's discrete fields in the order the chart lays them out, as Tableau's display
   * order lists them ({@link GrammarOrderSide}). From all the rows, so that a window of them leaves none
   * out. The facet's levels nest; a band axis shared by the facet's cells repeats its members under each.
   * Whether the band nests is decided on all the rows too: a window of them may hold every combination
   * where the whole does not.
   */
  memberOrder(shelf: ShelfInfo, other: ShelfInfo): GrammarOrderSide {
    const fields = [...shelf.outer, ...(shelf.band ? [shelf.band] : [])].map((u) => u.field);
    const levels = fields.map((f) => ({ field: f.name, visible: this.header(f)?.visible ?? true }));
    if (fields.length === 0) return { levels, members: [], complete: true };
    const rows = this.windowedFrom ? this.fold(this.windowedFrom) : this.dataRows();
    const nested = this.windowedFrom ? this.nestBand({ ...shelf, nested: false }, other, rows).nested : shelf.nested;
    const facet = shelf.band && !nested ? fields.slice(0, -1) : fields;
    const shown = (f: Field): readonly Member[] => {
      const all = this.header(f)?.showEmpty === true;
      const present = new Set(rows.map((r) => memberKey(r[f.name])));
      return orderedMembers(rows, f.name, this.explicitOrder(f) ?? undefined).filter((m) => all || present.has(memberKey(m)));
    };
    const tuples: readonly (readonly Member[])[] =
      facet.length === 0
        ? [[]]
        : facet.length === 1
          ? shown(facet[0] as Field).map((m) => [m])
          : this.orders.combinations(rows, facet, (f) => this.explicitOrder(f)).members;
    const band = facet.length < fields.length ? shown(fields.at(-1) as Field) : [];
    const formats = fields.map((f) => this.header(f)?.format ?? f.format ?? defaultFormat(f.type));
    const members: GrammarOrderSide['members'] = [];
    const add = (level: number, m: Member, parent: number | null): boolean => {
      if (members.length === ORDER_CAP) return false;
      members.push({ level, parent, label: (formats[level] as Formatter).format(m) });
      return true;
    };
    // The index in `members` of the member last listed at each level of the facet.
    const path: number[] = [];
    let previous: readonly Member[] = [];
    for (const t of tuples) {
      let d = 0;
      while (d < t.length && d < previous.length && memberKey(t[d] ?? null) === memberKey(previous[d] ?? null)) d++;
      for (; d < t.length; d++) {
        if (!add(d, t[d] ?? null, d === 0 ? null : (path[d - 1] ?? null))) return { levels, members, complete: false };
        path[d] = members.length - 1;
      }
      for (const m of band) if (!add(t.length, m, t.length === 0 ? null : (path[t.length - 1] ?? null))) return { levels, members, complete: false };
      previous = t;
    }
    return { levels, members, complete: true };
  }

  /** Headers with `showEmpty` on a facet field get one placeholder row per missing member. */
  addPlaceholders(): void {
    for (const shelf of [this.rowsShelf, this.colsShelf]) {
      if (shelf.outer.length !== 1) continue;
      const f = (shelf.outer[0] as FieldUse).field;
      const h = this.header(f);
      if (!h?.showEmpty) continue;
      const order = this.explicitOrder(f);
      if (!order) this.fail(`header ${f.name}: showEmpty needs an explicit member order`);
      const present = new Set(this.rows.map((r) => memberKey(r[f.name])));
      for (const m of order) if (!present.has(memberKey(m))) this.rows.push({ [f.name]: m, [PLACEHOLDER_FIELD]: true });
    }
    // Derived order fields computed before the placeholders were added are recomputed by sortFor on first use.
    for (const name of [...this.derived.keys()]) if (name.startsWith('__rfm_ord_')) this.derived.delete(name);
  }

  /**
   * Where a shelf's divider draws: at the start of each facet cell that begins a group of a divided level, at
   * the start of the first cell and the end of the last where the edges are ruled. When the innermost
   * divided level is the band axis, the axis's grid divides its members ({@link position}); when it is the
   * shelf's several axes, a line divides each two of their panes.
   */
  planDividers(shelf: ShelfInfo, facet: FacetInfo | null): void {
    const all = (this.desc.dividers ?? []).filter((d) => d.shelf === shelf.name);
    if (all.length > 1) this.fail(`${shelf.name}: two dividers`);
    const d: DividerDescription | undefined = all[0];
    if (!d) return;
    const level = d.level ?? 0;
    if (!Number.isInteger(level) || level < 0) this.fail(`${shelf.name}: a divider's level is a whole number from 0`);
    const edges = d.edges ?? (level >= 1 ? 'both' : 'none');
    const n = facet?.members ?? 1;
    const starts = new Set((facet?.levels ?? []).slice(0, level).flatMap((l) => l.members.map((m) => m.start)));
    const flags = Array.from({ length: n }, (_, i) => ({
      start: i === 0 ? edges === 'both' || edges === 'start' : starts.has(i),
      end: i === n - 1 && (edges === 'both' || edges === 'end'),
    }));
    const flag = (i: number): number => {
      const f = flags[i];
      return f ? (f.start ? 1 : 0) + (f.end ? 2 : 0) : 0;
    };
    this.dividerCells.set(shelf.name, {
      color: d.color ?? DIVIDER_COLOR,
      pattern: d.pattern,
      field: facet ? this.derive(`${DIVIDER_FIELD}${shelf.name}`, (r) => flag(facet.cellOf(r))) : null,
      start: flags.some((f) => f.start),
      end: flags.some((f) => f.end),
      band: shelf.band !== null && level > shelf.outer.length,
      axes: shelf.continuous.length > 1 && level > shelf.outer.length,
    });
  }

  deriveLayerFields(): void {
    const kept = this.desc.keptMeasureNames === undefined ? undefined : new Set(this.desc.keptMeasureNames);
    this.desc.layers.forEach((l, i) => {
      const scales: { color?: ResolvedScale; size?: ResolvedScale; shape?: ResolvedScale } = {};
      // Members of a layer's scales, series and paths come from the rows it draws a mark for.
      const real = this.drawnBy(l, this.dataRows());
      const color = this.colorScaleOf(l);
      if (color) scales.color = this.resolveMarkScale(color, l, i, real, kept);
      const size = this.sizeScaleOf(l);
      if (size) scales.size = this.resolveMarkScale(size, l, i, real, kept);
      const shape = this.shapeScaleOf(l);
      if (shape) scales.shape = resolveScaleWithKeptMeasureNames(shape, real, kept);
      this.resolved.set(i, scales);
      const label = this.formatted(l.labelText ?? this.templateOf(l.label, false));
      if (label) {
        const runs = labelTemplateStyle(label, l.labelStyle?.fontWeight === 'bold') === 'mixed' ? withBaseLabelWeight(label, l.labelStyle?.fontWeight) : null;
        this.derive(`__rfm_label_${i}`, runs ? (r) => renderLines(runs, r) : (r) => renderTemplate(label, r));
      }
      const tooltip = this.tooltipTemplate(i);
      if (tooltip) this.derive(`__rfm_tooltip_${i}`, (r) => renderTemplate(tooltip, r));
      const stack = this.stackOf(l);
      if (stack !== 'off' || l.mark === 'pie') {
        const c = scales.color;
        if (l.mark === 'area') {
          // An area's `order` also groups its points into paths, so it must be constant per series:
          // the series' rank, by color legend order or by first appearance in the data.
          if (c?.kind === 'discrete') {
            const members = (l.stackOrder ?? 'color') === 'color' ? c.entries.map((e) => e.value) : orderedMembers(real, c.field, undefined);
            const index = new Map(members.map((m, k) => [memberKey(m), k]));
            this.derive(`__rfm_order_${i}`, (r) => index.get(memberKey(r[c.field])) ?? members.length);
          }
        } else if ((l.stackOrder ?? 'color') === 'color' && c?.kind === 'discrete') {
          const index = new Map(c.entries.map((e, k) => [memberKey(e.value), k]));
          this.derive(`__rfm_order_${i}`, (r, k) => (index.get(memberKey(r[c.field])) ?? c.entries.length) * 1e6 + k);
        } else {
          this.derive(`__rfm_order_${i}`, (_r, k) => k);
        }
      }
      if (l.path) {
        const p = l.path;
        if (p.kind === 'discrete') {
          const members = orderedMembers(real, p.field.name, this.explicitOrder(p.field) ?? undefined);
          const index = new Map(members.map((m, k) => [memberKey(m), k]));
          this.derive(`__rfm_path_${i}`, (r) => index.get(memberKey(r[p.field.name])) ?? members.length);
        } else {
          this.derive(`__rfm_path_${i}`, (r) => {
            const v = r[p.field.name];
            return v instanceof Date ? v.getTime() : v;
          });
        }
      } else if (l.mark === 'polygon') {
        this.derive(`__rfm_path_${i}`, (_r, k) => k);
      }
      if (l.mark === 'tile' && isFieldUse(l.size)) {
        const size = l.size.field.name;
        const members = new Set(real);
        const tiles = tilesOf(this.rows.map((r) => members.has(r) ? r[size] : null), this.options.width, this.options.height);
        ['x', 'x2', 'y', 'y2'].forEach((edge, k) => this.derive(`__rfm_tile_${edge}_${i}`, (_r, row) => tiles[row]?.[k] ?? null));
        const left = tiles.filter((tile) => tile === null).length - (this.rows.length - real.length);
        if (left > 0) this.warnings.push(`layer ${i} (tile): ${left} rows have no positive finite size and no tile`);
      }
    });
  }

  resolveMarkScale(
    scale: AnyScale,
    layer: LayerDescription,
    index: number,
    rows: readonly Row[],
    kept: ReadonlySet<string> | undefined,
  ): ResolvedScale {
    const cache = this.wholeView?.scales;
    if (!cache || (scale.type !== 'sequential' && scale.type !== 'diverging' && scale.type !== 'continuous')) {
      return resolveScaleWithKeptMeasureNames(scale, rows, kept);
    }
    const key = `${index}:${scale.channel}`;
    let resolved = cache.get(key);
    if (!resolved) {
      resolved = resolveScaleWithKeptMeasureNames(scale, this.drawnBy(layer, this.wholeDataRows()), kept);
      cache.set(key, resolved);
    }
    return resolved;
  }

  templateOf(v: FieldUse | readonly FieldUse[] | Template | undefined, tooltip: boolean): Template | null {
    if (v === undefined) return null;
    if (isTemplate(v)) return v;
    const uses = asArray(v);
    if (uses.length === 0) return null;
    return tooltip ? tooltipLinesOf(uses) : linesOf(uses);
  }

  colorScaleOf(l: LayerDescription): ColorScale | null {
    const c = l.color;
    if (c === undefined || typeof c === 'string') return null;
    if (!isFieldUse(c)) return c;
    if (c.kind === 'discrete') return colorScale.categorical(c);
    if (c.field.type !== 'number') this.fail(`continuous color on ${c.field.name} needs a number field`);
    return colorScale.sequential(c);
  }

  sizeScaleOf(l: LayerDescription): SizeScale | null {
    const s = l.size;
    if (s === undefined || typeof s === 'number' || l.mark === 'gantt' || l.mark === 'tile') return null;
    return isFieldUse(s) ? sizeScaleFor(s, l.mark, this.rows) : s;
  }

  /**
   * What a null draws on the chart's continuous color and size scales. Vega-Lite drops a mark whose value on a
   * continuous scale is null; Tableau draws it, so each such channel gets an output for nulls: the ramp's null
   * color, or the smallest size. Vega-Lite takes one output per channel for the whole chart: the first layer's.
   */
  invalidOutputs(): Json | null {
    const out: Json = {};
    for (const l of this.desc.layers) {
      const color = this.colorScaleOf(l);
      if (color && color.type !== 'categorical' && out['color'] === undefined) out['color'] = { value: color.nullColor ?? DEFAULT_NULL_COLOR };
      const size = this.sizeScaleOf(l);
      const channel = l.mark === 'line' ? 'strokeWidth' : l.mark === 'pie' ? 'radius' : 'size';
      if (size?.type === 'continuous' && out[channel] === undefined) out[channel] = { value: size.range[0] };
    }
    return Object.keys(out).length > 0 ? out : null;
  }

  shapeScaleOf(l: LayerDescription): ShapeScale | null {
    const s = l.shape;
    if (s === undefined || typeof s === 'string') return null;
    return isFieldUse(s) ? shapeScale.categorical(s) : s;
  }

  /**
   * The continuous fields a layer's marks are positioned by: its own measure, or every continuous field on
   * the shelves of the panes it draws in. A row where all of them are null draws no mark (as in Tableau).
   */
  measuresOf(l: LayerDescription): string[] {
    if (l.measure) return [l.measure.name];
    const out: string[] = [];
    for (const item of [...this.rowsShelf.continuous, ...this.colsShelf.continuous]) {
      for (const u of isDual(item) ? [item.primary, item.secondary] : [item]) out.push(u.field.name);
    }
    return out;
  }

  /** The rows a layer draws: those of its grain when the chart has a grain column, else by {@link measuresOf}. */
  drawnBy<R extends Record<string, unknown>>(l: LayerDescription, rows: readonly R[]): readonly R[] {
    const grain = this.desc.grain;
    if (grain) return rows.filter((r) => r[grain.name] === l.grain);
    return drawnRows(rows, this.measuresOf(l));
  }

  /** The filters a layer's units apply to the chart's rows: placeholders and totals out, and only the layer's own grain. */
  unitFilters(l: LayerDescription): string[] {
    const out = this.hasPlaceholders() ? [`datum.${PLACEHOLDER_FIELD} !== true`] : [];
    if (this.hasTotals()) out.push(NOT_TOTAL);
    if (this.desc.grain) out.push(`datum[${JSON.stringify(this.desc.grain.name)}] === ${String(l.grain)}`);
    return out;
  }

  stackOf(l: LayerDescription): StackMode {
    return l.stack ?? (l.mark === 'bar' || l.mark === 'area' || l.mark === 'pie' ? 'on' : 'off');
  }

  /**
   * The radius in pixels of the largest mark when every layer draws unstacked circles of one size each
   * (no size field) and no pane has a dual axis; null otherwise, where the automatic range keeps its 5%.
   */
  circleRadius(): number | string | null {
    const layers = this.desc.layers;
    if (!layers.every((l) => l.mark === 'circle' && !isFieldUse(l.size) && this.stackOf(l) === 'off')) return null;
    if ([...this.rowsShelf.continuous, ...this.colsShelf.continuous].some(isDual)) return null;
    const radii = layers.map((l): number | string => {
      const across = l.band !== undefined ? this.circleAcross(l.band) : null;
      if (across === null) return Math.sqrt(drawnPointArea(l) / Math.PI);
      return typeof across === 'number' ? across / 2 : `${across} / 2`;
    });
    if (radii.every((r): r is number => typeof r === 'number')) return Math.max(...radii);
    return radii.length === 1 ? (radii[0] as string) : `max(${radii.join(', ')})`;
  }

  /**
   * The diameter in pixels of a circle drawn at `share` of its band ({@link LayerDescription.band}): a
   * number where the pane's size is known, else an expression of the plot's `width` and `height`; null
   * where the circle has no band to be sized by (a continuous axis with nothing discrete across it).
   */
  circleAcross(share: number): number | string | null {
    const step = this.composite ? null : this.standardStep();
    const side = (shelf: ShelfInfo): { kind: 'continuous' | 'band' | 'empty'; length: number | string } | null => {
      const channel = shelf.name === 'rows' ? 'height' : 'width';
      const whole = this.cell ? this.cell[channel] : step && channel === 'width' ? step.members * step.width : channel;
      if (shelf.continuous.length > 0) return { kind: 'continuous', length: whole };
      if (!shelf.band) return { kind: 'empty', length: whole };
      if (shelf.nested) return { kind: 'band', length: whole };
      const n = this.membersPerCell(shelf);
      if (n === 0) return null;
      return { kind: 'band', length: typeof whole === 'number' ? whole / n : `(${whole} / ${n})` };
    };
    const sides = [side(this.rowsShelf), side(this.colsShelf)];
    if (sides.some((s) => s === null)) return null;
    const known = sides as { kind: 'continuous' | 'band' | 'empty'; length: number | string }[];
    const continuous = known.some((s) => s.kind === 'continuous');
    const lengths = known.filter((s) => (continuous ? s.kind === 'band' : s.kind !== 'continuous')).map((s) => s.length);
    if (lengths.length === 0) return null;
    const s = Math.max(0, share);
    if (lengths.every((v): v is number => typeof v === 'number')) return Math.min(...lengths) * s;
    const shorter = lengths.length === 1 ? String(lengths[0]) : `min(${lengths.join(', ')})`;
    return `(${shorter} * ${s})`;
  }

  /**
   * The most members of a shelf's band that one cell of its outer headers holds. Tableau draws a row per
   * combination that has data, so a circle's band is one of those rows however many members the shared
   * band scale gives every cell.
   */
  membersPerCell(shelf: ShelfInfo): number {
    const band = shelf.band;
    if (!band) return 0;
    if (shelf.outer.length === 0 || [...shelf.outer, band].some((u) => this.header(u.field)?.showEmpty === true)) return this.shownMembers(band.field);
    const cells = new Map<string, Set<string>>();
    for (const r of this.rows) {
      if (r[PLACEHOLDER_FIELD] === true) continue;
      const o = JSON.stringify(shelf.outer.map((u) => memberKey(r[u.field.name])));
      const members = cells.get(o) ?? new Set<string>();
      members.add(JSON.stringify(memberKey(r[band.field.name])));
      cells.set(o, members);
    }
    return Math.max(0, ...[...cells.values()].map((m) => m.size));
  }

  /** The number of members a discrete field's header shows: every member where empty ones are shown, else those with data. */
  shownMembers(f: Field): number {
    const shown = this.header(f)?.showEmpty === true ? orderedMembers(this.rows, f.name, this.explicitOrder(f) ?? undefined) : this.rows.filter((r) => r[PLACEHOLDER_FIELD] !== true).map((r) => r[f.name]);
    return new Set(shown.map((m) => memberKey(m))).size;
  }

  /**
   * Tableau's automatic range of a circle chart's measure ({@link circleRange}), over what every layer
   * draws and the references on the axis; a number pair in a composite chart, whose pane length is
   * known, else an expression of the plot's length. Null where {@link circleRadius} is.
   */
  circleDomain(f: Field, channel: 'x' | 'y', zero: boolean): [number, number] | { expr: string } | null {
    const radius = this.circleRadius();
    if (radius === null) return null;
    const real = this.dataRows();
    const values = this.desc.layers.flatMap((l) =>
      this.drawnBy(l, real)
        .map((r) => r[f.name])
        .filter((v): v is number => typeof v === 'number' && Number.isFinite(v)),
    );
    values.push(...this.referenceExtent(f, null));
    if (values.length === 0) return null;
    const extent: CircleExtent<number | string> = {
      min: values.reduce((m, v) => Math.min(m, v)),
      max: values.reduce((m, v) => Math.max(m, v)),
      zero,
      whole: values.every((v) => Number.isInteger(v)),
      radius,
    };
    const length = this.cell ? (channel === 'x' ? this.cell.width : this.cell.height) : null;
    if (length !== null && typeof radius === 'number') return circleRange({ ...extent, radius }, length);
    return { expr: circleRangeExpr(extent, length !== null ? String(length) : channel === 'x' ? 'width' : 'height') };
  }

  validateLayers(): void {
    this.desc.layers.forEach((l, i) => {
      const where = `layer ${i} (${l.mark})`;
      if (l.shape !== undefined && l.mark !== 'shape') this.fail(`${where}: the shape channel applies to mark "shape" only`);
      if (l.angle !== undefined && l.mark !== 'pie') this.fail(`${where}: the angle channel applies to mark "pie" only`);
      if (l.angle !== undefined && l.angle.kind !== 'continuous') this.fail(`${where}: angle takes a continuous field`);
      if (l.path !== undefined && l.mark !== 'line' && l.mark !== 'polygon') this.fail(`${where}: the path channel applies to marks "line" and "polygon" only`);
      if (l.mark === 'polygon' && l.size !== undefined) this.warnings.push(`${where}: a polygon has no size; its size is not drawn`);
      if (l.mark === 'pie' && l.stack === 'off') this.warnings.push(`${where}: a pie always stacks its wedges; stack "off" has no effect`);
      if (l.mark === 'line' && this.stackOf(l) !== 'off' && l.stackOrder === 'data') {
        this.fail(`${where}: stacked lines stack in color order; stackOrder "data" is not supported for lines`);
      }
      if (l.mark === 'gantt' && l.size !== undefined && !isFieldUse(l.size) && typeof l.size !== 'number') {
        this.fail(`${where}: a Gantt bar's size is the continuous field giving its length, not a scale`);
      }
      if (l.mark === 'gantt' && isFieldUse(l.size) && l.size.kind !== 'continuous') this.fail(`${where}: a Gantt bar's size must be continuous`);
      if (l.mark === 'tile' && !(isFieldUse(l.size) && l.size.kind === 'continuous' && this.desc.layers.length === 1 && !this.desc.rows?.length && !this.desc.columns?.length && l.labelText === undefined && !isTemplate(l.label))) {
        this.fail(`${where}: tiles need a continuous size field, no other layer and nothing on rows or columns, and take no label template`);
      }
      if (l.opacity !== undefined && (l.opacity < 0 || l.opacity > 1)) this.fail(`${where}: opacity must be between 0 and 1`);
      if (this.desc.grain && l.grain === undefined) this.fail(`${where}: the chart's rows say their grain, so each layer names the grain it draws`);
      if (!this.desc.grain && l.grain !== undefined) this.fail(`${where}: a layer's grain needs the chart's grain column`);
    });
  }

  // ---- panes -------------------------------------------------------------------------------------

  slotsOf(pane: PaneInfo): Slot[] {
    const { rowItem, colItem } = pane;
    if (isDual(rowItem) && isDual(colItem)) this.fail('a dual axis on both rows and columns of one pane is not supported');
    const xFor = (u: FieldUse | null): FieldUse | null => u ?? (this.colsShelf.nested ? null : this.colsShelf.band);
    const yFor = (u: FieldUse | null): FieldUse | null => u ?? (this.rowsShelf.nested ? null : this.rowsShelf.band);
    const mk = (x: FieldUse | null, y: FieldUse | null, secondary: boolean): Slot => {
      const xc = x?.kind === 'continuous' ? x : null;
      const yc = y?.kind === 'continuous' ? y : null;
      return {
        x,
        y,
        secondary,
        measures: [xc, yc].filter((u): u is FieldUse => u !== null).map((u) => u.field),
        value: yc ? 'y' : xc ? 'x' : null,
      };
    };
    if (isDual(rowItem)) {
      const x = xFor(isDual(colItem) ? null : colItem);
      return [mk(x, rowItem.primary, false), mk(x, rowItem.secondary, true)];
    }
    if (isDual(colItem)) {
      const y = yFor(rowItem);
      return [mk(colItem.primary, y, false), mk(colItem.secondary, y, true)];
    }
    return [mk(xFor(colItem), yFor(rowItem), false)];
  }

  layersFor(slot: Slot): number[] {
    const own = this.desc.layers.flatMap((l, i) => (l.measure && slot.measures.some((m) => m.name === l.measure?.name) ? [i] : []));
    if (own.length > 0) return own;
    return this.desc.layers.flatMap((l, i) => (l.measure ? [] : [i]));
  }

  /**
   * The domain each dual-axis measure of a faceted pane would have as one scale shared by all cells: the
   * extent of what its layers draw (stacked totals, Gantt ends, zero unless excluded), over every cell. A
   * synchronized pair shares the primary axis's range over both measures. Measures whose axis is independent per\n   * pane are left alone.
   */
  shareDualDomains(pane: PaneInfo): void {
    const real = this.dataRows();
    const outer = [...this.rowsShelf.outer, ...this.colsShelf.outer].map((u) => u.field.name);
    const slots = this.slotsOf(pane);
    const extents = slots.map((slot) => {
      const use = slot.value === 'y' ? slot.y : slot.value === 'x' ? slot.x : null;
      if (!use || this.axis(use.field)?.independent) return null;
      const across = slot.value === 'y' ? this.colsShelf : this.rowsShelf;
      // A nested band is a facet level: its members are cells of their own, as a band's are.
      const other = (slot.value === 'y' ? slot.x : slot.y) ?? (across.nested ? across.band : null);
      const values: number[] = [];
      for (const i of this.layersFor(slot)) {
        const l = this.desc.layers[i] as LayerDescription;
        const drawn = this.drawnBy(l, real).filter((r) => r[use.field.name] !== null && r[use.field.name] !== undefined);
        const num = (v: unknown): number | null => (v instanceof Date ? v.getTime() : typeof v === 'number' && Number.isFinite(v) ? v : null);
        const stack = l.mark === 'gantt' || l.mark === 'pie' ? 'off' : this.stackOf(l);
        if (stack === 'percent') {
          values.push(0, 1);
        } else if (stack === 'on') {
          const sums = new Map<string, { pos: number; neg: number }>();
          for (const r of drawn) {
            const v = num(r[use.field.name]);
            if (v === null) continue;
            const key = JSON.stringify([...outer, ...(other ? [other.field.name] : [])].map((n) => domainValue(r[n] as Member)));
            const s = sums.get(key) ?? { pos: 0, neg: 0 };
            if (v >= 0) s.pos += v;
            else s.neg += v;
            sums.set(key, s);
          }
          for (const s of sums.values()) values.push(s.pos, s.neg);
        } else {
          for (const r of drawn) {
            const v = num(r[use.field.name]);
            if (v === null) continue;
            values.push(v);
            const d = l.mark === 'gantt' && isFieldUse(l.size) ? num(r[l.size.field.name]) : null;
            if (d !== null) values.push(use.field.type === 'date' ? v + d * MS_PER_DAY : v + d);
          }
        }
      }
      values.push(...this.referenceExtent(use.field, other ?? null));
      const a = this.axis(use.field);
      const bars = this.layersFor(slot).some((i) => fromZero(this.desc.layers[i] as LayerDescription));
      if (bars) values.push(0);
      if (values.length === 0) return null;
      const min = values.reduce((m, v) => Math.min(m, v));
      const max = values.reduce((m, v) => Math.max(m, v));
      const zero = use.field.type === 'number' && a?.scale !== 'log' && (a?.includeZero ?? true);
      return { field: use.field, min, max, zero, bars };
    });
    const dual = isDual(pane.rowItem) ? pane.rowItem : isDual(pane.colItem) ? pane.colItem : null;
    const present = extents.filter((e): e is { field: Field; min: number; max: number; zero: boolean; bars: boolean } => e !== null);
    if (present.length === 0) return;
    // A synchronized secondary axis follows the primary: its range (fixed ends included) over both measures.
    const union = {
      min: Math.min(...present.map((e) => e.min)),
      max: Math.max(...present.map((e) => e.max)),
      zero: present.some((e) => e.zero),
      bars: present.some((e) => e.bars),
    };
    for (const e of present) {
      const governing = dual?.synchronized ? dual.primary.field : e.field;
      const a = this.axis(governing);
      const ext = dual?.synchronized ? union : e;
      const automatic = governing.type === 'number' && a?.scale !== 'log' && a?.min === undefined && a?.max === undefined;
      const [lo, hi] = automatic ? paddedExtent(ext.min, ext.max, ext.zero, ext.bars) : [ext.min, ext.max];
      this.sharedDomains.set(e.field.name, {
        domain: [a?.min !== undefined ? vlTime(a.min) : lo, a?.max !== undefined ? vlTime(a.max) : hi],
        nice: false,
      });
    }
  }

  buildPane(pane: PaneInfo, showX: boolean, showY: boolean): Json {
    const slots = this.slotsOf(pane);
    const dual = isDual(pane.rowItem) ? pane.rowItem : isDual(pane.colItem) ? pane.colItem : null;
    const dualChannel = isDual(pane.rowItem) ? 'y' : 'x';
    const marks: GrammarPaneMark[] = [];
    const groups = slots.map((slot, s) => {
      const layerIdx = this.layersFor(slot);
      const units: Json[] = [];
      for (const ref of this.bandUnits(slot, showX, showY)) units.push(ref);
      for (const i of layerIdx) {
        this.layerUsed[i] = true;
        const l = this.desc.layers[i] as LayerDescription;
        units.push(...this.layerUnits(l, i, slot, showX, showY));
        marks.push({ layer: i, mark: l.mark, secondary: slot.secondary, encodings: [...this.positionBindings(slot), ...this.layerBindings(l)] });
      }
      units.push(...this.lineUnits(slot, showX, showY));
      if (units.length === 0) this.fail(`pane ${pane.row},${pane.column} has no layer to draw`);
      if (this.leavesOutZero(slot.x) || this.leavesOutZero(slot.y)) for (const unit of units) (unit['mark'] as Json)['clip'] = true;
      return s === 0 ? [...this.dividerUnits(pane), ...units] : units;
    });
    const first = slots[0] as Slot;
    this.gridPanes.push({
      row: pane.row,
      column: pane.column,
      x: first.x ? binding('x', first.x) : null,
      y: first.y ? binding('y', first.y) : null,
      marks,
    });
    const own = this.ownLegendScales();
    const layered = (units: Json[]): Json => (own ? { layer: units, resolve: { scale: own } } : { layer: units });
    // Even a lone unit is wrapped in a layer: a named top-level unit would prefix its scales' names with its own.
    if (groups.length === 1) return layered(groups[0] as Json[]);
    return {
      layer: groups.map(layered),
      resolve: { scale: { ...own, [dualChannel]: dual?.synchronized ? 'shared' : 'independent' }, axis: { [dualChannel]: 'independent' } },
    };
  }

  /**
   * The color, size and shape channels whose scales differ between layers, each resolved per layer.
   * Vega-Lite otherwise shares a channel's scale across layers: the union of their domains with the
   * first layer's range, so one layer is drawn in another's colors (and Vega fails outright when
   * both domains hold a null member).
   */
  ownLegendScales(): Json | null {
    const own: Json = {};
    for (const channel of ['color', 'size', 'shape'] as const) {
      const scales = [...this.resolved.values()].flatMap((s) => (s[channel] ? [JSON.stringify([s[channel].field, s[channel].vegaLite])] : []));
      if (new Set(scales).size > 1) own[channel] = 'independent';
    }
    return Object.keys(own).length > 0 ? own : null;
  }

  /**
   * The space between facet cells. Under nested headers the cells lie flush, one row or column of the
   * table each, as Tableau draws them; otherwise each pane stands apart.
   */
  facetSpacing(): number {
    return this.headerBands ? 0 : FACET_SPACING;
  }

  wrapFacet(
    spec: Json,
    row: FacetInfo | null,
    col: FacetInfo | null,
    showRow: boolean,
    showCol: boolean,
    cell: { width: number; height: number },
    dual: 'x' | 'y' | null,
  ): Json {
    // Vega-Lite hoists filters shared by every layer above the facet, which would drop the placeholder
    // rows of empty members; an invisible layer that keeps them makes the facet still create their cells.
    const kept = this.hasPlaceholders() ? { layer: [...('layer' in spec && !('resolve' in spec) ? (spec['layer'] as Json[]) : [spec]), PLACEHOLDER_KEEPER] } : spec;
    const sized = { ...kept, width: cell.width, height: cell.height };
    if (!row && !col) return sized;
    const facet: Json = {};
    if (row) facet['row'] = this.facetChannel(row, showRow && !this.headerBands, 'row');
    if (col) facet['column'] = this.facetChannel(col, showCol && !this.headerBands, 'column');
    const spacing = this.facetSpacing();
    const out: Json = { facet, spec: sized, spacing: this.options.cell?.compact ? { row: spacing, column: 0 } : spacing };
    // The header bands are laid out by the cells' size alone: axis labels must not widen a cell's slot.
    if (this.headerBands) out['bounds'] = 'flush';
    const independent: Json = {};
    for (const a of this.desc.axes ?? []) {
      if (!a.independent) continue;
      const name = fieldOf(a.field).name;
      if (this.colsShelf.continuous.some((u) => usesField(u, name))) independent['x'] = 'independent';
      if (this.rowsShelf.continuous.some((u) => usesField(u, name))) independent['y'] = 'independent';
    }
    // Vega-Lite cannot share a layer's own (dual-axis) scales across facet cells: it fails to find them. The
    // facet makes them per cell, and each gets the domain computed over all cells (see shareDualDomains). A
    // synchronized pair has one scale in the layer, which the facet shares as it shares any other: its axis is
    // drawn once per facet row or column, as Tableau draws it, and `dual` is null for it.
    if (dual) independent[dual] = 'independent';
    if (Object.keys(independent).length > 0) out['resolve'] = { scale: independent };
    return out;
  }

  /**
   * Nested headers, as Tableau draws them: one band per header level, outer levels spanning the cells of
   * their inner members, column headers above or below the cells (see {@link columnBands}) and row headers
   * to their left. Each band's pixel scale is the facet's own layout (fixed-size cells and flush bounds), so the
   * bands line up with the cells exactly. Hidden levels draw no band. The column levels' field label is
   * drawn in a strip above the cells and the bands there. A row level's field label is drawn above its band,
   * in the row of the innermost column band above the cells, or in a strip of its own without one.
   */
  withHeaderBands(body: Json, row: FacetInfo | null, col: FacetInfo | null, cell: { width: number; height: number }): Json {
    const inner = { ...body };
    delete inner['autosize'];
    const { above, below } = this.columnBands(col);
    const colLevels = [...above, ...below];
    const rowLevels = visibleLevels(row);
    const colLabel = this.columnFieldLabel(col);
    const strip = fieldLabelStrip(row, above, colLabel);
    const independent = { scale: { x: 'independent', y: 'independent' } };
    let out: Json = inner;
    const width = (col?.members ?? 1) * cell.width;
    if (colLevels.length > 0) {
      const bandUnit = (level: GrammarHeaderLevel): Json => headerBandUnit('columns', level, width, level.height ?? BAND_HEIGHT, cell.width, 0, this.options.cell?.compact);
      const units = above.map(bandUnit);
      if (colLabel !== null) {
        units.unshift({
          name: `${HEADER_MARK}label_columns_${colLevels.map((v) => markSafe(v.field)).join('_')}`,
          data: { values: [{ label: colLabel }] },
          width,
          height: strip,
          view: { stroke: null },
          mark: { type: 'text', fontSize: 11, color: '#333333', baseline: 'middle', align: 'left', limit: width - 8 },
          encoding: { x: { value: 4 }, y: { value: strip / 2 }, text: { field: 'label' } },
        });
      }
      out = { vconcat: [...units, out, ...below.map(bandUnit)], spacing: 0, resolve: independent };
    }
    if (colLabel === null && strip > 0) {
      out = { vconcat: [{ name: `${HEADER_MARK}strip`, data: { values: [] }, mark: 'point', width, height: strip, view: { stroke: null } }, out], spacing: 0, resolve: independent };
    }
    if (rowLevels.length > 0) {
      const height = (row?.members ?? 1) * cell.height;
      const offset = bandsHeight(above) + strip;
      const ascent = this.options.rowBandAscent ?? 0;
      const labelRow = above.at(-1)?.height ?? BAND_HEIGHT;
      const units = rowLevels.map((band) => {
        const { level, label } = band;
        const unit = headerBandUnit('rows', level, rowBandWidth(band), height + ascent, cell.height, offset + ascent);
        if (label === null) return unit;
        const labelUnit = {
          name: `${HEADER_MARK}label_rows_${markSafe(level.field)}`,
          data: { values: [{ field: level.field, label }] },
          mark: { type: 'text', fontSize: 11, color: '#333333', baseline: 'middle', align: 'left', limit: rowBandWidth(band) - 8 },
          encoding: { x: { value: 4 }, y: { value: offset - Math.min(offset, labelRow) / 2 }, text: { field: 'label' } },
        };
        return { ...unit, layer: [...(unit['layer'] as Json[]), labelUnit] };
      });
      out = { hconcat: [...units, out], spacing: 0, resolve: independent };
    }
    return { ...out, autosize: { type: 'pad' } };
  }

  /**
   * The visible column header levels, by side of the cells. Tableau draws the innermost column field below a
   * plot whose rows have an axis, and every other one above. The innermost is a level here only when nested.
   */
  columnBands(col: FacetInfo | null): { above: GrammarHeaderLevel[]; below: GrammarHeaderLevel[] } {
    const levels = col?.levels ?? [];
    const split = this.colsShelf.nested && this.rowsShelf.continuous.length > 0 ? levels.length - 1 : levels.length;
    return { above: levels.slice(0, split).filter((v) => v.visible), below: levels.slice(split).filter((v) => v.visible) };
  }

  /**
   * The one field label Tableau draws above nested column headers, its fields' labels outer first, "A / B".
   * Null when none is labelled, or when the shelf's innermost field is the cells' own band, whose axis
   * title is its label.
   */
  columnFieldLabel(col: FacetInfo | null): string | null {
    if (this.colsShelf.band && !this.colsShelf.nested) return null;
    const labels = visibleLevels(col).flatMap(({ label }) => (label === null ? [] : [label]));
    return labels.length > 0 ? labels.join(' / ') : null;
  }

  facetChannel(f: FacetInfo, show: boolean, channel: 'row' | 'column'): Json {
    const header: Json = show && f.visible ? { ...formatRef(f.format), ...this.totalLabelExpr(f.field), labelAngle: f.labelAngle ?? 0, title: f.title } : { labels: false, title: null };
    if (channel === 'row' && show && f.visible) header['labelAlign'] = 'left';
    // Tableau draws a column header in a band of its own height, 20 px unless the worksheet stores
    // one, its labels centred in it. Vega-Lite's band is the label box and its padding; the room above
    // the labels is the view's top padding, as nothing else is drawn above an untitled header.
    if (channel === 'column' && show && f.visible && (f.labelAngle ?? 0) === 0) {
      const band = f.height ?? COLUMN_HEADER_BAND;
      const room = f.title ? 0 : Math.max(0, Math.round(band / 2) - HEADER_INK_MIDDLE);
      Object.assign(header, { labelBaseline: 'top', labelPadding: f.title ? 0 : Math.max(0, band - HEADER_LABEL_BOX - room) });
      this.headerRoom = Math.max(this.headerRoom, room);
      if (this.options.cell?.compact) header['labelLimit'] = this.options.cell.width;
    }
    // Vega fails to draw a sorted facet of no rows crossed with another facet (its cells' sort has no
    // items to sort), and with no rows there is nothing to order.
    const sort = f.sortField && this.rows.length > 0 ? { field: f.sortField, op: 'min' } : null;
    return { field: vlField(f.field), type: f.type, sort, header };
  }

  /**
   * Column headers drawn as a top axis (a text table, a heat map) in Tableau's band: 20 px unless the
   * worksheet stores a height, labels centred in it. The labels hang from their top so the band's room
   * above them is the view's top padding, as for a facet header; Vega measures the padding from the
   * axis line, which an offset moves.
   */
  private topHeaderBand(height: number | undefined, axis: Json): Json {
    const band = height ?? COLUMN_HEADER_BAND;
    const room = Math.max(0, Math.round(band / 2) - HEADER_INK_MIDDLE);
    const offset = typeof axis['offset'] === 'number' ? axis['offset'] : 0;
    this.headerRoom = Math.max(this.headerRoom, room);
    return { labelBaseline: 'top', labelPadding: Math.max(HEADER_LABEL_BOX, band - room) - offset };
  }

  // ---- encodings ----------------------------------------------------------------------------------

  position(use: FieldUse, channel: 'x' | 'y', show: boolean, secondary: boolean, bars = false): Json {
    const f = use.field;
    if (use.kind === 'discrete') {
      const h = this.header(f);
      const enc: Json = { field: vlField(f.name), type: f.type === 'string' ? 'nominal' : 'ordinal' };
      const order = this.explicitOrder(f);
      if (h?.showEmpty) {
        if (!order) this.fail(`header ${f.name}: showEmpty needs an explicit member order`);
        enc['scale'] = { domain: orderedMembers(this.rows, f.name, order).map(domainValue) };
      } else {
        enc['sort'] = this.sortFor(f);
      }
      const title = h?.title === undefined ? f.title : h.title;
      // Column headers under a vertical axis lie below the plot; Tableau writes their field label above it.
      const labelAbove = title !== null && channel === 'x' && !this.composite && this.rowsShelf.continuous.length > 0;
      // With no axis on rows (a text table, a heat map), Tableau draws the column headers above the panes.
      const onTop = channel === 'x' && !secondary && this.rowsShelf.continuous.length === 0;
      const divider = this.dividerCells.get(channel === 'y' ? 'rows' : 'columns');
      const divided = divider?.band ? { grid: true, gridColor: divider.color, ...dash(divider.pattern, 'gridDash'), tickBand: 'extent' } : { grid: false };
      enc['axis'] =
        show && (h?.visible ?? true)
          ? {
              title,
              ...formatRef(h?.format ?? f.format ?? defaultFormat(f.type)),
              ...this.totalLabelExpr(f.name),
              labelAngle: h?.labelAngle ?? (channel === 'x' ? 0 : undefined),
              ...divided,
              ...ruler(this.headerRuler(channel), channel, onTop),
              ticks: false,
              ...(onTop ? { orient: 'top' } : {}),
              ...(labelAbove ? { titleY: { expr: '-height - 4' }, titleBaseline: 'bottom' } : {}),
            }
          : divider?.band
            ? { title: null, labels: false, ticks: false, domain: false, ...divided }
            : null;
      if (onTop && enc['axis'] && title === null && (h?.labelAngle ?? 0) === 0) Object.assign(enc['axis'] as Json, this.topHeaderBand(h?.height, enc['axis'] as Json));
      return stripUndefined(enc);
    }
    const a = this.axis(f);
    const s = this.scaleAxis(f);
    const enc: Json = { field: vlField(f.name), type: f.type === 'date' ? 'temporal' : 'quantitative' };
    const scale: Json = {};
    if (f.type === 'date') scale['type'] = 'utc';
    if (s?.scale === 'log') scale['type'] = 'log';
    // A log scale never includes zero; Vega-Lite warns if `zero` is set on one at all.
    if (f.type === 'number' && s?.scale !== 'log') scale['zero'] = (s?.includeZero ?? true) && !this.leavesOutZero(use);
    const empty = this.isEmpty();
    const fixed = empty
      ? // No rows: Tableau draws a blank sheet. A fixed domain keeps Vega from deriving one from no values
        // (it would warn "Infinite extent"); the axis is hidden, as Tableau shows none.
        emptyDomain(s, f.type === 'date' ? MS_PER_DAY : 1, s?.scale === 'log')
      : s?.min !== undefined && s.max !== undefined
        ? [vlTime(s.min), vlTime(s.max)]
        : null;
    if (empty) delete scale['zero'];
    const own = f.format === undefined || f.format.id.startsWith(AUTOMATIC_DATE) || f.format.id === AUTOMATIC_PERCENT ? undefined : f.format;
    // A date axis with no tick setting takes Tableau's automatic calendar ticks, and with no format of
    // its own (the axis's or the field's) their automatic labels too.
    const automaticDate = f.type === 'date' && !empty && a?.majorTicks === undefined && a?.tickCount === undefined;
    const automaticDateLabels = automaticDate && a?.format === undefined && own === undefined;
    const dateLevel = automaticDate ? (a?.format?.unit ?? f.format?.unit) : undefined;
    // Vega-Lite turns a literal date domain into one that conflicts with the scale's own when a Gantt bar's
    // end (x2/y2) shares it, and warns; an expression is taken as it is.
    const shared = empty ? undefined : this.sharedDomains.get(f.name);
    const circles = f.type === 'number' && s?.scale !== 'log' && !empty && !a?.independent ? this.circleDomain(f, channel, s?.includeZero ?? true) : null;
    if (shared) {
      scale['domain'] = f.type === 'date' ? { expr: `[${shared.domain.join(', ')}]` } : shared.domain;
      // An explicit domain turns Vega-Lite's default rounding off; the shared scale it stands for has it.
      if (shared.nice) scale['nice'] = true;
    } else if (fixed) scale['domain'] = f.type === 'date' ? { expr: `[${fixed.join(', ')}]` } : fixed;
    else if (s?.min !== undefined) scale['domainMin'] = vlTime(s.min);
    else if (s?.max !== undefined) scale['domainMax'] = vlTime(s.max);
    else if (circles !== null) {
      scale['nice'] = false;
      scale['domain'] = circles;
    } else if ((f.type === 'number' && s?.scale !== 'log' && !empty) || automaticDate) {
      // Tableau's automatic range: the data's extent widened by 5% at each end, not rounded to the
      // ticks; a bar's zero baseline is not widened.
      const length = this.cell ? (channel === 'x' ? this.cell.width : this.cell.height) : null;
      scale['nice'] = false;
      scale['padding'] = length !== null ? length * PADDING_SHARE : { expr: `${channel === 'x' ? 'width' : 'height'} * ${PADDING_SHARE}` };
      if (bars && f.type === 'number') {
        const values = this.dataRows().map((r) => r[f.name]).filter((v): v is number => typeof v === 'number');
        values.push(...this.referenceExtent(f, null));
        if (values.every((v) => v >= 0)) scale['domainMin'] = 0;
        else if (values.every((v) => v <= 0)) scale['domainMax'] = 0;
      }
    }
    if (s?.reversed) scale['reverse'] = true;
    enc['scale'] = scale;
    const major = a?.majorTicks;
    const shown = show && (a?.visible ?? true);
    // Grid lines do not depend on whether this pane shows the axis: a hidden axis keeps them. Tableau draws
    // none along a date axis unless the worksheet sets them.
    const grid = major === false ? false : (a?.grid ?? f.type !== 'date');
    if (!empty && (shown || grid !== false)) {
      const automatic = f.format?.id === AUTOMATIC_PERCENT ? automaticPercentTicks : automaticTicks;
      const fmt = a?.format ?? own ?? (f.type === 'number' && s?.scale !== 'log' ? automatic : undefined);
      const length = this.cell ? (channel === 'x' ? this.cell.width : this.cell.height) : null;
      const lengthExpr = String(length ?? (channel === 'x' ? 'width' : 'height'));
      const automaticCount =
        f.type === 'number' && s?.scale !== 'log' && major === undefined
          ? { expr: `${TICK_COUNT_FUNCTION}(${TICK_DOMAIN}, ${lengthExpr}, ${JSON.stringify(fmt?.id ?? automaticTicks.id)}, ${channel === 'x'})` }
          : undefined;
      const fixedTicks = major ? majorTickSettings(major, f.type) : {};
      const level = JSON.stringify(dateLevel ?? 'day');
      const dateTicks = automaticDate
        ? {
            values: { expr: `${DATE_TICKS_FUNCTION}(${TICK_DOMAIN}, ${lengthExpr}, ${level})` },
            ...(shown && automaticDateLabels ? { labelExpr: `${DATE_TICK_LABEL_FUNCTION}(datum.value, ${TICK_DOMAIN}, ${lengthExpr}, ${level})` } : {}),
            ...(shown ? { labelFlush: false } : {}),
          }
        : {};
      const placement = {
        tickCount: a?.tickCount ?? automaticCount,
        // Tableau draws a vertical number axis's end labels inside the axis, not centred on its ends
        // (Vega-Lite already does so on x).
        labelFlush: channel === 'y' && f.type === 'number' && s?.scale !== 'log' ? true : undefined,
        ...fixedTicks,
        ...dateTicks,
        tickMinStep: f.type === 'date' && !automaticDate && fmt?.unit && !('tickCount' in fixedTicks) ? DATE_UNIT_MS[fmt.unit] : undefined,
      };
      const orient = secondary ? (channel === 'y' ? 'right' : 'top') : undefined;
      const title = a?.title === undefined ? f.title : a.title;
      const extent = a?.size === undefined ? undefined : Math.max(0, a.size - AXIS_LINE_ROOM - (title ? AXIS_TITLE_ROOM : 0));
      enc['axis'] = shown
        ? stripUndefined({
            title,
            minExtent: extent,
            maxExtent: extent,
            ...(fmt ? formatRef(fmt) : {}),
            ...axisLine(grid, 'grid', 'grid'),
            ...ruler(a?.ruler, channel, orient === 'top'),
            ...axisLine(major === false ? false : a?.ticks, 'ticks', 'tick'),
            ...(major === false ? { labels: false } : {}),
            ...placement,
            // Log ticks crowd at the top of each decade; drop the labels that would overlap.
            labelOverlap: a?.scale === 'log' ? 'greedy' : undefined,
            labelSeparation: a?.scale === 'log' ? 6 : undefined,
            orient,
          })
        : stripUndefined({ title: null, labels: false, ticks: false, domain: false, ...axisLine(grid, 'grid', 'grid'), ...placement, orient });
    } else {
      enc['axis'] = null;
    }
    return enc;
  }

  positions(slot: Slot, showX: boolean, showY: boolean): Json {
    const enc: Json = {};
    const bars = (channel: 'x' | 'y'): boolean => slot.value === channel && this.layersFor(slot).some((i) => fromZero(this.desc.layers[i] as LayerDescription));
    if (slot.x) enc['x'] = this.position(slot.x, 'x', showX, slot.secondary && slot.x.kind === 'continuous' && slot.value === 'x', bars('x'));
    if (slot.y) enc['y'] = this.position(slot.y, 'y', showY, slot.secondary && slot.y.kind === 'continuous', bars('y'));
    return enc;
  }

  layerUnits(l: LayerDescription, i: number, slot: Slot, showX: boolean, showY: boolean): Json[] {
    const scales = this.resolved.get(i) ?? {};
    const stack = this.stackOf(l);
    const stackValue = stack === 'on' ? 'zero' : stack === 'percent' ? 'normalize' : null;
    const enc = this.positions(slot, showX, showY);
    const mark: Json = { type: vlMark(l.mark) };
    const v = slot.value;
    const valueEnc = v ? (enc[v] as Json) : null;
    const order = this.derived.has(`__rfm_order_${i}`) ? { field: `__rfm_order_${i}`, type: 'quantitative' } : null;

    let pie: PlacedPie | null = null;
    if (l.mark === 'pie') {
      for (const ch of ['x', 'y']) if (enc[ch]) (enc[ch] as Json)['stack'] = null;
      pie = this.placedPie(l, i, enc, scales.size, order);
      if (pie) {
        enc['theta'] = { field: pie.start, type: 'quantitative', stack: null, scale: { domain: [0, 1] } };
        enc['theta2'] = { field: pie.end };
        if (pie.radius) enc['radius'] = pie.radius;
      } else if (l.angle) enc['theta'] = { field: vlField(l.angle.field.name), type: 'quantitative', stack: stack === 'percent' ? 'normalize' : 'zero' };
      // Without an angle Tableau divides the pie equally among its marks. The fixed domain needs no
      // extent of the stack, which a pie with no rows would not have.
      else enc['theta'] = { field: this.pieOne(), type: 'quantitative', stack: 'normalize', scale: { domain: [0, 1] } };
      if (order) enc['order'] = order;
    } else if (l.mark === 'gantt') {
      if (!v || !valueEnc) this.fail(`layer ${i} (gantt) needs a continuous field on rows or columns`);
      valueEnc['stack'] = null;
      if (isFieldUse(l.size)) {
        const start = (v === 'x' ? slot.x : slot.y) as FieldUse;
        const size = l.size.field.name;
        const end = this.derive(`__rfm_end_${i}`, (r) => {
          const s = r[start.field.name];
          const d = r[size];
          if (typeof d !== 'number') return null;
          return s instanceof Date ? new Date(s.getTime() + d * MS_PER_DAY) : typeof s === 'number' ? s + d : null;
        });
        enc[`${v}2`] = { field: end };
      } else {
        mark['type'] = 'tick';
        mark['orient'] = v === 'x' ? 'vertical' : 'horizontal';
        mark['thickness'] = 2;
      }
    } else if (l.mark === 'tile') {
      for (const ch of ['x', 'y']) {
        enc[ch] = { field: `__rfm_tile_${ch}_${i}`, type: 'quantitative', scale: { domain: [0, 1], reverse: ch === 'y' }, axis: null };
        enc[`${ch}2`] = { field: `__rfm_tile_${ch}2_${i}` };
      }
    } else if (valueEnc && v) {
      // Tableau never stacks a polygon: stacking would move its points.
      valueEnc['stack'] = l.mark === 'polygon' ? null : stackValue;
      if (order && l.mark !== 'line' && l.mark !== 'polygon') enc['order'] = order;
    }
    if ((l.mark === 'line' || l.mark === 'polygon') && this.derived.has(`__rfm_path_${i}`)) enc['order'] = { field: `__rfm_path_${i}`, type: 'quantitative' };

    if (l.mark === 'shape') mark['filled'] = false;
    if (l.mark === 'circle' || l.mark === 'square' || l.mark === 'polygon') mark['filled'] = true;
    // A square with no size between headers on both shelves (a heat map) fills its cell, as Tableau draws it. A
    // nested band is a facet level, so the square spans the cell along it.
    const typeOf = (ch: 'x' | 'y'): unknown => (enc[ch] as Json | undefined)?.['type'];
    const isBand = (ch: 'x' | 'y'): boolean => typeOf(ch) === 'nominal' || typeOf(ch) === 'ordinal';
    const fills = (ch: 'x' | 'y'): boolean => isBand(ch) || (enc[ch] === undefined && (ch === 'x' ? this.colsShelf : this.rowsShelf).nested);
    if (l.mark === 'square' && l.size === undefined && !scales.size && fills('x') && fills('y')) {
      mark['type'] = 'rect';
      delete mark['filled'];
      // Tableau draws a cell's 1-pixel border in the row of pixels where its band starts; Vega strokes on the edge,
      // half in each of two rows, which blends the two colours. Half a pixel on lays it on one row.
      if (l.border !== undefined) Object.assign(mark, { xOffset: 0.5, x2Offset: 0.5, yOffset: 0.5, y2Offset: 0.5 });
    }
    if (l.mark === 'text') {
      mark['lineBreak'] = '\n';
      this.applyLabelStyle(mark, l);
    }
    if (typeof l.color === 'string') mark['color'] = l.color;
    else if (!scales.color && l.mark !== 'text') mark['color'] = DEFAULT_MARK_COLOR;
    if (scales.color) enc['color'] = this.scaleEncoding(scales.color, this.colorScaleOf(l)?.use as FieldUse);
    if (typeof l.size === 'number') {
      if (l.mark === 'line') mark['strokeWidth'] = l.size;
      else if (l.mark === 'text') mark['fontSize'] = l.size;
      else if (l.mark === 'pie') mark['outerRadius'] = this.pieRadius(l.size);
      else if (l.mark !== 'gantt' && l.mark !== 'polygon') mark['size'] = l.size;
    } else if (l.mark === 'line' && !scales.size) {
      mark['strokeWidth'] = DEFAULT_LINE_WIDTH;
    }
    if (pie?.outerRadius !== undefined) mark['outerRadius'] = pie.outerRadius;
    if (l.border !== undefined && (l.mark === 'circle' || l.mark === 'square') && !scales.size && mark['type'] !== 'rect') {
      // Tableau draws a point's border outside its fill; Vega strokes on the edge. The mark grows by the stroke so its fill keeps its size.
      mark['size'] = drawnPointArea(l);
    }
    const across = l.mark === 'circle' && l.band !== undefined && !isFieldUse(l.size) && !scales.size ? this.circleAcross(l.band) : null;
    // Vega's circle of size `s` is `sqrt(s)` pixels across.
    if (across !== null) mark['size'] = typeof across === 'number' ? across * across : { expr: `pow(${across}, 2)` };
    if (scales.size && l.mark !== 'polygon' && !pie?.radius) {
      const sizeChannel = l.mark === 'line' ? 'strokeWidth' : l.mark === 'pie' ? 'radius' : 'size';
      enc[sizeChannel] = this.scaleEncoding(scales.size, this.sizeScaleOf(l)?.use as FieldUse);
    }
    if (typeof l.shape === 'string') mark['shape'] = l.shape;
    else if (l.mark === 'shape' && !scales.shape) mark['shape'] = 'circle';
    if (l.mark === 'line' && l.markers === true) {
      // Vega-Lite's overlay takes an encoded colour but not the line's own constant one.
      const point: Json = { filled: true, size: LINE_MARKER_AREA };
      if (typeof mark['color'] === 'string') point['color'] = mark['color'];
      mark['point'] = point;
    }
    const bandChannel = v === 'y' ? 'x' : v === 'x' ? 'y' : null;
    const bandType = bandChannel ? (enc[bandChannel] as Json | undefined)?.['type'] : undefined;
    const tick = mark['type'] === 'tick';
    // A Gantt tick is as long as a bar of its size is thick.
    const share = tick ? (l.band ?? 0.75) : l.mark === 'bar' ? l.band : undefined;
    if (share !== undefined && bandChannel && (bandType === 'nominal' || bandType === 'ordinal')) {
      // Relative to the bandwidth, which is the band less the scale's inner padding.
      mark[bandChannel === 'x' ? 'width' : 'height'] = { band: Math.min(1, share) / (1 - BAR_BAND_PADDING) };
      const band = enc[bandChannel] as Json;
      if (tick) band['scale'] = { ...(band['scale'] as Json | undefined), paddingInner: BAR_BAND_PADDING };
    } else if (share !== undefined && bandChannel && enc[bandChannel] === undefined && (tick || this.colsShelf.outer.length > 0 || this.rowsShelf.outer.length > 0)) {
      // The mark's share of the cell, which has no padding. Vega-Lite's default reads the whole chart's size, which is 0 in a faceted one.
      mark[bandChannel === 'x' ? 'width' : 'height'] = { band: Math.min(1, share) };
    }
    if (scales.shape) enc['shape'] = this.scaleEncoding(scales.shape, this.shapeScaleOf(l)?.use as FieldUse);
    // Measure Names on a line's Detail does not split it: Tableau draws one path through the members (seen on a
    // rendered view with nothing else on the shelves); the binding is still reported. Nor does the field on its
    // Path when it is on Detail too: Tableau draws one line through the members (209 weeks on one sample). A measure
    // on Detail splits no mark: it is aggregated at the marks' level of detail, so it adds nothing to it.
    const splitting = this.splittingDetail(l);
    const details = splitting.map((u) => ({ field: vlField(u.field.name), type: encodingType(u) }));
    // A polygon is drawn per cell: a header's members on x or y split it, where they would join a line.
    if (l.mark === 'polygon') for (const ch of ['x', 'y']) if (isBand(ch as 'x' | 'y') && !details.some((d) => d.field === (enc[ch] as Json)['field'])) details.push({ field: (enc[ch] as Json)['field'] as string, type: typeOf(ch as 'x' | 'y') as 'nominal' | 'ordinal' });
    if (details.length > 0) enc['detail'] = details.length === 1 ? details[0] : details;
    if (this.derived.has(`__rfm_tooltip_${i}`)) enc['tooltip'] = { field: `__rfm_tooltip_${i}`, type: 'nominal' };
    if (l.mark === 'text') {
      if (this.derived.has(`__rfm_label_${i}`)) enc['text'] = { field: `__rfm_label_${i}`, type: 'nominal' };
      else this.fail(`layer ${i} (text) needs a label`);
    }

    const base = l.opacity ?? 1;
    enc['opacity'] = { condition: { test: SELECT_TEST, value: base }, value: base * DIM_FACTOR };
    if (l.mark !== 'line' && l.mark !== 'area' && l.mark !== 'shape' && l.mark !== 'text') {
      enc['stroke'] = { condition: { test: FOCUS_TEST, value: '#1a1a1a' }, value: l.border ?? null };
      enc['strokeWidth'] = { condition: { test: FOCUS_TEST, value: 2 }, value: l.border === undefined ? 0 : 1 };
    }
    if (l.mark === 'line' || l.mark === 'area' || l.mark === 'polygon') {
      mark['interpolate'] = 'linear';
      // A null measure draws no point. Where the rows say their grain, a null in a line's own rows is a true
      // gap, which Tableau breaks the line at; otherwise the path connects the points on either side of it.
      mark['invalid'] = this.desc.grain && l.mark === 'line' ? 'break-paths-filter-domains' : 'filter';
    }

    const unit = withFilters({ name: this.layerUnitName(i), mark, encoding: enc }, this.unitFilters(l));
    if (pie) unit['transform'] = [...((unit['transform'] as Json[] | undefined) ?? []), ...pie.transforms];
    const units: Json[] = [l.mark === 'text' ? this.labelTextUnit(unit, l, i) : unit];
    if (l.mark !== 'text' && l.labelStyle?.visible !== false && this.derived.has(`__rfm_label_${i}`)) units.push(this.labelUnit(l, i, slot, enc, stack, pie));
    return this.hasTotals() ? [...units, ...units.map(totalUnit)] : units;
  }

  /** The fields on a layer's Detail that split its marks. */
  splittingDetail(l: LayerDescription): FieldUse[] {
    return asArray(l.detail).filter(
      (u) => !isAggregated(u) && !(l.mark === 'line' && (u.field.measureValues?.names === u.field || u.field.name === l.path?.field.name)),
    );
  }

  /** The discrete fields that split a layer's marks into series: on its colour, size and shape, and the detail that splits them. */
  seriesFields(l: LayerDescription): FieldUse[] {
    const discrete = (c: unknown): FieldUse[] => {
      const use = isFieldUse(c) ? c : typeof c === 'object' && c !== null && 'use' in c ? (c as { use: FieldUse }).use : null;
      return use?.kind === 'discrete' ? [use] : [];
    };
    return [...discrete(l.color), ...discrete(l.size), ...discrete(l.shape), ...this.splittingDetail(l)];
  }

  /** A row's rank along `use`: a discrete field's place in its member order, a date's time, a number as it is; null where it has none. */
  rankOf(use: FieldUse): (r: Record<string, unknown>) => number | null {
    const name = use.field.name;
    if (use.kind === 'discrete') {
      const members = orderedMembers(this.dataRows(), name, this.explicitOrder(use.field) ?? undefined);
      const index = new Map(members.map((m, k) => [memberKey(m), k]));
      return (r) => index.get(memberKey(r[name])) ?? null;
    }
    return (r) => {
      const v = r[name];
      return v instanceof Date ? v.getTime() : typeof v === 'number' && Number.isFinite(v) ? v : null;
    };
  }

  private readonly labelKeeps = new Map<string, string | null>();

  /**
   * The derived field saying which of a layer's marks in `slot` carry a label under {@link LayerDescription.labelMarks};
   * null where every mark does. A mark with no value on the slot's measure carries none; the rows of totals form
   * lines and scopes of their own.
   */
  labelKeep(l: LayerDescription, i: number, slot: Slot): string | null {
    const marks = l.labelMarks;
    if (marks === undefined || l.mark === 'text') return null;
    const value = slot.value === 'y' ? slot.y : slot.value === 'x' ? slot.x : null;
    const cacheKey = `${i}:${value?.field.name ?? ''}`;
    const known = this.labelKeeps.get(cacheKey);
    if (known !== undefined) return known;
    const shelves = [this.rowsShelf, this.colsShelf];
    const pane = shelves.flatMap((s) => [...s.outer, ...(s.nested && s.band ? [s.band] : [])]);
    let scope: FieldUse[];
    let rank: (r: Record<string, unknown>, k: number) => number | null;
    let low: boolean;
    let high: boolean;
    if (marks.mode === 'lineEnds') {
      // Along a line: its path, else the position that is not the measure, else a nested band, which is a facet level.
      const across = slot.value === 'x' ? this.rowsShelf : this.colsShelf;
      const along = l.path ?? (slot.value === 'x' ? slot.y : slot.value === 'y' ? slot.x : null) ?? (across.nested ? across.band : null);
      scope = [...pane, ...this.seriesFields(l)].filter((u) => u.field.name !== along?.field.name);
      const order = along ? this.rankOf(along) : null;
      rank = order ? (r) => order(r) : (_r, k) => k;
      [low, high] = [marks.first !== false, marks.last !== false];
    } else {
      const field = marks.field ?? value ?? this.labelMeasure(l);
      if (field === null) {
        this.warnings.push(`layer ${i}: labels on the range of a measure on no axis are drawn on every mark`);
        this.labelKeeps.set(cacheKey, null);
        return null;
      }
      const bands = shelves.flatMap((s) => (s.band && !s.nested ? [s.band] : []));
      scope = marks.scope === 'table' ? [] : marks.scope === 'cell' ? [...pane, ...bands] : pane;
      const order = this.rankOf(field);
      rank = (r) => order(r);
      [low, high] = [marks.min !== false, marks.max !== false];
    }
    const groups = new Map<string, { row: Record<string, unknown>; at: number }[]>();
    for (const r of this.drawnBy(l, this.rows)) {
      if (r[PLACEHOLDER_FIELD] === true) continue;
      if (value && (r[value.field.name] === null || r[value.field.name] === undefined)) continue;
      const group = JSON.stringify([isTotalRow(r), ...scope.map((u) => memberKey(r[u.field.name]))]);
      const rows = groups.get(group) ?? [];
      const at = rank(r, rows.length);
      if (at === null) continue;
      rows.push({ row: r, at });
      groups.set(group, rows);
    }
    const kept = new Set<Record<string, unknown>>();
    for (const rows of groups.values()) {
      const min = rows.reduce((m, e) => Math.min(m, e.at), Infinity);
      const max = rows.reduce((m, e) => Math.max(m, e.at), -Infinity);
      for (const e of rows) if ((low && e.at === min) || (high && e.at === max)) kept.add(e.row);
    }
    const name = this.derive(`__rfm_label_keep_${this.labelKeeps.size}`, (r) => kept.has(r));
    this.labelKeeps.set(cacheKey, name);
    return name;
  }

  /** The first measure on a layer's Label, which Tableau ranges labels by where no measure is on an axis. */
  labelMeasure(l: LayerDescription): FieldUse | null {
    if (l.label === undefined || isTemplate(l.label)) return null;
    return asArray(l.label).find((u) => u.kind === 'continuous') ?? null;
  }

  applyLabelStyle(mark: Json, l: LayerDescription): void {
    mark['fontSize'] = l.labelStyle?.fontSize === undefined ? 11 : l.labelStyle.fontSize * PT_TO_PX;
    mark['color'] = l.labelStyle?.color ?? (l.mark === 'text' ? DEFAULT_TEXT_COLOR : DEFAULT_LABEL_COLOR);
    if (l.labelStyle?.fontFamily !== undefined) mark['font'] = fontStack(l.labelStyle.fontFamily);
    if (l.labelStyle?.fontWeight) mark['fontWeight'] = l.labelStyle.fontWeight;
  }

  /** The radius of a pie whose diameter is `share` of the cell's shorter side. */
  pieRadius(share: number): number | Json {
    if (this.cell) return (share * Math.min(this.cell.width, this.cell.height)) / 2;
    return { expr: `min(width, height) * ${share / 2}` };
  }

  /** A field of ones: each mark's equal share of a pie with no angle. */
  pieOne(): string {
    return this.derived.has('__rfm_one') ? '__rfm_one' : this.derive('__rfm_one', () => 1);
  }

  /**
   * A pie drawn in each cell of a header's members, as Tableau draws it: one whole pie per cell, its
   * wedges stacked over that cell's marks alone (Vega-Lite's own stack of an angle would run on
   * across the cells), and its diameter a share of the band ({@link circleAcross}). With a continuous
   * size and no angle, the size gives the wedges' angles as well; with a continuous size, the cell's
   * total of it gives the pie's area, the largest pie `band` across. Null for a pie in a single pane,
   * or one with no band to be sized by, which keeps Vega-Lite's stack.
   */
  placedPie(l: LayerDescription, i: number, enc: Json, size: ResolvedScale | undefined, order: Json | null): PlacedPie | null {
    if (this.rowsShelf.band === null && this.colsShelf.band === null) return null;
    const sized = size?.kind === 'continuous' ? (this.sizeScaleOf(l)?.use ?? null) : null;
    const across = this.circleAcross(typeof l.size === 'number' ? l.size : (l.band ?? DEFAULT_PIE_SHARE));
    if (across === null) return null;
    const half: number | Json = typeof across === 'number' ? across / 2 : { expr: `${across} / 2` };
    const angle = l.angle?.field.name ?? sized?.field.name ?? null;
    const value = angle === null ? this.pieOne() : vlField(angle);
    const groupby = (['x', 'y'] as const).flatMap((ch) => {
      const field = (enc[ch] as Json | undefined)?.['field'];
      return typeof field === 'string' ? [field] : [];
    });
    const start = `__rfm_pie_start_${i}`;
    const end = `__rfm_pie_end_${i}`;
    const transforms: Json[] = [];
    // A mark with no angle has no wedge; Vega-Lite's own stack leaves it out too.
    if (angle !== null) transforms.push({ filter: `isValid(datum[${JSON.stringify(angle)}]) && isFinite(+datum[${JSON.stringify(angle)}])` });
    const sort = order ? [{ field: order['field'], order: 'ascending' }] : [];
    transforms.push({ stack: value, groupby, sort, offset: 'normalize', as: [start, end] });
    if (!sized) return { start, end, transforms, outerRadius: half };
    const total = `__rfm_pie_total_${i}`;
    transforms.push({ joinaggregate: [{ op: 'sum', field: vlField(sized.field.name), as: total }], groupby });
    // Tableau sizes a pie by area, from nothing at a total of zero.
    const radius = { field: total, type: 'quantitative', scale: { type: 'sqrt', zero: true, range: [0, half] }, legend: null };
    return { start, end, transforms, radius };
  }

  /** Mark labels as a text layer over the marks: centred in stacked segments, at the end of bars, above points or at the author's side of them. */
  labelUnit(l: LayerDescription, i: number, slot: Slot, markEnc: Json, stack: StackMode, pie: PlacedPie | null): Json {
    const mark: Json = { type: 'text', lineBreak: '\n' };
    this.applyLabelStyle(mark, l);
    const enc: Json = {};
    for (const ch of ['x', 'y', 'x2', 'y2', 'theta', 'order', 'detail']) if (markEnc[ch] !== undefined) enc[ch] = markEnc[ch];
    // Tableau draws a label opaque whatever the mark's opacity, even 0; only the selection dims it.
    enc['opacity'] = { condition: { test: SELECT_TEST, value: 1 }, value: DIM_FACTOR };
    if (markEnc['color'] && l.mark === 'pie') enc['detail'] = { field: (markEnc['color'] as Json)['field'], type: 'nominal' };
    else if (markEnc['color']) enc['detail'] = [...asArray(enc['detail'] as Json | Json[] | undefined), { field: (markEnc['color'] as Json)['field'], type: 'nominal' }];
    enc['text'] = { field: `__rfm_label_${i}`, type: 'nominal' };
    const v = slot.value;
    // Labels sit inside a segment only when the bar or area is actually split into stacked segments.
    const splits = [l.color, l.size, l.shape].some((c) => (isFieldUse(c) ? c.kind === 'discrete' : typeof c === 'object' && 'use' in c && c.use.kind === 'discrete')) || asArray(l.detail).some((u) => !isAggregated(u));
    const stacked = stack !== 'off' && splits && (l.mark === 'bar' || l.mark === 'area');
    const pieLabel: Json[] = [];
    const filters = this.unitFilters(l);
    if (l.mark === 'pie' && pie) {
      // At the middle of its wedge, 72% of the way out: of the largest pie where the pies are sized.
      const center = `__rfm_pie_center_${i}`;
      pieLabel.push(...pie.transforms, { calculate: `(datum.${pie.start} + datum.${pie.end}) / 2`, as: center });
      enc['theta'] = { field: center, type: 'quantitative', stack: null, scale: { domain: [0, 1] } };
      const outer = pie.outerRadius ?? ((pie.radius?.['scale'] as Json)['range'] as (number | Json)[])[1];
      mark['radius'] = typeof outer === 'number' ? outer * PIE_LABEL_RADIUS : { expr: `(${String((outer as Json)['expr'])}) * ${PIE_LABEL_RADIUS}` };
    } else if (l.mark === 'pie') {
      mark['radius'] = { expr: `min(width, height) / 2 * ${PIE_LABEL_RADIUS}` };
    } else if (l.mark === 'tile') {
      delete enc['x2'];
      delete enc['y2'];
      // One line, cut at the tile's edge, and left out of a tile with no room for a letter.
      delete mark['lineBreak'];
      const span = (r: Record<string, unknown>, ch: string, side: number): number => (Number(r[`__rfm_tile_${ch}2_${i}`]) - Number(r[`__rfm_tile_${ch}_${i}`])) * side - 8;
      const room = this.derive(`__rfm_tile_room_${i}`, (r) => {
        const across = span(r, 'x', this.options.width);
        return Math.min(across, span(r, 'y', this.options.height)) < (mark['fontSize'] as number) ? null : across;
      });
      filters.push(`isValid(datum.${room})`);
      Object.assign(mark, { align: 'left', baseline: 'top', dx: 4, dy: 4, limit: { expr: `datum.${room}` } });
    } else if (l.mark === 'gantt') {
      delete enc[`${v ?? 'x'}2`];
      Object.assign(mark, v === 'y' ? { baseline: 'bottom', dy: -3 } : { align: 'left', baseline: 'middle', dx: 3 });
    } else if (stacked) {
      Object.assign(mark, { align: 'center', baseline: 'middle' });
    } else if (l.mark === 'bar') {
      if (v && enc[v]) enc[v] = { ...(enc[v] as Json), stack: null };
      Object.assign(mark, v === 'x' ? { align: 'left', baseline: 'middle', dx: 3 } : { align: 'center', baseline: 'bottom', dy: -3 });
    } else if (v === 'x') {
      Object.assign(mark, { align: 'left', baseline: 'middle', dx: 6 });
    } else if (v === 'y') {
      Object.assign(mark, { align: 'center', baseline: 'bottom', dy: -6 });
    } else {
      Object.assign(mark, { align: 'center', baseline: 'middle' });
    }
    const labelled = withFilters({ name: `${this.layerUnitName(i)}_label`, mark, encoding: stripAxes(enc) }, filters);
    if (pieLabel.length > 0) labelled['transform'] = [...((labelled['transform'] as Json[] | undefined) ?? []), ...pieLabel];
    const unit = this.labelTextUnit(labelled, l, i);
    const keep = this.labelKeep(l, i, slot);
    if (keep === null) return unit;
    // The marks left unlabelled write no text rather than being filtered out, which would move the labels of a stack.
    const labelEnc = unit['encoding'] as Json;
    labelEnc['text'] = { condition: { test: `datum[${JSON.stringify(keep)}] === true`, ...(labelEnc['text'] as Json) }, value: '' };
    return unit;
  }

  labelTextUnit(unit: Json, l: LayerDescription, i: number): Json {
    const label = l.labelText ?? this.templateOf(l.label, false);
    const style = label ? labelTemplateStyle(label, l.labelStyle?.fontWeight === 'bold') : undefined;
    if (style === 'mixed') return this.runLabelUnit(this.placeLabel(unit, l, i), l, i);
    if (style === undefined) return this.placeLabel(unit, l, i);
    const mark = unit['mark'] as Json;
    const enc = unit['encoding'] as Json;
    if (style.fontFamily !== undefined) mark['font'] = fontStack(style.fontFamily);
    if (style.bold !== undefined) mark['fontWeight'] = style.bold ? 'bold' : 'normal';
    if (style.italic !== undefined) mark['fontStyle'] = style.italic ? 'italic' : 'normal';
    for (const [property, channel, value] of [
      ['fontSize', 'size', style.fontSize === undefined ? undefined : style.fontSize * PT_TO_PX],
      ['color', 'color', style.color],
    ] as const) {
      if (value === undefined) continue;
      mark[property] = value;
      if (enc[channel]) enc[channel] = { ...(enc[channel] as Json), condition: { test: 'true', value } };
    }
    return this.placeLabel(unit, l, i);
  }

  /** A point's label at the side the author chose; one beside its mark is moved inside its pane, from the left edge where it is wider. */
  placeLabel(unit: Json, l: LayerDescription, i: number): Json {
    const side = pointLabelSide(l);
    if (side === undefined || this.isEmpty()) return unit;
    const mark = unit['mark'] as Json;
    delete mark['dx'];
    delete mark['dy'];
    Object.assign(mark, { align: side === 'center' ? 'center' : 'left', baseline: 'middle' });
    if (side === 'center') return unit;
    const width = `__rfm_label_width_${i}`;
    if (!this.derived.has(width)) {
      const base: LabelRunStyle = {
        fontSize: mark['fontSize'] as number,
        fontWeight: mark['fontWeight'] === 'bold' ? 'bold' : 'normal',
        fontStyle: mark['fontStyle'] === 'italic' ? 'italic' : 'normal',
        font: (mark['font'] as string | undefined) ?? fontStack(null),
        fill: '',
      };
      this.derive(width, (r) => labelBlockWidth(r[`__rfm_label_${i}`], base));
    }
    const gap = Math.sqrt(drawnPointArea(l)) / 2 + 6;
    const start = side === 'right' ? `${gap}` : `-${gap} - datum.${width}`;
    const pane = this.cell ? String(this.cell.width) : 'width';
    const at = (unit['encoding'] as Json)['x'] === undefined ? `(${pane} / 2)` : MARK_X;
    mark['dx'] = { expr: `(${at} < 0 || ${at} > ${pane} ? ${start} : max(2 - ${at}, min(${start}, ${pane} - 2 - datum.${width} - ${at})))` };
    return unit;
  }

  private readonly runLayouts = new Map<string, { constant: Partial<LabelRunStyle>; slots: number }>();

  runLabelUnit(unit: Json, l: LayerDescription, i: number): Json {
    const mark = unit['mark'] as Json;
    const enc = unit['encoding'] as Json;
    const labelField = `__rfm_label_${i}`;
    const runLabelField = `__rfm_run_label_${i}`;
    if (!this.derived.has(runLabelField)) {
      // Recover the whole label from the filled lines rather than filling it again.
      this.derive(runLabelField, (r) => (r[labelField] as TemplateLine[]).map((line) => line.runs.map((run) => run.text).join('')).join('\n'));
    }
    const align = mark['align'] === 'left' || mark['align'] === 'right' ? mark['align'] : 'center';
    const baseline = mark['baseline'] === 'top' || mark['baseline'] === 'bottom' ? mark['baseline'] : 'middle';
    const layoutField = `__rfm_run_layout_${i}_${align}_${baseline}`;
    const stack = labelStackTransforms(enc, labelField, l.mark !== 'text');
    const sortField = `${labelField}_sort`;
    const sort = stack[0]?.['sort'] as { field: string }[] | undefined;
    if (sort?.some((s) => s.field === sortField) && !this.derived.has(sortField)) {
      this.derive(sortField, (r) => r[runLabelField]);
    }
    const transform = [...((unit['transform'] as Json[] | undefined) ?? []), ...stack];
    let cached = this.runLayouts.get(layoutField);
    if (!cached) {
      const scales = this.resolved.get(i);
      const sizeScale = enc['size'] ? scales?.size : undefined;
      const colorScale = enc['color'] ? scales?.color : undefined;
      const invalid = sizeScale?.kind === 'continuous' || colorScale?.kind === 'continuous' ? this.invalidOutputs() : null;
      const size = labelScaleValue(sizeScale, mark['fontSize'] as number, invalid, 'size');
      const color = labelScaleValue(colorScale, mark['color'] as string, invalid, 'color');
      const font = (mark['font'] as string | undefined) ?? fontStack(null);
      const fontWeight = mark['fontWeight'] === 'bold' ? 'bold' : 'normal';
      const grain = this.desc.grain;
      const layout = this.rows.map((row) => row[PLACEHOLDER_FIELD] === true || (grain && row[grain.name] !== l.grain)
        ? []
        : layoutLabelRuns(row[labelField] as TemplateLine[], {
            fontSize: size(row), fontWeight, fontStyle: 'normal', font, fill: color(row),
          }, align, baseline, pointLabelSide(l) !== undefined));
      const first = layout.find((runs) => runs.some((r) => r.text !== ''))?.find((r) => r.text !== '')?.style;
      const constant: Partial<LabelRunStyle> = {};
      for (const property of LABEL_STYLE_PROPERTIES) {
        const value = first?.[property];
        if (value !== undefined && layout.every((runs) => runs.every((r) => r.text === '' || r.style[property] === value))) {
          Object.assign(constant, { [property]: value });
          for (const runs of layout) for (const run of runs) delete run.style[property];
        }
      }
      this.derive(layoutField, (_row, index) => layout[index]);
      cached = { constant, slots: layout.reduce((max, runs) => Math.max(max, runs.length), 0) };
      this.runLayouts.set(layoutField, cached);
    }
    delete mark['lineBreak'];
    delete mark['color'];
    delete enc['color'];
    delete enc['size'];
    // Fold rather than flatten: Vega-Lite can clone the fold into the dataflow for shared facet scales.
    if (cached.slots > 0) {
      transform.push(
        { fold: Array.from({ length: cached.slots }, (_, k) => `${layoutField}[${k}]`), as: ['__rfm_run_key', '__rfm_run_item'] },
        { filter: 'isValid(datum.__rfm_run_item)' },
      );
    } else transform.push({ filter: 'false' });
    for (const [property, as] of [
      ['index', '__rfm_run'],
      ['line', '__rfm_run_line'],
      ['text', '__rfm_run_text'],
      ['dx', '__rfm_run_dx'],
      ['dy', '__rfm_run_dy'],
    ] as const) {
      transform.push({ calculate: `datum.__rfm_run_item.${property}`, as });
    }
    transform.push({ calculate: `datum.${runLabelField}`, as: '__rfm_run_label' });
    for (const property of LABEL_STYLE_PROPERTIES) {
      const value = cached.constant[property];
      if (value !== undefined) mark[property] = value;
      else {
        const field = `__rfm_run_${property}`;
        transform.push({ calculate: `datum.__rfm_run_item.style.${property}`, as: field });
        mark[property] = { expr: `datum.${field}` };
      }
    }
    Object.assign(mark, {
      align: 'left',
      baseline: 'alphabetic',
      dx: { expr: `${typeof mark['dx'] === 'object' ? String((mark['dx'] as Json)['expr']) : Number(mark['dx'] ?? 0)} + datum.__rfm_run_dx` },
      dy: { expr: `${Number(mark['dy'] ?? 0)} + datum.__rfm_run_dy` },
    });
    enc['text'] = { field: '__rfm_run_text', type: 'nominal' };
    return { ...unit, transform };
  }

  scaleEncoding(r: ResolvedScale, use: FieldUse): Json {
    // Vega-Lite warns of a size by an unsorted nominal field; the scale's domain already holds the members' order.
    const sort = r.kind === 'discrete' && r.channel === 'size' ? { sort: [...r.vegaLite.domain] } : {};
    return { field: vlField(r.field), type: encodingType(use), ...sort, scale: { ...r.vegaLite }, legend: null };
  }

  /**
   * A unique name for a unit drawing layer `i`: `rfm_layer_<i>_<n>`. Vega names its marks `<name>_marks`, which
   * lets the probe's readers attribute drawn items to layers; a lone unit's name also prefixes its scales, hence `n`.
   */
  layerUnitName(i: number): string {
    return `${LAYER_MARK}${i}_${this.unitNames++}`;
  }

  hasPlaceholders(): boolean {
    return this.rows.some((r) => r[PLACEHOLDER_FIELD] === true);
  }

  /** Whether the chart has no rows of data (placeholder rows for empty headers do not count). */
  isEmpty(): boolean {
    return this.rows.every((r) => r[PLACEHOLDER_FIELD] === true);
  }

  // ---- reference lines, bands, zero lines -------------------------------------------------------

  /** The channel and field use of `field` in this slot, if it is one of the slot's continuous positions. */
  slotChannel(slot: Slot, f: Field): 'x' | 'y' | null {
    if (slot.x?.kind === 'continuous' && slot.x.field.name === f.name) return 'x';
    if (slot.y?.kind === 'continuous' && slot.y.field.name === f.name) return 'y';
    return null;
  }

  /**
   * The channel a reference on `f`'s axis is drawn along in this slot. A reference is drawn once per pane: the secondary
   * side of a dual axis draws only one on its own measure's axis, the primary one on the axis both sides share or on a
   * field both sides show.
   */
  referenceChannel(slot: Slot, f: Field): 'x' | 'y' | null {
    const ch = this.slotChannel(slot, f);
    if (ch === null || !slot.secondary) return ch;
    const own = [...this.rowsShelf.continuous, ...this.colsShelf.continuous].some((item) => isDual(item) && item.secondary.field.name === f.name && item.primary.field.name !== f.name);
    return own ? ch : null;
  }

  lineUnits(slot: Slot, showX: boolean, showY: boolean): Json[] {
    const units: Json[] = [];
    const enc = this.positions(slot, showX, showY);
    for (const a of this.desc.axes ?? []) {
      const ch = a.zeroLine ? this.slotChannel(slot, fieldOf(a.field)) : null;
      const style = typeof a.zeroLine === 'object' ? a.zeroLine : {};
      if (ch) units.push({ mark: { type: 'rule', color: style.color ?? '#8c8c8c', strokeWidth: 1, ...dash(style.pattern) }, encoding: { [ch]: { ...(enc[ch] as Json), field: undefined, datum: 0 } } });
    }
    (this.desc.referenceLines ?? []).forEach((ref, k) => {
      const ch = this.referenceChannel(slot, fieldOf(ref.axis));
      if (!ch) return;
      const other = ch === 'x' ? 'y' : 'x';
      const mark = `${REFERENCE_MARK}line_${k}`;
      const name = `${mark}_${this.unitNames++}`;
      const cellEnc = (ref.scope ?? 'pane') === 'cell' ? this.cellEncoding(slot, other, enc) : null;
      const transform = this.referenceTransform(mark, [ref.value], ref.scope ?? 'pane', cellEnc);
      const value = referenceValueField(mark, 0);
      const encoding: Json = { [ch]: { ...(enc[ch] as Json), field: value } };
      if (cellEnc) {
        encoding[other] = { ...cellEnc.enc, bandPosition: 0 };
        encoding[`${other}2`] = { field: cellEnc.field, bandPosition: 1 };
      }
      const stroke = resolveStroke(ref);
      units.push(stripAxesUnit({ name, transform, mark: { type: 'rule', ...strokeMark(stroke) }, encoding }));
      if (ref.label !== undefined) {
        const axis = fieldOf(ref.axis);
        const fmt = ref.format ?? axis.format ?? defaultFormat(axis.type);
        const [pre, post] = splitValue(ref.label);
        const textMark: Json = { type: 'text', fontSize: 10, color: stroke.color };
        Object.assign(textMark, ch === 'y' ? { align: 'right', baseline: 'bottom', dy: -2, x: { expr: 'width' } } : { align: 'left', baseline: 'top', dx: 2, y: 0 });
        const textEnc: Json = { [ch]: encoding[ch] };
        const t = [...transform];
        if (typeof ref.value === 'number' || ref.value instanceof Date) {
          textEnc['text'] = { value: ref.label.replaceAll('{value}', fmt.format(ref.value)) };
        } else {
          t.push({ calculate: `${JSON.stringify(pre)} + ${FORMAT_TYPE}(datum.${value}, ${JSON.stringify(fmt.id)}) + ${JSON.stringify(post)}`, as: `__${mark}_label` });
          textEnc['text'] = { field: `__${mark}_label`, type: 'nominal' };
        }
        if (cellEnc) {
          textEnc[other] = { ...cellEnc.enc, bandPosition: 1 };
          delete textMark[other];
        }
        units.push(stripAxesUnit({ name: `${name}_label`, transform: t, mark: textMark, encoding: textEnc }));
      }
    });
    return units;
  }

  /** Reference bands: the fill, and lines at `from` and at `to` when the band has edges. Drawn beneath the layers. */
  bandUnits(slot: Slot, showX: boolean, showY: boolean): Json[] {
    const units: Json[] = [];
    const enc = this.positions(slot, showX, showY);
    (this.desc.referenceBands ?? []).forEach((band, k) => {
      const ch = this.referenceChannel(slot, fieldOf(band.axis));
      if (!ch) return;
      const other = ch === 'x' ? 'y' : 'x';
      const mark = `${REFERENCE_MARK}band_${k}`;
      const name = `${mark}_${this.unitNames++}`;
      const cellEnc = (band.scope ?? 'pane') === 'cell' ? this.cellEncoding(slot, other, enc) : null;
      const transform = this.referenceTransform(mark, [band.from, band.to], band.scope ?? 'pane', cellEnc);
      const across: Json = cellEnc ? { [other]: { ...cellEnc.enc, bandPosition: 0 }, [`${other}2`]: { field: cellEnc.field, bandPosition: 1 } } : {};
      const at = (i: number): Json => ({ ...(enc[ch] as Json), field: referenceValueField(mark, i) });
      const fill = resolveFill(band);
      units.push(
        stripAxesUnit({
          name,
          transform,
          mark: { type: 'rect', color: fill.color, opacity: fill.opacity },
          encoding: { [ch]: at(0), [`${ch}2`]: { field: referenceValueField(mark, 1) }, ...across },
        }),
      );
      if (band.edges) {
        const mark = { type: 'rule', ...strokeMark(resolveStroke(band.edges)) };
        units.push(stripAxesUnit({ name: `${name}_from`, transform, mark, encoding: { [ch]: at(0), ...across } }));
        units.push(stripAxesUnit({ name: `${name}_to`, transform, mark, encoding: { [ch]: at(1), ...across } }));
      }
    });
    return units;
  }

  /** The lines of the shelves' dividers along a pane's edges (in a facet, a cell's), beneath its marks. */
  dividerUnits(pane: PaneInfo): Json[] {
    const units: Json[] = [];
    for (const [shelf, cells] of this.dividerCells) {
      const ch = shelf === 'rows' ? 'y' : 'x';
      // Between divided axes the line lies in the pixel between two panes, and on the table's edges outside them, as
      // Tableau draws it; elsewhere half a pixel inwards, so that a 1-pixel line on the pane's edge lies on one row of
      // pixels, not across two.
      const index = shelf === 'rows' ? pane.row : pane.column;
      const last = (shelf === 'rows' ? this.rowsShelf : this.colsShelf).continuous.length - 1;
      const inset = cells.axes ? -0.5 : 0.5;
      const rule = (side: 'start' | 'end'): Json => {
        const mark = { type: 'rule', color: cells.color, strokeWidth: 1, ...dash(cells.pattern), [`${ch}Offset`]: side === 'start' ? inset : -inset };
        const encoding = { [ch]: { value: side === 'start' ? 0 : shelf === 'rows' ? 'height' : 'width' } };
        // One line per cell, not one per row.
        if (!cells.field) return { name: `rfm_divider_${shelf}_${side}_${this.unitNames++}`, transform: [{ aggregate: [{ op: 'count', as: '__rfm_n' }] }], mark, encoding };
        const flag = `${DIVIDER_FIELD}cell`;
        const test = side === 'start' ? `datum.${flag} % 2 === 1` : `datum.${flag} >= 2`;
        return { name: `rfm_divider_${shelf}_${side}_${this.unitNames++}`, transform: [{ aggregate: [{ op: 'max', field: cells.field, as: flag }] }, { filter: test }], mark, encoding };
      };
      if (cells.axes ? index > 0 || cells.start : cells.start) units.push(rule('start'));
      if (cells.end && (!cells.axes || index === last)) units.push(rule('end'));
    }
    return units;
  }

  /**
   * The transform giving the units of reference `mark` one row per table, pane or cell, with its values as
   * `referenceValueField(mark, i)`. Inside a facet every aggregate is per facet cell, which is the pane (or, under a
   * nested band, the cell; a value per pane is then computed before the split); grouping by the
   * pane's header fields as well changes nothing there but lets the probe tell the panes apart. A computed
   * value ignores the rows that only give empty headers their pane; a constant is drawn in those panes too.
   */
  referenceTransform(mark: string, values: readonly ReferenceValue[], scope: ReferenceScope, cell: { groupby: string[] } | null): Json[] {
    const ops: Json[] = [];
    const constants: Json[] = [];
    // A nested band's facet cell is a combination of the pane's members and the band's, not the pane.
    const before = scope === 'table' ? this.tableField.bind(this) : scope === 'pane' && (this.rowsShelf.nested || this.colsShelf.nested) ? this.paneField.bind(this) : null;
    values.forEach((v, i) => {
      const as = referenceValueField(mark, i);
      if (typeof v === 'number' || v instanceof Date) constants.push({ calculate: String(vlTime(v)), as });
      else if (isComputation(v)) ops.push(before ? { op: 'min', field: before(v.aggregate, v.of), as } : { op: VEGA_OPS[v.aggregate], field: vlField(v.of.field.name), as });
      else ops.push({ op: 'min', field: before ? before('minimum', v) : vlField(v.field.name), as });
    });
    const outer = [...this.rowsShelf.outer, ...this.colsShelf.outer].map((u) => vlField(u.field.name));
    const groupby = unique([...outer, ...(cell?.groupby ?? [])]);
    // Neither the rows that only give empty headers their pane nor a total's rows: Tableau draws no
    // reference in a total's cells.
    const keep = [...(ops.length > 0 && this.hasPlaceholders() ? [`datum.${PLACEHOLDER_FIELD} !== true`] : []), ...(this.hasTotals() ? [NOT_TOTAL] : [])];
    const filter = keep.map((f) => ({ filter: f }));
    return [...filter, { aggregate: ops.length > 0 ? ops : [{ op: 'count', as: '__rfm_n' }], groupby }, ...constants];
  }

  /**
   * A derived field holding `aggregate` of `use` over all rows, for a value across the table: inside a
   * facet every aggregate is per cell, so the table's value is computed before the data is split.
   */
  tableField(aggregate: ReferenceAggregate, use: FieldUse): string {
    const key = `${aggregate}:${use.field.name}`;
    const known = this.tableFields.get(key);
    if (known) return known;
    const value = aggregateRows(
      this.dataRows(),
      aggregate,
      use.field.name,
    );
    const name = this.derive(`__rfm_table_${this.tableFields.size}`, () => value);
    this.tableFields.set(key, name);
    return name;
  }

  /**
   * A derived field holding `aggregate` of `use` over the rows of each row's pane (its members of the shelves'
   * outer fields), for a value per pane where a nested band makes each facet cell a combination within a pane.
   * Over every row of the table where the rows are a window of it, as the pane's value does not depend on the window.
   */
  paneField(aggregate: ReferenceAggregate, use: FieldUse): string {
    const key = `pane:${aggregate}:${use.field.name}`;
    const known = this.tableFields.get(key);
    if (known) return known;
    const outer = [...this.rowsShelf.outer, ...this.colsShelf.outer].map((u) => u.field.name);
    const paneOf = (r: Row): string => JSON.stringify(outer.map((n) => memberKey(r[n])));
    const groups = new Map<string, Row[]>();
    for (const r of this.windowedFrom ? this.fold(this.windowedFrom) : this.dataRows()) {
      if (r[PLACEHOLDER_FIELD] === true) continue;
      const pane = paneOf(r);
      const rows = groups.get(pane);
      if (rows) rows.push(r);
      else groups.set(pane, [r]);
    }
    const values = new Map([...groups].map(([pane, rows]) => [pane, aggregateRows(rows, aggregate, use.field.name)]));
    const name = this.derive(`__rfm_pane_${this.tableFields.size}`, (r) => values.get(paneOf(r)) ?? null);
    this.tableFields.set(key, name);
    return name;
  }

  /**
   * What the references on `field`'s axis draw, over every table, pane and cell, as numbers: Tableau's
   * automatic axis range includes reference lines, so a domain computed in advance must too.
   */
  referenceExtent(field: Field, other: FieldUse | null): number[] {
    const real = this.dataRows();
    const outer = [...this.rowsShelf.outer, ...this.colsShelf.outer].map((u) => u.field.name);
    // A nested band's members are facet cells, so a value per cell is one per combination.
    const nested = [this.rowsShelf, this.colsShelf].flatMap((s) => (s.nested && s.band ? [s.band.field.name] : []));
    const refs = [
      ...(this.desc.referenceLines ?? []).map((r) => ({ axis: r.axis, scope: r.scope ?? 'pane', values: [r.value] })),
      ...(this.desc.referenceBands ?? []).map((b) => ({ axis: b.axis, scope: b.scope ?? 'pane', values: [b.from, b.to] })),
    ];
    const out: number[] = [];
    for (const ref of refs) {
      if (fieldOf(ref.axis).name !== field.name) continue;
      const cell = other?.kind === 'discrete' ? [...outer, other.field.name] : other ? outer : [...outer, ...nested];
      const keys = ref.scope === 'table' ? [] : ref.scope === 'pane' ? outer : cell;
      const groups = new Map<string, Row[]>();
      for (const r of real) {
        const key = JSON.stringify(keys.map((n) => domainValue(r[n] as Member)));
        groups.set(key, [...(groups.get(key) ?? []), r]);
      }
      for (const v of ref.values) {
        if (typeof v === 'number' || v instanceof Date) {
          out.push(vlTime(v));
          continue;
        }
        const [aggregate, name] = isComputation(v) ? [v.aggregate, v.of.field.name] : (['minimum', v.field.name] as const);
        for (const rows of groups.values()) {
          const x = aggregateRows(rows, aggregate, name);
          if (x !== null) out.push(x);
        }
      }
    }
    return out;
  }

  /** The discrete position of `channel` in this slot, as the marks encode it, and the fields a per-cell aggregate must keep. */
  cellEncoding(slot: Slot, channel: 'x' | 'y', positions: Json): { field: string; enc: Json; groupby: string[] } | null {
    const use = channel === 'x' ? slot.x : slot.y;
    if (!use || use.kind !== 'discrete') return null;
    const enc = (positions[channel] as Json | undefined) ?? { field: vlField(use.field.name), type: encodingType(use) };
    const sortField = (enc['sort'] as { field?: string } | null | undefined)?.field;
    return { field: vlField(use.field.name), enc, groupby: [vlField(use.field.name), ...(sortField ? [sortField] : [])] };
  }

  // ---- probe structure and selection --------------------------------------------------------------

  positionBindings(slot: Slot): GrammarBinding[] {
    const out: GrammarBinding[] = [];
    if (slot.x) out.push(binding('x', slot.x));
    if (slot.y) out.push(binding('y', slot.y));
    return out;
  }

  layerBindings(l: LayerDescription): GrammarBinding[] {
    const out: GrammarBinding[] = [];
    // A combination is reported as its fields, as Tableau lists each field on Color.
    const scaled = (channel: string, v: unknown): void => {
      const u = isFieldUse(v) ? v : typeof v === 'object' && v !== null && 'use' in v ? (v as { use: FieldUse }).use : undefined;
      if (!u) return;
      if (u.field.combination) for (const part of u.field.combination) out.push({ channel, field: part.name, kind: 'discrete' });
      else out.push(binding(channel, u));
    };
    scaled('color', l.color);
    if (l.mark === 'gantt' && isFieldUse(l.size)) out.push(binding('size', l.size));
    else scaled('size', l.size);
    scaled('shape', l.shape);
    for (const [channel, v] of [
      ['label', l.label],
      ['tooltip', l.tooltip],
    ] as const) {
      if (isTemplate(v)) {
        for (const p of v.parts) {
          if (!isTemplateValue(p)) continue;
          out.push({ channel, field: p.field.name, kind: p.kind ?? (p.field.role === 'measure' ? 'continuous' : 'discrete') });
        }
      } else for (const u of asArray(v)) out.push(binding(channel, u));
    }
    for (const u of asArray(l.detail)) out.push(binding('detail', u));
    if (l.path) out.push(binding('path', l.path));
    if (l.angle) out.push(binding('angle', l.angle));
    return out;
  }

  /** The label template of layer `i` as the probe reports it: `null` when no label is drawn. */
  labelTemplate(i: number): Template | null {
    const l = this.desc.layers[i];
    if (l === undefined || (l.mark !== 'text' && l.labelStyle?.visible === false)) return null;
    return l.labelText ?? this.templateOf(l.label, false);
  }

  /** The tooltip template of layer `i`: `null` when it has no tooltip. */
  tooltipTemplate(i: number): Template | null {
    const l = this.desc.layers[i];
    return l === undefined ? null : this.formatted(l.tooltipText ?? this.templateOf(l.tooltip, true));
  }

  /**
   * The template with Tableau's automatic format on each measure, and each real number, that has no
   * format of its own. A value of Measure Values whose member has no format is written in the
   * automatic format of all the values of Measure Values in the view, as real numbers.
   */
  formatted(t: Template | null): Template | null {
    if (t === null) return null;
    const parts = t.parts.map((p): TemplatePart => {
      if (!isTemplateValue(p) || p.format) return p;
      const mv = p.field.measureValues;
      if (mv) {
        if (p.field.name !== mv.values.name || p.field.format) return p;
        const format = this.automaticFormat(p.field, false, true);
        return format ? { ...p, field: withFormat(p.field, format) } : p;
      }
      if (p.field.format?.id === AUTOMATIC_PERCENT) {
        const format = this.automaticFormat(p.field, true);
        return format ? { ...p, format } : p;
      }
      if (p.field.format) return p;
      if (p.field.type !== 'number' || (p.field.role !== 'measure' && p.field.real !== true)) return p;
      const format = this.automaticFormat(p.field);
      return format ? { ...p, format } : p;
    });
    return { ...t, parts };
  }

  /** A number's automatic format, read from its values in the view; `percent` for a percent quick table calculation's, `real` for a real number's. */
  automaticFormat(f: Field, percent = false, real = f.real === true): Formatter | undefined {
    const key = percent ? `%${f.name}` : f.name;
    const outerRow = this.desc.rows?.[0];
    // Measure Values has no automatic format per measure yet. Keep the window's format when
    // Measure Names is the outer row header, since that window can contain just one measure.
    const windowFormat = isFieldUse(outerRow) && outerRow.kind === 'discrete'
      && outerRow.field.name === outerRow.field.measureValues?.names.name;
    const formats = (windowFormat ? undefined : this.wholeView?.formats) ?? this.automaticFormats;
    if (!formats.has(key)) {
      const values = (windowFormat ? this.dataRows() : this.wholeDataRows()).map((r) => r[f.name]);
      const numbers = values.filter((v): v is number => typeof v === 'number');
      formats.set(key, percent ? automaticPercentFormat(numbers) : automaticNumberFormat(numbers, real));
    }
    return formats.get(key);
  }

  /** The tooltip text of layer `i` as the probe reports it. */
  tooltipParts(i: number): (string | { field: string })[] | null {
    return this.tooltipTemplate(i)?.parts.map(probePart) ?? null;
  }

  /** The style of each part of the tooltip of layer `i`, as the probe reports it. */
  tooltipStyles(i: number): (ProbeTextStyle | null)[] | null {
    return this.tooltipTemplate(i)?.parts.map(probeStyle) ?? null;
  }

  structure(): ProbeGrammar {
    const shelf = (items: readonly ShelfItem[]): GrammarShelfField[] =>
      items.flatMap((item): GrammarShelfField[] =>
        isDual(item)
          ? [
              { field: item.primary.field.name, kind: item.primary.kind, role: item.primary.field.role, dualAxis: { axis: 'primary' as const, synchronized: item.synchronized } },
              { field: item.secondary.field.name, kind: item.secondary.kind, role: item.secondary.field.role, dualAxis: { axis: 'secondary' as const, synchronized: item.synchronized } },
            ]
          : [{ field: item.field.name, kind: item.kind, role: item.field.role, dualAxis: null }],
      );
    const refValue = (v: ReferenceValue): GrammarReference['values'][number] => {
      if (isComputation(v)) return { field: v.of.field.name, value: null, aggregate: v.aggregate };
      if (isFieldUse(v)) return { field: v.field.name, value: null, aggregate: null };
      return { field: null, value: v instanceof Date ? v.toISOString() : v, aggregate: null };
    };
    let order: ProbeGrammar['order'] | undefined;
    const memberOrder = (): ProbeGrammar['order'] => (order ??= { rows: this.memberOrder(this.rowsShelf, this.colsShelf), columns: this.memberOrder(this.colsShelf, this.rowsShelf) });
    return {
      rows: shelf(this.desc.rows ?? []),
      columns: shelf(this.desc.columns ?? []),
      layers: this.desc.layers.map((l, i) => {
        const label = this.labelTemplate(i);
        return {
          mark: l.mark,
          measure: l.measure?.name ?? null,
          stack: this.stackOf(l),
          encodings: this.layerBindings(l),
          label: label?.parts.map(probePart) ?? null,
          labelStyles: label?.parts.map(probeStyle) ?? null,
          labelBase: probeLabelBase(label, l.labelStyle),
          tooltip: this.tooltipParts(i),
          tooltipStyles: this.tooltipStyles(i),
        };
      }),
      panes: this.gridPanes,
      headers: this.headerLevels,
      // Read only by the probe, and it walks every row, so it is computed when first read.
      get order() {
        return memberOrder();
      },
      references: [
        ...(this.desc.referenceLines ?? []).map((r, k): GrammarReference => ({
          kind: 'line',
          axis: fieldOf(r.axis).name,
          scope: r.scope ?? 'pane',
          values: [refValue(r.value)],
          mark: `${REFERENCE_MARK}line_${k}`,
          stroke: resolveStroke(r),
          fill: null,
        })),
        ...(this.desc.referenceBands ?? []).map((b, k): GrammarReference => ({
          kind: 'band',
          axis: fieldOf(b.axis).name,
          scope: b.scope ?? 'pane',
          values: [refValue(b.from), refValue(b.to)],
          mark: `${REFERENCE_MARK}band_${k}`,
          stroke: b.edges ? resolveStroke(b.edges) : null,
          fill: resolveFill(b),
        })),
      ],
      selectBy: this.selectionModel().fields.slice(),
    };
  }

  selectionModel(): SelectionModel {
    const position: string[] = [];
    for (const s of [this.rowsShelf, this.colsShelf]) if (s.band) position.push(s.band.field.name);
    for (const l of this.desc.layers) if (l.path) position.push(l.path.field.name);
    if (this.desc.selectBy) return { fields: this.desc.selectBy.map((f) => f.name), positionFields: unique(position) };
    const fields: string[] = [];
    const add = (u: FieldUse | undefined): void => {
      if (u?.field.combination) u.field.combination.forEach((f) => add(f.discrete));
      else if (u && u.kind === 'discrete' && u.field.role === 'dimension') fields.push(u.field.name);
    };
    for (const s of [this.rowsShelf, this.colsShelf]) {
      s.outer.forEach(add);
      add(s.band ?? undefined);
    }
    for (const l of this.desc.layers) {
      for (const v of [l.color, l.size, l.shape]) {
        if (isFieldUse(v)) add(v);
        else if (typeof v === 'object' && 'use' in v) add(v.use);
      }
      asArray(l.detail).forEach(add);
    }
    return { fields: unique(fields), positionFields: unique(position) };
  }
}

function labelTemplateStyle(label: Template, baseBold: boolean): TextStyle | 'mixed' | undefined {
  let key: string | undefined;
  let style: TextStyle | undefined;
  for (const part of label.parts) {
    const literal = typeof part === 'string' ? part : isTemplateValue(part) ? null : part.text;
    if (literal !== null && literal.trim() === '') continue;
    style = typeof part === 'string' ? undefined : part.style;
    const next = JSON.stringify([style?.fontFamily, style?.fontSize, style?.color, style?.bold ?? baseBold, style?.italic, style?.underline]);
    if (key !== undefined && key !== next) return 'mixed';
    key = next;
  }
  return style;
}

/** Fill inherits the base weight before renderLines gives unset booleans their default of false. */
function withBaseLabelWeight(label: Template, weight: 'normal' | 'bold' | undefined): Template {
  if (weight !== 'bold') return label;
  return {
    ...label,
    parts: label.parts.map((part) =>
      typeof part === 'string' ? { text: part, style: { bold: true } } : { ...part, style: { ...part.style, bold: part.style?.bold ?? true } },
    ),
  };
}

interface LabelRunStyle {
  fontSize: number;
  fontWeight: 'normal' | 'bold';
  fontStyle: 'normal' | 'italic';
  font: string;
  fill: string;
}

const LABEL_STYLE_PROPERTIES = ['fontSize', 'fontWeight', 'fontStyle', 'font', 'fill'] as const;

interface PositionedLabelRun {
  index: number;
  line: number;
  text: string;
  dx: number;
  dy: number;
  style: Partial<LabelRunStyle>;
}

// Vega exports textMetrics at runtime, but its declarations do not include it.
const { textMetrics } = vega as typeof vega & { textMetrics: { width: (style: LabelRunStyle, text: string) => number } };

function labelSpaceWidth(style: LabelRunStyle, space: string): number {
  // Vega trims a text item's edges. Measure spaces between inked runs without drawing a spacer.
  return space === '' ? 0 : textMetrics.width(style, `|${space}|`) - textMetrics.width(style, '||');
}

function layoutLabelRuns(
  lines: readonly TemplateLine[],
  base: LabelRunStyle,
  align: NonNullable<TemplateLine['align']>,
  baseline: 'top' | 'middle' | 'bottom',
  inBlock = false,
): PositionedLabelRun[] {
  const px = (run: ProbeTextRun): number => (run.fontSize === null ? base.fontSize : run.fontSize * PT_TO_PX);
  const sizes = lines.map((line) => line.runs.reduce<number | undefined>(
    (max, run) => run.text.trim() === '' ? max : Math.max(max ?? 0, px(run)), undefined,
  ) ?? base.fontSize);
  const blockHeight = sizes.reduce((sum, size) => sum + size * 1.2, 0);
  let top = baseline === 'top' ? 0 : baseline === 'bottom' ? -blockHeight : -blockHeight / 2;
  const out: PositionedLabelRun[] = [];
  let block = 0;
  lines.forEach((line, lineIndex) => {
    const size = sizes[lineIndex] ?? base.fontSize;
    const height = size * 1.2;
    // Convert the line box's centre to its alphabetic baseline with Vega's line-box offset.
    const dy = top + height / 2 + 0.29 * size;
    top += height;
    const first = line.runs.findIndex((r) => r.text.trim() !== '');
    if (first < 0) return;
    const last = line.runs.findLastIndex((r) => r.text.trim() !== '');
    const measured = line.runs.map((run, k) => {
      const body = run.text.trim();
      const style: LabelRunStyle = {
        fontSize: px(run),
        fontWeight: run.bold ? 'bold' : 'normal',
        fontStyle: run.italic ? 'italic' : 'normal',
        font: run.fontFamily === null ? base.font : fontStack(run.fontFamily),
        fill: run.color ?? base.fill,
      };
      const before = k > first && k <= last ? labelSpaceWidth(style, run.text.slice(0, run.text.length - run.text.trimStart().length)) : 0;
      const after = body !== '' && k < last ? labelSpaceWidth(style, run.text.slice(run.text.trimEnd().length)) : 0;
      return { run, style, body, before, width: before + textMetrics.width(style, body) + after };
    });
    const width = measured.reduce((sum, r) => sum + r.width, 0);
    block = Math.max(block, width);
    const horizontal = line.align ?? align;
    let dx = horizontal === 'left' ? 0 : horizontal === 'right' ? -width : -width / 2;
    let prefix = '';
    let previous: PositionedLabelRun | undefined;
    for (const { run, style, body, before, width } of measured) {
      if (body !== '') {
        previous = { index: out.length, line: lineIndex, text: prefix + run.text, dx: dx + before, dy, style };
        out.push(previous);
      } else if (previous) previous.text += run.text;
      else prefix += run.text;
      dx += width;
    }
  });
  if (inBlock) {
    // A line's own alignment works inside the block, not around the mark.
    const at = { left: 0, center: 0.5, right: 1 };
    for (const run of out) run.dx += (at[lines[run.line]?.align ?? align] - at[align]) * block;
  }
  // Keep an empty label's row in the positional scale, as the single-item path does.
  return out.length > 0 ? out : [{ index: 0, line: 0, text: '', dx: 0, dy: 0, style: base }];
}

/** The author's side of a circle's or a shape's label; the labels of other marks have their own places. */
function pointLabelSide(l: LayerDescription): LayerDescription['labelSide'] {
  return l.mark === 'circle' || l.mark === 'shape' ? l.labelSide : undefined;
}

/** The width of a label's widest line; an empty label has none. */
function labelBlockWidth(label: unknown, base: LabelRunStyle): number {
  if (typeof label === 'string') return Math.max(...label.split('\n').map((line) => textMetrics.width(base, line.trim())));
  if (!Array.isArray(label)) return 0;
  return Math.max(...layoutLabelRuns(label as TemplateLine[], base, 'left', 'middle', true)
    .map((run) => run.dx + textMetrics.width(run.style as LabelRunStyle, run.text.trim())));
}

function labelScaleValue<T extends string | number>(
  scale: ResolvedScale | undefined,
  base: T,
  invalid: Json | null,
  channel: 'color' | 'size',
): (row: Row) => T {
  if (!scale) return () => base;
  const def = scale.vegaLite;
  const makeScale = vega.scale as (type: string) => () => LabelChannelScale;
  const value = makeScale(String(def['type']))().domain(def['domain']).range(def['range']);
  if ('clamp' in def && def['clamp']) value.clamp(true);
  if (scale.kind === 'discrete') value.unknown(base);
  const missing = ((invalid?.[channel] as { value?: T } | undefined)?.value ?? base);
  return (row) => {
    const raw = row[scale.field] ?? null;
    if (scale.kind === 'continuous' && !(typeof raw === 'number' && Number.isFinite(raw))) return missing;
    const output = value(raw instanceof Date ? raw.getTime() : raw);
    return typeof output === typeof base ? (output as T) : base;
  };
}

interface LabelChannelScale {
  (value: unknown): unknown;
  domain(values: unknown): LabelChannelScale;
  range(values: unknown): LabelChannelScale;
  clamp(enabled: boolean): void;
  unknown(value: string | number): void;
}

/** Stack original rows within the pane before expanding them, so each run reads the old stack position. */
function labelStackTransforms(enc: Json, labelField: string, sharesStack: boolean): Json[] {
  const channel = (['x', 'y', 'theta'] as const).find((c) => {
    const pos = enc[c] as Json | undefined;
    return pos?.['type'] === 'quantitative' && (pos['stack'] === 'zero' || pos['stack'] === 'normalize') && !enc[`${c}2`];
  });
  if (channel === undefined) return [];
  const pos = enc[channel] as Json;
  const field = pos['field'] as string;
  const dimension = (enc[channel === 'x' ? 'y' : channel === 'y' ? 'x' : 'radius'] as Json | undefined)?.['field'];
  const groupby = typeof dimension === 'string' && dimension !== field ? [dimension] : [];
  const order = enc['order'] as Json | Json[] | undefined;
  const explicit = asArray<Json>(order).flatMap((o) => typeof o['field'] === 'string' ? [{ field: o['field'], order: o['sort'] ?? 'ascending' }] : []);
  const defaultOrder = (Array.isArray(order) ? undefined : order?.['sort']) ?? (channel === 'y' ? 'descending' : 'ascending');
  // Match Vega-Lite's order of the field channels before the run layout replaces color, size and text.
  const fields = ['color', 'size', 'shape', 'text', 'detail'].flatMap((key) => key === 'text'
    ? [`${labelField}_sort`]
    : asArray<Json>(enc[key] as Json | Json[] | undefined).map((d) => d['field']));
  const sort = explicit.length > 0 ? explicit : [...new Set(fields)]
    .filter((f): f is string => typeof f === 'string' && !groupby.includes(f))
    .map((field) => ({ field, order: defaultOrder }));
  const lo = `${labelField}_start`;
  const hi = `${labelField}_end`;
  const center = `${labelField}_center`;
  const offset = pos['stack'];
  const transforms: Json[] = [{ stack: field, groupby, sort, offset, as: [lo, hi] }];
  if (channel === 'theta') transforms.push({ calculate: `(datum.${lo} + datum.${hi}) * 0.5`, as: center });
  const original = `datum[${JSON.stringify(field.replace(/\\(.)/g, '$1'))}]`;
  transforms.push({ filter: `isValid(${original}) && isFinite(+${original})` });
  const scale = pos['scale'] as Json | undefined;
  // A standalone label reads only stack ends. A companion mark already supplies starts to its shared scale.
  const automatic = offset === 'normalize'
    ? { domain: [0, 1] }
    : !sharesStack && scale?.['type'] !== 'log' ? { zero: true } : undefined;
  enc[channel] = {
    ...pos,
    field: channel === 'theta' ? center : hi,
    stack: null,
    ...(automatic && scale?.['domain'] === undefined ? { scale: { ...scale, ...automatic } } : {}),
  };
  return transforms;
}

function usesField(item: FieldUse | DualAxis, name: string): boolean {
  return isDual(item) ? item.primary.field.name === name || item.secondary.field.name === name : item.field.name === name;
}

/**
 * The domain of a continuous axis over no data: the axis's fixed ends where it has them, otherwise
 * [0, 1] (one day for dates, [1, 10] for a log axis), extended from whichever end is fixed.
 */
/** Height of a column header band, and the spacing of facet cells. */
const BAND_HEIGHT = 20;
/**
 * The height of a column header's band when the worksheet stores none: 20 px on 11 of 12 untitled single-level
 * column headers in the rendered evidence (public workbooks and the samples) whose field labels are hidden.
 */
const COLUMN_HEADER_BAND = BAND_HEIGHT;
/** A header label's box at its top baseline: the 10 px label and the pixel Vega leaves between it and the cells. */
const HEADER_LABEL_BOX = 11;
/** How far below its box's top a top-baseline label's ink is centred. */
const HEADER_INK_MIDDLE = 4;
const FACET_SPACING = 8;

/**
 * Width of a row header band: the width the worksheet stores, which Tableau draws exactly; otherwise room for
 * its longest label, or its field label, at the header font size, between 80 and 160. On the rendered evidence
 * (374 zones with row headers) a band with no stored width is 80 px unless its labels need more, up to 160.
 */
function rowBandWidth({ level, label, width }: BandLevel): number {
  if (width !== undefined) return width;
  const longest = Math.max(label?.length ?? 0, ...level.members.map((m) => m.label.length));
  return Math.min(160, Math.max(80, Math.ceil(longest * 6.5) + 12));
}

/** A visible header level with its field label and stored row band width. */
interface BandLevel {
  readonly level: GrammarHeaderLevel;
  readonly label: string | null;
  readonly width: number | undefined;
}

/** A facet's visible header levels, each with its field label and stored row band width. */
function visibleLevels(facet: FacetInfo | null): BandLevel[] {
  return (facet?.levels ?? []).map((level, i) => ({ level, label: facet?.labels[i] ?? null, width: facet?.widths[i] })).filter(({ level }) => level.visible);
}

/**
 * The height of the strip above the cells that holds the column field label, or the row field labels where
 * none of the column bands is `above` the cells to hold them.
 */
function fieldLabelStrip(row: FacetInfo | null, above: readonly GrammarHeaderLevel[], colLabel: string | null): number {
  if (colLabel !== null) return BAND_HEIGHT;
  const labelled = visibleLevels(row).some(({ label }) => label !== null);
  return labelled && above.length === 0 ? BAND_HEIGHT : 0;
}

/** A field name as part of a mark's name. */
function markSafe(field: string): string {
  return field.replace(/[^A-Za-z0-9_]/g, '_');
}

/**
 * One header level as a unit: a box and a label per member, placed on a pixel scale. `step` is a cell's size
 * along the shelf; `offset` moves row bands down past the column bands above the cells.
 */
/** The height of the visible column header bands of a nested header, each level at its own height. */
function bandsHeight(levels: readonly GrammarHeaderLevel[]): number {
  return levels.filter((v) => v.visible).reduce((sum, v) => sum + (v.height ?? BAND_HEIGHT), 0);
}

function headerBandUnit(shelf: 'rows' | 'columns', level: GrammarHeaderLevel, width: number, height: number, step: number, offset: number, compact = false): Json {
  const across = shelf === 'columns';
  const length = across ? width : Math.max(1, height - offset);
  const values = level.members.map((m) => {
    const from = m.start * step;
    const to = (m.end + 1) * step;
    return { field: level.field, label: m.label, start: m.start, end: m.end, from, to, mid: (from + to) / 2 };
  });
  const ch = across ? 'x' : 'y';
  const scale = { type: 'linear', domain: [0, length], range: [offset, offset + length], nice: false, zero: false };
  const pos = (f: string): Json => ({ field: f, type: 'quantitative', scale, axis: null });
  const name = `${HEADER_MARK}${shelf}_${markSafe(level.field)}`;
  return {
    data: { values },
    width,
    height,
    view: { stroke: null },
    layer: [
      { name: `${name}_box`, mark: { type: 'rect', filled: false, stroke: '#d9d9d9', strokeWidth: 1 }, encoding: { [ch]: pos('from'), [`${ch}2`]: { field: 'to' } } },
      {
        name,
        mark: across
          ? { type: 'text', fontSize: 11, color: '#333333', baseline: 'middle', ...(compact ? { limit: { expr: 'datum.to - datum.from' } } : {}) }
          : { type: 'text', fontSize: 11, color: '#333333', baseline: 'middle', align: 'left', limit: width - 8 },
        encoding: { [ch]: pos('mid'), text: { field: 'label' }, ...(across ? {} : { x: { value: 4 } }) },
      },
    ],
  };
}

/** Vega's scale padding is pixels at each end of the range; this share of the length widens the domain by {@link DOMAIN_PADDING} of its extent at each end. */
const PADDING_SHARE = DOMAIN_PADDING / (1 + 2 * DOMAIN_PADDING);

/** Vega-Lite's inner padding of a bar's band scale (`config.scale.barBandPaddingInner`), which `LayerDescription.band` is measured past. */
const BAR_BAND_PADDING = 0.1;

/** Vega-Lite's area in square pixels of a point the layer gives no size (config.point.size). */
const DEFAULT_POINT_AREA = 30;
/** The area in square pixels of a line's markers: about 6 pixels across, as Tableau draws them. */
const LINE_MARKER_AREA = 30;
/**
 * The width of a line the workbook gives no size: Tableau draws such lines 2 to 3.5 px wide (3 px
 * in most zones of the evidence, 2 px in a workbook of 2019). Drawn about 2.9 px wide, this is
 * within a pixel of all of them.
 */
const DEFAULT_LINE_WIDTH = 2.6;
/** The colour of a label on a bar, line or point the workbook does not colour: Tableau's black, on 12 of 12 zones with such labels (4 workbooks). */
const DEFAULT_LABEL_COLOR = '#000000';
/** The colour of a text mark (a text table, a number on its own) the workbook does not colour: Tableau's dark grey. */
const DEFAULT_TEXT_COLOR = '#333333';
/** The colour of grid lines the workbook does not colour: Tableau's, on the 8 worksheets of 2 workbooks whose evidence draws them. */
const GRID_COLOR = '#f2f2f2';
/** The colour of a ruler the workbook does not colour: Tableau's, on the 13 panes of 3 workbooks whose evidence draws one. */
const RULER_COLOR = '#f5f5f5';
/** Vega's space between a tick and its label, which a ruler moved into the pane widens to keep the label in place. */
const LABEL_PADDING = 2;
/** The colour of dividers the workbook does not colour: Tableau's, on the 7 worksheets of 3 workbooks whose evidence draws them. */
const DIVIDER_COLOR = '#cbcbcb';
/** Per row, how a shelf's divider rules the facet cell the row falls in: 1 its start, 2 its end, 3 both. */
const DIVIDER_FIELD = '__rfm_div_';

/** Whether a layer's marks stand on the value axis's zero: bars and areas. */
function fromZero(l: LayerDescription): boolean {
  return l.mark === 'bar' || l.mark === 'area';
}

/**
 * Tableau's automatic range over `[min, max]`: widened by {@link DOMAIN_PADDING} of the extent at each
 * end, except a bar's zero baseline, then zero included unless excluded.
 */
function paddedExtent(min: number, max: number, zero: boolean, bars: boolean): [number, number] {
  const pad = (max - min || Math.abs(max) || 1) * DOMAIN_PADDING;
  let lo = bars && min >= 0 ? min : min - pad;
  let hi = bars && max <= 0 ? max : max + pad;
  if (zero) {
    lo = Math.min(lo, 0);
    hi = Math.max(hi, 0);
  }
  return [lo, hi];
}

/** The area in square pixels of a point a layer draws at one size: its own or the default, grown by a border drawn outside the fill. */
function drawnPointArea(l: LayerDescription): number {
  const area = typeof l.size === 'number' ? l.size : DEFAULT_POINT_AREA;
  if (l.border === undefined || (l.mark !== 'circle' && l.mark !== 'square')) return area;
  const across = Math.sqrt(area) + (l.mark === 'circle' ? Math.sqrt(Math.PI / 4) : 1);
  return across * across;
}

/** What {@link circleRange} reads: the extent drawn, whether zero is included, whether every value is whole, and the marks' radius in pixels. */
interface CircleExtent<R extends number | string = number> {
  readonly min: number;
  readonly max: number;
  readonly zero: boolean;
  readonly whole: boolean;
  /** In pixels; in {@link circleRangeExpr}, also an expression of the plot's size. */
  readonly radius: R;
}

/**
 * Tableau's automatic range under circles of one size, on an axis `length` pixels long: each end widened
 * by {@link DOMAIN_PADDING} of the extent plus the marks' radius, so that the outermost marks are drawn
 * whole. With zero included and every value on one side of it, the zero end stays at 0 when the nearest
 * mark fits there, else it is widened like the other. A measure of whole numbers ends on whole numbers,
 * rounded outward. Measured on 11 axes of 6 workbooks' rendered views (15 of 22 ends within a pixel of
 * Tableau's, against 3 under the 5% alone).
 */
function circleRange(e: CircleExtent, length: number): [number, number] {
  const pad = (e.max - e.min || Math.abs(e.max) || 1) * DOMAIN_PADDING;
  // The radius in data units when `padded` ends are widened over a span of `span`.
  const units = (padded: number, span: number): number => (length > padded * e.radius ? (e.radius * (span + padded * pad)) / (length - padded * e.radius) : 0);
  const both = units(2, e.max - e.min);
  let range: [number, number] = [e.min - pad - both, e.max + pad + both];
  if (e.zero && e.min >= 0 && e.min - both >= 0) range = [0, e.max + pad + units(1, e.max)];
  else if (e.zero && e.max <= 0 && e.max + both <= 0) range = [e.min - pad - units(1, -e.min), 0];
  return e.whole ? [Math.floor(range[0] + 1e-9), Math.ceil(range[1] - 1e-9)] : range;
}

/** {@link circleRange} as a Vega expression of the axis's length, the signal `length` (the plot's `width` or `height`). */
function circleRangeExpr(e: CircleExtent<number | string>, length: string): string {
  const pad = (e.max - e.min || Math.abs(e.max) || 1) * DOMAIN_PADDING;
  const n = (v: number): string => `(${v})`;
  const { radius } = e;
  const times = (k: number): string => (typeof radius === 'number' ? n(k * radius) : `(${k} * (${radius}))`);
  const units = (padded: number, span: number): string =>
    `(${length} > ${times(padded)} ? ${times(span + padded * pad)} / (${length} - ${times(padded)}) : 0)`;
  const both = units(2, e.max - e.min);
  let lo = `${n(e.min - pad)} - ${both}`;
  let hi = `${n(e.max + pad)} + ${both}`;
  if (e.zero && e.min >= 0) {
    const fits = `${n(e.min)} - ${both} >= 0`;
    lo = `(${fits} ? 0 : ${lo})`;
    hi = `(${fits} ? ${n(e.max + pad)} + ${units(1, e.max)} : ${hi})`;
  } else if (e.zero && e.max <= 0) {
    const fits = `${n(e.max)} + ${both} <= 0`;
    lo = `(${fits} ? ${n(e.min - pad)} - ${units(1, -e.min)} : ${lo})`;
    hi = `(${fits} ? 0 : ${hi})`;
  }
  return e.whole ? `[floor(${lo} + 1e-9), ceil(${hi} - 1e-9)]` : `[${lo}, ${hi}]`;
}

/** The axis settings of an author's tick spacing: listed values on a number axis, a calendar interval on a date axis. */
function majorTickSettings(major: MajorTicks, type: Field['type']): Json {
  if (type === 'date') {
    if (!major.unit) return {};
    const quarter = major.unit === 'quarter';
    return { tickCount: { interval: quarter ? 'month' : major.unit, step: quarter ? major.step * 3 : major.step } };
  }
  const origin = typeof major.origin === 'number' ? major.origin : 0;
  return { values: { expr: `${TICK_VALUES_FUNCTION}(${TICK_DOMAIN}, ${major.step}, ${origin})` } };
}

function emptyDomain(a: AxisDescription | undefined, unit: number, log: boolean): number[] {
  const min = a?.min === undefined ? undefined : vlTime(a.min);
  const max = a?.max === undefined ? undefined : vlTime(a.max);
  if (log) {
    const lo = min ?? (max === undefined ? 1 : max / 10);
    return [lo, max ?? lo * 10];
  }
  const lo = min ?? (max === undefined ? 0 : max - unit);
  return [lo, max ?? lo + unit];
}

/** A template part as the probe reports it: its text, or the field it shows. */
function probePart(p: TemplatePart): string | { field: string } {
  if (typeof p === 'string') return p;
  return isTemplateValue(p) ? { field: p.field.name } : p.text;
}

/** A template part's style as the probe reports it: `null` when it sets none. */
function probeStyle(p: TemplatePart): ProbeTextStyle | null {
  const s: TextStyle | undefined = typeof p === 'string' ? undefined : p.style;
  if (s === undefined) return null;
  return {
    bold: s.bold ?? null,
    italic: s.italic ?? null,
    underline: s.underline ?? null,
    fontFamily: s.fontFamily ?? null,
    fontSize: s.fontSize ?? null,
    color: s.color ?? null,
    align: s.align ?? null,
  };
}

function probeLabelBase(label: Template | null, base: LayerDescription['labelStyle']): ProbeTextStyle | null {
  if (label === null && base === undefined) return null;
  return {
    bold: base?.fontWeight === 'bold' ? true : null,
    italic: null,
    underline: null,
    fontFamily: base?.fontFamily ?? null,
    fontSize: base?.fontSize ?? null,
    color: base?.color ?? null,
    align: null,
  };
}

function binding(channel: string, u: FieldUse): GrammarBinding {
  return { channel, field: u.field.name, kind: u.kind };
}

/** A measure, which Tableau aggregates to the marks' level of detail rather than adding to it. */
function isAggregated(u: FieldUse): boolean {
  return u.field.role === 'measure';
}

function encodingType(u: FieldUse): 'nominal' | 'ordinal' | 'quantitative' | 'temporal' {
  if (u.kind === 'continuous') return u.field.type === 'date' ? 'temporal' : 'quantitative';
  return u.field.type === 'string' ? 'nominal' : 'ordinal';
}

function vlMark(m: MarkType): string {
  switch (m) {
    case 'pie':
      return 'arc';
    case 'gantt':
      return 'bar';
    case 'shape':
      return 'point';
    case 'tile':
      return 'rect';
    case 'polygon':
      // Vega-Lite fills a line with no stroke when the mark is filled: the polygon through its points.
      return 'line';
    default:
      return m;
  }
}

function unique(xs: readonly string[]): string[] {
  return [...new Set(xs)];
}

// Vega's median of an even count is the mean of the middle two, as Tableau's.
const VEGA_OPS: Record<ReferenceAggregate, string> = { average: 'mean', median: 'median', minimum: 'min', maximum: 'max', sum: 'sum' };

/**
 * Dash arrays of Tableau's line patterns at 1 px, as Tableau draws them (measured on the evidence: dashed reference
 * bands' edges and row dividers, three pixels on and one off; dotted reference lines, one on and one off).
 */
export const LINE_DASHES: Record<'dashed' | 'dotted', readonly number[]> = { dashed: [3, 1], dotted: [1, 1] };

/** The dash array of `pattern`, as mark properties; none for a solid line. */
function dash(pattern: LinePattern | undefined, property = 'strokeDash'): Json {
  return pattern === undefined || pattern === 'solid' ? {} : { [property]: [...LINE_DASHES[pattern]] };
}

/** `aggregate` of `name` over `rows`, as Tableau computes a reference value: nulls and non-numbers ignored; null without values. */
function aggregateRows(rows: readonly Row[], aggregate: ReferenceAggregate, name: string): number | null {
  const xs: number[] = [];
  for (const r of rows) {
    const v = r[name];
    const x = v instanceof Date ? v.getTime() : typeof v === 'number' ? v : Number.NaN;
    if (Number.isFinite(x)) xs.push(x);
  }
  if (xs.length === 0) return null;
  const total = xs.reduce((s, x) => s + x, 0);
  if (aggregate === 'average') return total / xs.length;
  if (aggregate === 'sum') return total;
  if (aggregate === 'median') {
    const s = [...xs].sort((a, b) => a - b);
    const mid = s.length >> 1;
    return s.length % 2 === 1 ? (s[mid] as number) : ((s[mid - 1] as number) + (s[mid] as number)) / 2;
  }
  return xs.reduce((m, x) => (aggregate === 'minimum' ? Math.min(m, x) : Math.max(m, x)));
}

function resolveStroke(s: ReferenceStroke): GrammarStroke {
  return { color: s.color ?? '#404040', opacity: s.opacity ?? 1, width: s.width ?? 1, pattern: s.pattern ?? 'solid' };
}

function resolveFill(b: ReferenceBandDescription): { color: string; opacity: number } {
  return { color: b.color ?? '#c8c8c8', opacity: b.opacity ?? 0.35 };
}

function strokeMark(s: GrammarStroke): Json {
  return { color: s.color, strokeWidth: s.width, ...(s.opacity !== 1 ? { opacity: s.opacity } : {}), ...dash(s.pattern) };
}

function splitValue(label: string): [string, string] {
  const at = label.indexOf('{value}');
  if (at < 0) return [label, ''];
  return [label.slice(0, at), label.slice(at + '{value}'.length).replaceAll('{value}', '')];
}

function stripUndefined(o: Json): Json {
  for (const k of Object.keys(o)) if (o[k] === undefined) delete o[k];
  return o;
}

/**
 * Label and reference layers repeat the marks' position encodings exactly, axis included: Vega-Lite
 * merges identical axes of a layer into one, whereas `axis: null` on one layer removes the shared
 * axis. Drops the `undefined` keys left by spreading an encoding with `field: undefined`.
 */
function stripAxes(enc: Json): Json {
  const out: Json = {};
  for (const [k, v] of Object.entries(enc)) out[k] = v && typeof v === 'object' && !Array.isArray(v) ? stripUndefined({ ...(v as Json) }) : v;
  return out;
}

function stripAxesUnit(unit: Json): Json {
  return { ...unit, encoding: stripAxes(unit['encoding'] as Json) };
}

function withFilters(unit: Json, filters: readonly string[]): Json {
  return filters.length > 0 ? { transform: filters.map((filter) => ({ filter })), ...unit } : unit;
}

const NOT_TOTAL = `!datum.${TOTAL_FIELD}`;

/**
 * A layer unit drawing the rows of totals in place of the others. Its name ends in `_total`, so the mark
 * counts of the probe's readers, which match a unit's name to its end, leave its marks out.
 */
function totalUnit(unit: Json): Json {
  const out = structuredClone(unit);
  out['name'] = `${String(out['name'])}_total`;
  out['transform'] = (out['transform'] as Json[]).map((t) => (t['filter'] === NOT_TOTAL ? { filter: `datum.${TOTAL_FIELD}` } : t));
  return out;
}

/** Draws nothing; it only keeps every row, placeholders included, in each facet cell. */
const PLACEHOLDER_KEEPER: Json = { name: KEEPER_MARK, mark: { type: 'text', text: '', aria: false }, encoding: {} };
