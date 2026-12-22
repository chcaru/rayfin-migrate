// Which part of its rows a chart draws: all of them, the rows of a scrolling table in view, or a
// prefix within the mark budget.

import { createContext } from 'react';
import type { Field, ShelfItem } from '../fields.js';
import type { Row } from '../render.js';
import { MemberOrders } from './order.js';
import type { ChartDescription } from './types.js';

/**
 * The most marks a chart draws: a chart whose rows would draw more draws the first rows that fit
 * and says so. Every mark is a node of the page, and so is each row header: about 450,000 marks
 * exhaust Node's heap under jsdom, and 50,000 bars with a header each take minutes to render there,
 * so a generated page test could not draw the sheet. The generated tests draw what the app draws,
 * so this one bound is also theirs. A scrolling table draws only the rows in view and never reaches it.
 */
export const MARK_BUDGET = 10_000;

/**
 * The part of its rows a chart draws. `headers`: the rows of a scrolling table in view, counted in
 * row headers (`first` and `shown` of `total` combinations of the discrete row fields, in header
 * order). `rows`: the first `shown` of the query's `total` rows, within {@link MARK_BUDGET}.
 */
export interface RowWindow {
  readonly by: 'headers' | 'rows';
  readonly first: number;
  readonly shown: number;
  readonly total: number;
}

/** The window a {@link ScrollingTable} gives the chart it draws; null for any other chart. */
export const RowWindowContext = createContext<RowWindow | null>(null);

/** The physical clip height, excluding the rows intentionally drawn past the scroll frame. */
export const ScrollClipContext = createContext<number | null>(null);

/**
 * The full filtered rows of a {@link ScrollingTable}, for member order, automatic number text,
 * and continuous mark colour and size ranges.
 */
export const OrderRowsContext = createContext<readonly Row[] | null>(null);

/**
 * The rows a chart draws within {@link MARK_BUDGET}, and the window when that is not all of them.
 * A layer draws a mark per row, or only its own grain's rows when the query returns several.
 */
export function withinBudget(rows: readonly Row[], desc: ChartDescription): { rows: readonly Row[]; window: RowWindow | null } {
  const perRow = desc.grain === undefined ? Math.max(1, desc.layers.length) * foldedMembers(desc) : foldedMembers(desc);
  const shown = Math.max(1, Math.floor(MARK_BUDGET / perRow));
  if (rows.length <= shown) return { rows, window: null };
  return { rows: rows.slice(0, shown), window: { by: 'rows', first: 0, shown, total: rows.length } };
}

/** How many marks one row draws per layer: one, or one per measure when Measure Values folds it. */
function foldedMembers(desc: ChartDescription): number {
  const shelves = [...(desc.rows ?? []), ...(desc.columns ?? [])];
  const folded = shelves.flatMap((item) => ('field' in item ? [item.field] : [])).find((f) => f.measureValues && !f.measureValues.unpivoted);
  return folded?.measureValues?.measures.length ?? 1;
}

/**
 * The rows of a table: the discrete fields of its rows shelf (outer to inner) whose combinations
 * are its row headers, and how many lines each combination draws (one per measure when Measure
 * Names is folded on rows). Null when the rows shelf has an axis or no discrete field.
 */
export interface RowTable {
  readonly fields: readonly Field[];
  readonly lines: number;
}

export function rowTable(rows: readonly ShelfItem[] | undefined): RowTable | null {
  const items = rows ?? [];
  if (items.length === 0 || items.some((item) => !('field' in item) || item.kind === 'continuous')) return null;
  const fields: Field[] = [];
  let lines = 1;
  for (const item of items) {
    if (!('field' in item)) continue;
    const mv = item.field.measureValues;
    if (!mv) fields.push(item.field);
    else if (mv.unpivoted) fields.push(mv.unpivoted.names);
    else lines *= Math.max(1, mv.measures.length);
  }
  return fields.length > 0 ? { fields, lines } : null;
}

/**
 * The height a table spends outside its rows, in rows: a line per visible column header level and
 * two for the axes on columns, side by side. An estimate: the chart lays these out itself.
 */
export function chromeLines(desc: ChartDescription): number {
  const visible = (f: Field): boolean => desc.headers?.find((h) => ('field' in h.field ? h.field.field : h.field).name === f.name)?.visible !== false;
  const axisShown = (f: Field): boolean => desc.axes?.find((a) => ('field' in a.field ? a.field.field : a.field).name === f.name)?.visible !== false;
  let headers = 0;
  let axes = false;
  for (const item of desc.columns ?? []) {
    if (!('field' in item)) axes ||= item.kind !== 'dual-axis' || axisShown(item.primary.field) || axisShown(item.secondary.field);
    else if (item.kind === 'discrete') headers += visible(item.field) ? 1 : 0;
    else axes ||= axisShown(item.field);
  }
  return headers + (axes ? 2 : 0);
}

/** The combinations of a table's row header fields, in header order, and the combination of each row. */
export interface RowHeaders {
  readonly total: number;
  /** For each row of the data, the index of its combination. */
  readonly of: Int32Array;
}

/**
 * Numbers the combinations of `fields` present in `rows` in the order the chart draws its row
 * headers: by each field's member order (its header's `order`, else the data order), outer first.
 */
export function rowHeaders(rows: readonly Row[], fields: readonly Field[], desc: ChartDescription): RowHeaders {
  const c = new MemberOrders(desc.headers ?? [], rows).combinations(rows, fields);
  return { total: c.members.length, of: c.of };
}
