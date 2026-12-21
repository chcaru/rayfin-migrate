// Grand totals: the rows of a total's own query, drawn after the chart's rows as Tableau draws them.

import { isFieldUse, type Field, type FieldUse } from '../fields.js';
import type { Row } from '../render.js';
import { memberKey } from './scales.js';
import type { RowWindow } from './window.js';

/**
 * The member a total's rows hold in each field the total is taken across. It is drawn after every
 * other member; a header writes it as the total's label, a tooltip or mark label as {@link TOTAL_TEXT}.
 */
export const TOTAL_MEMBER = '__rfm_total__';
/** Set on a total's rows to the total's label. They draw marks, but are in no scale, selection or mark count. */
export const TOTAL_FIELD = '__rfm_total';
/** What Tableau writes for a field a total is taken across, in the total's tooltip. */
export const TOTAL_TEXT = 'All';
/** Tableau's label of a grand total. */
export const GRAND_TOTAL = 'Grand Total';

/** A grand total a chart draws: a row or column of marks after the others, under its own header. */
export interface ChartTotal {
  /** The total's rows, from its own query: the chart's fields less those in `across`. */
  readonly rows: readonly Row[];
  /** The discrete fields the total is taken across, all of one shelf's or of both shelves'. */
  readonly across: readonly (Field | FieldUse)[];
  /** The total's header text. Default {@link GRAND_TOTAL}. */
  readonly label?: string | undefined;
}

export function isTotalRow(row: Row): boolean {
  return typeof row[TOTAL_FIELD] === 'string';
}

/**
 * The rows of `totals` as the chart draws them: each holds {@link TOTAL_MEMBER} in the fields it is
 * taken across and its label in {@link TOTAL_FIELD}.
 *
 * Under a scrolling table's window, a total taken across a field of `rowsShelf` is drawn only in the
 * window that holds the last row, as Tableau draws it below all the others; any other total's rows are
 * kept where one row of `drawn` holds all their members of `rowsShelf` together, so that a window draws the
 * totals of its own rows and of no row out of view.
 */
export function totalRows(totals: readonly ChartTotal[], drawn: readonly Row[], window: RowWindow | null, rowsShelf: readonly string[]): Row[] {
  const out: Row[] = [];
  const inView = new Map<string, Set<string>>();
  for (const total of totals) {
    const across = total.across.map((f) => (isFieldUse(f) ? f.field : f).name);
    const label = total.label || GRAND_TOTAL;
    if (window && across.some((name) => rowsShelf.includes(name)) && window.first + window.shown < window.total) continue;
    for (const row of total.rows) {
      const kept = rowsShelf.filter((name) => !across.includes(name) && name in row);
      if (window && kept.length > 0) {
        const id = kept.join('\u0000');
        let keys = inView.get(id);
        if (!keys) {
          keys = new Set(drawn.map((r) => rowKey(r, kept)));
          inView.set(id, keys);
        }
        if (!keys.has(rowKey(row, kept))) continue;
      }
      const drawnRow: Record<string, unknown> = { ...row, [TOTAL_FIELD]: label };
      for (const name of across) drawnRow[name] = TOTAL_MEMBER;
      out.push(drawnRow);
    }
  }
  return out;
}

/** The members `row` holds in `fields`, as one key. */
function rowKey(row: Row, fields: readonly string[]): string {
  return fields.map((name) => memberKey(row[name])).join('\u0000');
}
