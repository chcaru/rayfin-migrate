import { useSyncExternalStore } from 'react';
import type { Selection, SelectionTuple } from '../grammar/Chart.js';
import { memberKey, type Member } from '../grammar/scales.js';
import { tupleOf, type ActionPane, type PaneMark, type SelectionAction } from './selection.js';

export interface HighlightActionSpec {
  readonly id: string;
  readonly caption: string;
  readonly sources: Readonly<Record<string, Readonly<Record<number, ActionPane>>>>;
  readonly targets: Readonly<Record<string, readonly (string | null)[]>>;
}

export interface HighlightAction extends HighlightActionSpec, SelectionAction {}

export interface HighlightChange {
  readonly action: string;
  readonly source: string;
  readonly tuples: readonly (readonly Member[])[];
}

function sameTuples(a: HighlightChange['tuples'], b: HighlightChange['tuples']): boolean {
  return a.length === b.length && a.every((t, i) => {
    const other = b[i];
    return other?.length === t.length && t.every((value, j) => memberKey(value) === memberKey(other[j]));
  });
}

/** The selected tuples of each action and source, separate from the query inputs. */
export class HighlightStore {
  private readonly specs = new Map<string, HighlightActionSpec>();
  private readonly slots = new Map<string, HighlightChange>();
  private readonly cache = new Map<string, Selection | undefined>();
  private readonly listeners = new Set<() => void>();

  register(spec: HighlightActionSpec): void {
    const previous = this.specs.get(spec.id);
    this.specs.set(spec.id, spec);
    if (previous?.targets !== spec.targets && [...this.slots.values()].some((slot) => slot.action === spec.id)) this.changed();
  }

  apply(changes: readonly HighlightChange[]): void {
    let changed = false;
    for (const change of changes) {
      const key = JSON.stringify([change.action, change.source]);
      if (change.tuples.length === 0) {
        changed = this.slots.delete(key) || changed;
      } else {
        for (const [otherKey, slot] of this.slots) {
          if (slot.action === change.action && otherKey !== key) {
            this.slots.delete(otherKey);
            changed = true;
          }
        }
        const previous = this.slots.get(key);
        if (previous !== undefined && sameTuples(previous.tuples, change.tuples)) continue;
        this.slots.set(key, change);
        changed = true;
      }
    }
    if (changed) this.changed();
  }

  selection(chart: string): Selection | undefined {
    if (this.cache.has(chart)) return this.cache.get(chart);
    const seen = new Set<string>();
    const selection: SelectionTuple[] = [];
    for (const { action, tuples } of this.slots.values()) {
      const targets = this.specs.get(action)?.targets;
      const keys = targets !== undefined && Object.hasOwn(targets, chart) ? targets[chart] : undefined;
      if (keys === undefined || !keys.some((key) => key !== null)) continue;
      for (const tuple of tuples) {
        const entries = keys.flatMap((key, i) => {
          const value = tuple[i];
          return key === null || value === undefined ? [] : [[key, value] as const];
        });
        if (entries.length === 0) continue;
        const projected = Object.fromEntries(entries);
        const key = JSON.stringify(Object.keys(projected).sort().map((field) => [field, memberKey(projected[field])]));
        if (seen.has(key)) continue;
        seen.add(key);
        selection.push(projected);
      }
    }
    const result = selection.length === 0 ? undefined : selection;
    this.cache.set(chart, result);
    return result;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  reset(): void {
    if (this.slots.size === 0) return;
    this.slots.clear();
    this.changed();
  }

  private changed(): void {
    this.cache.clear();
    for (const listener of this.listeners) listener();
  }
}

export const highlights = new HighlightStore();

/** Declares a highlight action, whose marks dim other charts without writing an input. */
export function defineHighlightAction(spec: HighlightActionSpec, store: HighlightStore = highlights): HighlightAction {
  store.register(spec);
  const project = (chart: string, marks: readonly PaneMark[]): readonly HighlightChange[] => {
    const panes = Object.hasOwn(spec.sources, chart) ? spec.sources[chart] : undefined;
    const tuples = marks.flatMap((mark) => {
      try {
        if (panes === undefined) {
          console.warn(`${spec.caption}: ${chart} is not a source of the action`);
          return [];
        }
        return [tupleOf(spec.caption, panes, mark)];
      } catch (error) {
        console.warn(error instanceof Error ? error.message : String(error));
        return [];
      }
    });
    return [{ action: spec.id, source: chart, tuples }];
  };
  return Object.freeze({ ...spec, changes: () => [], highlights: project });
}

/** The union of the action highlights this chart draws, or undefined when none apply. */
export function useHighlight(chart: string, store: HighlightStore = highlights): Selection | undefined {
  return useSyncExternalStore(store.subscribe, () => store.selection(chart));
}
