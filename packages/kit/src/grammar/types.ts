/**
 * The chart grammar's description: what the React components (`Chart`, `Layer`, `Axis`, `Header`,
 * `ReferenceLine`, `ReferenceBand`) build, and what `compileGrammar` turns into a Vega-Lite spec.
 * It mirrors Tableau's worksheet: rows and columns shelves, one marks card per measure (or "All"),
 * and formatting per axis and header. Everything is explicit; the defaults are listed per property.
 */

import type { Field, FieldUse, ShelfItem } from '../fields.js';
import type { DateUnit, Formatter } from '../format.js';
import type { ColorScale, Member, ShapeScale, SizeScale } from './scales.js';
import type { Template } from './template.js';

/**
 * Resolved mark types. `circle` and `square` are filled; `shape` draws open symbols from the shape
 * channel; `pie` draws wedges sized by `angle`; `gantt` draws a bar from the position along the
 * continuous axis to position + `size`; `polygon` fills the shape through its points, joined in
 * `path` order (in row order without one), one shape per cell and member of the detail fields; it
 * takes no size and draws nothing where it has fewer than three distinct points; `tile` fills the pane
 * with a rectangle for each finite `size` above zero, its area in proportion, and takes no shelf field.
 */
export type MarkType = 'bar' | 'line' | 'area' | 'circle' | 'square' | 'text' | 'pie' | 'gantt' | 'shape' | 'polygon' | 'tile';

export const MARK_TYPES: readonly MarkType[] = ['bar', 'line', 'area', 'circle', 'square', 'text', 'pie', 'gantt', 'shape', 'polygon', 'tile'];

/** Stacking of marks that share a position: `on` (from zero), `off` (overlap), `percent` (normalized to 100%). */
export type StackMode = 'on' | 'off' | 'percent';

export interface LabelStyle {
  /** In points, as Tableau states it (1pt = 4/3 px). Unset: 11px. */
  readonly fontSize?: number | undefined;
  readonly fontFamily?: string | undefined;
  readonly fontWeight?: 'normal' | 'bold' | undefined;
  readonly color?: string | undefined;
  /**
   * Draw the labels of a mark other than `text`. Default true. False keeps the label fields bound (they still split
   * marks and the probe reports them) without drawing them: Tableau's "Show mark labels" turned off.
   */
  readonly visible?: boolean | undefined;
}

/**
 * The marks a layer labels, where not all of them. A mark with no value on its measure carries no label, and the rows
 * of grand totals are lines and scopes of their own.
 * - `lineEnds`: the first and last mark (each default true) of each line: the marks of a pane that share their discrete
 *   colour, size and shape and the detail that splits them, in the order of `path`, else of the position that is not
 *   the measure.
 * - `range`: the marks at the minimum and maximum (each default true) of `field` (default the measure the mark is
 *   drawn at, else the first measure on `label`) within each pane (`scope` default), each cell (a pane and its members
 *   of the innermost discrete field of both shelves), or the whole `table`; every mark at an extreme when several tie.
 */
export type LabelMarks =
  | { readonly mode: 'lineEnds'; readonly first?: boolean | undefined; readonly last?: boolean | undefined }
  | {
      readonly mode: 'range';
      readonly min?: boolean | undefined;
      readonly max?: boolean | undefined;
      readonly scope?: 'pane' | 'cell' | 'table' | undefined;
      readonly field?: FieldUse | undefined;
    };

/** One marks card (Tableau's "All" card, or one measure's card); several layers on one pane draw in order. */
export interface LayerDescription {
  readonly mark: MarkType;
  /**
   * The measure whose panes this layer draws (a measure on rows or columns, or one side of a dual
   * axis). Omitted: the layer draws every pane that has no layer of its own (the "All" card).
   */
  readonly measure?: Field | undefined;
  /** A field (default scale), a scale, or one fixed color. */
  readonly color?: FieldUse | ColorScale | string | undefined;
  /**
   * A field (needs a scale for continuous fields), a scale, or one fixed size (see `ContinuousSizeScale.range` for
   * units; a fixed size of a pie is its diameter as a share of the cell's shorter side, as Tableau sizes it). For
   * `gantt`, the continuous field giving the bar length.
   */
  readonly size?: FieldUse | SizeScale | number | undefined;
  /** A field (default shapes), a scale, or one fixed shape. */
  readonly shape?: FieldUse | ShapeScale | string | undefined;
  /** Mark label fields (Tableau's Label/Text shelf). Several fields go on separate lines unless `labelText` says otherwise, and on one line in a `tile`. */
  readonly label?: FieldUse | readonly FieldUse[] | Template | undefined;
  /** What the label says (Tableau's "Edit Label" text). It may show any field of the data, not only those on `label`. */
  readonly labelText?: Template | undefined;
  readonly labelStyle?: LabelStyle | undefined;
  /** Which marks carry a label (Tableau's "Marks to label"). Default: every mark. Ignored by `text` marks. */
  readonly labelMarks?: LabelMarks | undefined;
  /**
   * The side of a circle or shape its label stands on, centred on the mark's height: `center` on the mark, `left` or
   * `right` beside it, moved inside the pane, to its left edge where the label is wider. Default: on the mark where no
   * axis is continuous, to its right where only x is, else above it. Ignored by other marks.
   */
  readonly labelSide?: 'left' | 'center' | 'right' | undefined;
  /**
   * Tooltip fields (Tableau's Tooltip shelf). Several fields give one `Title: value` line each unless
   * `tooltipText` says otherwise. Omitted, with no `tooltipText`: no tooltip.
   */
  readonly tooltip?: FieldUse | readonly FieldUse[] | Template | undefined;
  /** What the tooltip says (Tableau's "Edit Tooltip" text). It may show any field of the data, not only those on `tooltip`. */
  readonly tooltipText?: Template | undefined;
  /** Fields that split marks without encoding anything. */
  readonly detail?: FieldUse | readonly FieldUse[] | undefined;
  /** The order in which a line or polygon connects its points. Default: along the axis for a line, row order for a polygon. */
  readonly path?: FieldUse | undefined;
  /** Wedge size of a pie; without it the pie is divided equally among its marks. */
  readonly angle?: FieldUse | undefined;
  /** Default `on` for bar, area and pie; `off` otherwise. */
  readonly stack?: StackMode | undefined;
  /** Stack order: the color scale's member order (default; the first member sits at zero) or the row order of the data. */
  readonly stackOrder?: 'color' | 'data' | undefined;
  /** Mark opacity, 0 to 1. Default 1. */
  readonly opacity?: number | undefined;
  /** The grain whose rows this layer draws, by the chart's `grain` column. Required when the chart has one. */
  readonly grain?: number | undefined;
  /**
   * Bars: the share of the band (the distance from one bar to the next) a bar fills, 0 to 1. Default: the band less the scale's padding.
   * Gantt marks with no size field (ticks): their length, as the same share of the band, or of the pane where nothing
   * crosses. Default three quarters.
   * Circles of one size: their diameter as a share of the band of a discrete axis (the distance from one member to the next), the
   * shorter where both axes are discrete, or of the pane's side along a shelf with no field, as Tableau sizes them. Ignored, and the
   * circle keeps its `size`, where a continuous axis has nothing discrete across it (a scatter) or a field sizes the marks.
   * Pies in the cells of a header sized by a field: the largest pie's diameter as a share of the band; the others' areas follow
   * their totals.
   */
  readonly band?: number | undefined;
  /** Lines: a marker at every point. Default false. */
  readonly markers?: boolean | undefined;
  /** A one-pixel border round each mark in this colour (Tableau's mark borders); not drawn on lines, areas, shapes or text. */
  readonly border?: string | undefined;
}

/** Formatting of a continuous axis (a continuous field on rows or columns). */
export interface AxisDescription {
  readonly field: Field | FieldUse;
  /** Default the field's title; `null` for none. */
  readonly title?: string | null | undefined;
  /** Tick format. Default the field's format; without one, Vega's tick format for the scale. */
  readonly format?: Formatter | undefined;
  /** Automatic range includes zero. Default true for numbers; ignored for dates and log scales. */
  readonly includeZero?: boolean | undefined;
  /** Fixed range ends; one side alone fixes that side only. */
  readonly min?: number | Date | undefined;
  readonly max?: number | Date | undefined;
  /** Each pane (facet cell) gets its own range. Default false: one range shared by all panes. */
  readonly independent?: boolean | undefined;
  readonly reversed?: boolean | undefined;
  /** Default `linear`. */
  readonly scale?: 'linear' | 'log' | undefined;
  /** Default true. A hidden axis draws no labels, title, ruler or ticks; its grid lines stay as `grid` sets them. */
  readonly visible?: boolean | undefined;
  /**
   * The axis line along the pane's edge, drawn inside the pane as Tableau draws it: `true` draws it 1 px in
   * Tableau's `#f5f5f5`, a style restyles it. Default not drawn, as Tableau draws no ruler the workbook does
   * not set.
   */
  readonly ruler?: boolean | RulerStyle | undefined;
  /** Tick marks. Default drawn. */
  readonly ticks?: boolean | LineStyle | undefined;
  /** Grid lines across the panes at the ticks. Default drawn in Tableau's light grey, except along a date axis. */
  readonly grid?: boolean | LineStyle | undefined;
  /** A line at zero across the pane. Default none. */
  readonly zeroLine?: boolean | LineStyle | undefined;
  /** Default Tableau's automatic count for the axis's length (see `automaticTickCount`). */
  readonly tickCount?: number | undefined;
  /**
   * Major ticks as the worksheet sets them: `false` draws none (no tick marks, labels or grid lines);
   * {@link MajorTicks} a tick every `step`. Default Tableau's automatic ticks.
   */
  readonly majorTicks?: false | MajorTicks | undefined;
  /**
   * The axis's thickness in pixels across its length (a bottom or top axis's height, a left or right
   * one's width), its title included: Tableau's stored axis height or width, which it draws exactly.
   * Default what the labels and title need.
   */
  readonly size?: number | undefined;
}

/** A fixed tick spacing: a tick every `step` (`unit`s on a date axis), one of them on `origin`. */
export interface MajorTicks {
  readonly step: number;
  /** Default zero; ignored on a date axis, whose ticks fall on the calendar's units. */
  readonly origin?: number | Date | undefined;
  /** Required on a date axis. */
  readonly unit?: DateUnit | undefined;
}

/** How an axis's line is drawn. */
export interface LineStyle {
  /** `#rrggbb`. Default the library's color for the line. */
  readonly color?: string | undefined;
  /** Default `solid`. */
  readonly pattern?: LinePattern | undefined;
}

/** How an axis's ruler is drawn. */
export interface RulerStyle extends LineStyle {
  /** In pixels, on a horizontal axis; Tableau draws a vertical axis's ruler 1 px wide at any width. Default 1. */
  readonly width?: number | undefined;
}

/** The direction of a computed member order. */
export type SortDirection = 'ascending' | 'descending';

/** How a computed order combines a member's rows into its value: their sum, minimum or maximum. */
export type OrderAggregate = 'sum' | 'min' | 'max';

/**
 * Members ordered by themselves: numbers and dates by value, text ignoring accents and case, then
 * ignoring case, then by code point, false before true; a null member last. Text whose field's
 * format gives aliases (`aliasFormat`) is compared by its aliases, as Tableau orders it.
 */
export interface MemberSort {
  readonly by: 'member';
  /** Default ascending. */
  readonly direction?: SortDirection | undefined;
}

/**
 * Members ordered by another field's value per member: the field's values on the member's rows
 * combined by `aggregate`, compared as {@link MemberSort} compares members. A member whose rows
 * have no value comes last; members with equal values are ordered by themselves, in `ties`.
 */
export interface FieldSort {
  readonly by: Field | FieldUse;
  /** Default `sum`. Where each member is one row, its value whatever the aggregate. */
  readonly aggregate?: OrderAggregate | undefined;
  /** Default ascending. */
  readonly direction?: SortDirection | undefined;
  /**
   * Ordered within each member of the discrete fields before it on its shelf, by its value there,
   * rather than once over the whole chart. Default false. The field is then drawn one cell per
   * combination of its members with theirs; where it cannot be (a line or area along it, empty
   * members shown, references per pane) it takes the order over the whole chart.
   */
  readonly nested?: boolean | undefined;
  /**
   * The order of members with equal values, whatever `direction` is. Default ascending: Tableau's
   * sort dialog orders them so; its toolbar's descending sort reverses them with the rest.
   */
  readonly ties?: SortDirection | undefined;
}

/**
 * A list with a place for the members it leaves out: `first`, then the others in data order, then
 * `last` (Tableau's manual order with "all others" placed before its end).
 */
export interface MemberPlacement {
  readonly first?: readonly Member[] | undefined;
  readonly last: readonly Member[];
}

/**
 * The order of a discrete field's members. `data`: the query's row order. A list: these members
 * first, then any others in data order; `{ first, last }` places the others between. A sort:
 * computed from all the chart's rows, including those a scrolling table leaves out of view.
 */
export type MemberOrder = 'data' | readonly Member[] | MemberPlacement | MemberSort | FieldSort;

/** Formatting and order of a discrete field's headers (a discrete field on rows or columns). */
export interface HeaderDescription {
  readonly field: Field | FieldUse;
  /** Default the field's title; `null` for none. */
  readonly title?: string | null | undefined;
  readonly format?: Formatter | undefined;
  /** Default `data`. */
  readonly order?: MemberOrder | undefined;
  /** Members of `order` with no data still get a header. Default false. */
  readonly showEmpty?: boolean | undefined;
  /** Header labels shown. Default true. */
  readonly visible?: boolean | undefined;
  readonly labelAngle?: number | undefined;
  /** The height in pixels of a column header's band, as the worksheet stores it. Default 20. */
  readonly height?: number | undefined;
  /**
   * The width in pixels of a row header's band, as the worksheet stores it; Tableau draws the band at
   * exactly this width. Default room for the longest label, at least 80 and at most 160.
   */
  readonly width?: number | undefined;
}

/** How a reference value is computed from the marks in its scope (Tableau's average, median, minimum, maximum and sum). */
export type ReferenceAggregate = 'average' | 'median' | 'minimum' | 'maximum' | 'sum';

/** A value computed in the chart: `aggregate` of `of` over the marks in the reference's scope, ignoring nulls. */
export interface ReferenceComputation {
  readonly aggregate: ReferenceAggregate;
  readonly of: FieldUse;
}

/**
 * A reference value: a constant; a value computed from the marks in scope (`average(sales.continuous)`);
 * or a field holding the value per pane or per cell, computed by the query.
 */
export type ReferenceValue = number | Date | FieldUse | ReferenceComputation;

/** A line pattern, as Tableau names them. */
export type LinePattern = 'solid' | 'dashed' | 'dotted';

/** How a reference line, or the edges of a band, are stroked. */
export interface ReferenceStroke {
  /** Default `#404040`. */
  readonly color?: string | undefined;
  /** Default 1. */
  readonly opacity?: number | undefined;
  /** Default 1. */
  readonly width?: number | undefined;
  /** Default `solid`. */
  readonly pattern?: LinePattern | undefined;
}

/** Where a reference line or band applies: across the table, per pane, or per cell (the band of a discrete header). */
export type ReferenceScope = 'table' | 'pane' | 'cell';

export interface ReferenceLineDescription extends ReferenceStroke {
  /** The continuous field (axis) the line marks a value on. */
  readonly axis: Field | FieldUse;
  readonly value: ReferenceValue;
  /**
   * Default `pane`. A computed value is computed over the marks of the whole table, of each pane or of each
   * cell; a field value is the field's minimum over the same.
   */
  readonly scope?: ReferenceScope | undefined;
  /** Label text in which `{value}` is replaced by the formatted value (`'{value}'` for the value alone). Omitted: no label. */
  readonly label?: string | undefined;
  readonly format?: Formatter | undefined;
}

export interface ReferenceBandDescription {
  readonly axis: Field | FieldUse;
  readonly from: ReferenceValue;
  readonly to: ReferenceValue;
  readonly scope?: ReferenceScope | undefined;
  /** Default `#c8c8c8`. */
  readonly color?: string | undefined;
  /** Default 0.35. */
  readonly opacity?: number | undefined;
  /** Lines drawn at `from` and at `to`. Omitted: none. */
  readonly edges?: ReferenceStroke | undefined;
}

/** Which outer edges of the table get a divider: `start` is the top (rows) or the left (columns), `end` the bottom or the right. */
export type DividerEdges = 'both' | 'start' | 'end' | 'none';

/**
 * Lines across the panes between a shelf's header groups, as Tableau's row and column dividers: a row
 * divider is horizontal, a column divider vertical.
 */
export interface DividerDescription {
  readonly shelf: 'rows' | 'columns';
  /**
   * How many of the shelf's levels, outermost first, have a line between their groups: its header levels, or,
   * on a shelf of several continuous fields, those fields' axes (one level). Default 0.
   */
  readonly level?: number | undefined;
  /** Default `both` when `level` is at least 1, else `none`. */
  readonly edges?: DividerEdges | undefined;
  /** Default `#cbcbcb`. */
  readonly color?: string | undefined;
  /** Default `solid`. */
  readonly pattern?: LinePattern | undefined;
}

export interface ChartDescription {
  /** Stable id: names the chart in the probe and its dataset. */
  readonly id: string;
  /**
   * The Measure Names titles a control keeps: explicit Measure Names scales list only these,
   * keeping each member's colour, shape or size. Absent: no mask.
   */
  readonly keptMeasureNames?: readonly string[] | undefined;
  /** Rows shelf: discrete fields first (outer to inner), then continuous fields or dual axes. */
  readonly rows?: readonly ShelfItem[] | undefined;
  /** Columns shelf, same rules as rows. */
  readonly columns?: readonly ShelfItem[] | undefined;
  readonly layers: readonly LayerDescription[];
  readonly axes?: readonly AxisDescription[] | undefined;
  readonly headers?: readonly HeaderDescription[] | undefined;
  readonly referenceLines?: readonly ReferenceLineDescription[] | undefined;
  readonly referenceBands?: readonly ReferenceBandDescription[] | undefined;
  /** At most one per shelf. */
  readonly dividers?: readonly DividerDescription[] | undefined;
  /** Fields a clicked mark reports. Default: the dimensions used discretely on shelves, color, size, shape and detail. */
  readonly selectBy?: readonly Field[] | undefined;
  /**
   * The column saying which grain each row is at, when the query returns several grains as one result.
   * Each layer then draws exactly the rows of its own grain, a null measure included: a line breaks there.
   * Omitted: a layer draws the rows where one of its measures has a value, and a line connects across a null.
   */
  readonly grain?: Field | undefined;
  /** The fill behind the table, a CSS colour. Default white. */
  readonly background?: string | undefined;
  /** A 1 px line round each pane, a CSS colour. Default none. */
  readonly paneBorder?: string | undefined;
}
