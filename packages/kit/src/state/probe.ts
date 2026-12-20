/**
 * The state probe: what gate G3 drives and reads in a running app. It sets inputs through the
 * app's own store, and logs, per query, each text a sheet issues and each result it draws, so
 * that the gate can check that a change re-queries exactly the sheets that read the input, with
 * the planner's text, and that their rows are Tableau's. Off unless the gate harness turns it on.
 */

import { isPredicate, type StateValue } from '../dax/contract.js';
import { highlights } from './highlights.js';
import { fromLiteral, inputs, isFilter } from './inputs.js';
import { resetSelections } from './selection.js';

/** One event of a query, in the order they happened. */
export type QueryEvent =
  /** The sheet asked for this text: from the session's cache when `cached`, otherwise from the executor. */
  | { readonly seq: number; readonly event: 'issued'; readonly name: string; readonly text: string; readonly cached: boolean }
  /** The sheet drew the result of this text. */
  | {
      readonly seq: number;
      readonly event: 'drawn';
      readonly name: string;
      readonly text: string;
      readonly table: { readonly columns: readonly { readonly name: string }[]; readonly rows: readonly (readonly unknown[])[] };
    }
  /** The query failed; `refused` when one of its guards (DAX's `ERROR(…)`) refused it in this state. */
  | { readonly seq: number; readonly event: 'failed'; readonly name: string; readonly text: string; readonly message: string; readonly refused: boolean }
  /** The sheet shows that its state is unserved, and issued nothing. */
  | { readonly seq: number; readonly event: 'unserved'; readonly name: string; readonly check: string; readonly constructs: readonly string[] }
  /** The sheet shows no rows in this state and issued nothing. */
  | { readonly seq: number; readonly event: 'empty'; readonly name: string }
  /** The query is not written yet: the sheet shows that it is not migrated, and issued nothing. */
  | { readonly seq: number; readonly event: 'unwritten'; readonly name: string };

type Unnumbered<E> = E extends unknown ? Omit<E, 'seq'> : never;

/** The probe's interface, on `globalThis.__rfmState`. */
export interface RfmStateProbe {
  readonly version: 2;
  /**
   * Each input: id, key, type (`filter:<shape>` for a filter) and current value, raw. Read by
   * value over DevTools, a Date arrives as {} and a bigint (an integer beyond 2^53, here or in a
   * predicate's literals) fails the whole read; no gate reads it today, so convert before one does.
   */
  inputs(): { id: string; key: string; type: string; value: unknown }[];
  /**
   * Sets an input through the store, from its value as conformance states and captured scenarios
   * give it: a plan literal for a parameter, a predicate for a filter.
   */
  set(id: string, value: StateValue): void;
  /** Every input back to the saved state, with no selections, releases or highlights. */
  reset(): void;
  /** The events since the last `clear`. */
  events(): readonly QueryEvent[];
  /** Dimming state per drawn chart, with the real rows that pass its nonempty signal. */
  highlights(): { chart: string; dimmed: boolean; rows: Record<string, unknown>[] }[];
  clear(): void;
}

export const STATE_PROBE_VERSION = 2;

let log: QueryEvent[] | null = null;
let seq = 0;
const chartHighlights = new Map<string, ReturnType<RfmStateProbe['highlights']>[number]>();

/** Records a query event when the probe is on; nothing otherwise. */
export function noteQuery(event: Unnumbered<QueryEvent>): void {
  if (log === null) return;
  seq += 1;
  log.push({ ...event, seq });
}

/**
 * Records a drawn chart's dimming state and matching rows when the probe is on. A date is kept as
 * its ISO text: the harness reads the probe by value, which turns a `Date` into an empty object.
 */
export function noteHighlight(id: string, dimmed: boolean, rows: Record<string, unknown>[]): void {
  if (log !== null) chartHighlights.set(id, { chart: id, dimmed, rows: rows.map(plainRow) });
}

function plainRow(row: Record<string, unknown>): Record<string, unknown> {
  return Object.fromEntries(Object.entries(row).map(([k, v]) => [k, v instanceof Date ? (Number.isNaN(v.getTime()) ? null : v.toISOString()) : v]));
}

/** Removes a chart's dimming record when it is no longer drawn. */
export function dropHighlight(id: string): void {
  chartHighlights.delete(id);
}

/** Turns the state probe on: `globalThis.__rfmState`. */
export function enableStateProbe(): void {
  log = [];
  const probe: RfmStateProbe = {
    version: STATE_PROBE_VERSION,
    inputs: () => inputs.all().map((i) => ({ id: i.id, key: i.key, type: isFilter(i) ? `filter:${i.shape}` : i.type, value: i.get() })),
    set(id, value) {
      const input = inputs.byId(id);
      if (input === undefined) throw new Error(`no input ${id}`);
      if (isFilter(input)) {
        if (!isPredicate(value)) throw new Error(`${id} is a filter: its state is a predicate`);
        inputs.set(id, value);
      } else {
        if (isPredicate(value)) throw new Error(`${id} is not a filter`);
        inputs.set(id, fromLiteral(input.type, value));
      }
    },
    reset() {
      inputs.reset();
      highlights.reset();
      resetSelections();
    },
    events: () => [...(log ?? [])],
    highlights: () => [...chartHighlights.values()].sort((a, b) => a.chart < b.chart ? -1 : a.chart > b.chart ? 1 : 0),
    clear() {
      log = [];
    },
  };
  (globalThis as { __rfmState?: RfmStateProbe }).__rfmState = probe;
}
