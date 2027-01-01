/**
 * Actions: what selecting marks on a source sheet does to the app's inputs. `state/actions.ts`
 * declares each action of the workbook (a filter action with {@link defineFilterAction}, a
 * parameter action with `defineParameterAction`, one the app does not answer with
 * {@link refusedAction}) and registers each source chart with {@link selectOn} or {@link selectOnce}. A chart commits
 * its selection through {@link useSelectOn}, applying its actions to the store as one change.
 * When any action refuses the selection, nothing changes and the chart shows why.
 * If the workbook filters the clicked mark away, {@link selectOnce} clears each action in the same change.
 *
 * A filter action reads a mark through the pane that drew it: each pane of a source carries the
 * action's fields as result columns (the tuple, in the action's order, shared by every target),
 * or does not carry every one, and then a selection of its marks is refused by name
 * (`selectionFieldAbsent`): what Tableau filters the targets to is not shown. A pane with no
 * dimension at all (`noDimension`, a donut's hole) is the exception: Tableau filters nothing when
 * only its marks are selected, so neither does the app, and the refusal is only written to the
 * console (two clicks on one workbook's saved state are the evidence). Selecting nothing
 * clears the action as the workbook says: the targets keep the last selection's filter, show
 * every row, or show none.
 */

import { createContext, createElement, useCallback, useContext, useMemo, useSyncExternalStore, type ReactElement, type ReactNode } from 'react';
import type { FilterPredicate, Literal, ScalarType } from '../dax/contract.js';
import { formatReal } from '../dax/literal.js';
import type { Member } from '../grammar/scales.js';
import type { SelectedMark, Selection, SelectionTuple } from '../grammar/Chart.js';
import { highlights, type HighlightAction, type HighlightChange, type HighlightStore } from './highlights.js';
import { InputValueError, inputs, type Filter, type InputStore } from './inputs.js';
import type { ParameterAction } from './parameterActions.js';

/** What clearing a selection does to its targets: keep the last selection's filter, show every row, show none. */
export type ActionClearing = 'keepFiltered' | 'showAll' | 'excludeAll';

/** A selected mark as an action reads it: the pane of its source sheet that drew it (`null`: not known), and its values by field name. */
export interface PaneMark {
  readonly pane: number | null;
  readonly values: SelectionTuple;
}

/** Changes of the store, `[input id, value]`, applied together. */
export type InputChanges = readonly (readonly [string, unknown])[];

/** An action as {@link selectOn} applies it. */
export interface SelectionAction {
  readonly id: string;
  /** The action's name in the workbook. */
  readonly caption: string;
  /**
   * The store's changes for a selection on the chart `chart` (one of the action's sources), without
   * applying them; no mark clears the action. @throws {InputValueError} when the action refuses
   * the selection.
   */
  readonly changes: (chart: string, marks: readonly PaneMark[]) => InputChanges;
  readonly highlights?: (chart: string, marks: readonly PaneMark[]) => readonly HighlightChange[];
}

/**
 * What one pane of a source carries of a filter action's fields: each field's name in the chart,
 * in the action's order; or the captions of the fields its marks do not carry, with
 * `noDimension` when the pane has no dimension at all.
 */
export type ActionPane = readonly string[] | { readonly absent: readonly string[]; readonly noDimension?: true };

/**
 * A target of a filter action: the filter input it sets, and what clearing does to it. An
 * `unserved` target is one the plan does not apply the selection to: any selection sets it to
 * `empty`, which its sheet's query module shows as unserved by name. A target listing `sources`
 * (chart keys) is set only by a selection on one of them, the sources that show its fields; a
 * selection on another source of the action returns it to its clearing state, as Tableau
 * replaces the selection rather than intersecting it.
 */
export interface FilterActionTarget {
  readonly filter: Filter;
  readonly clearing: ActionClearing;
  /** The target worksheet's semantic ID, not its chart's DOM ID. */
  readonly target?: string;
  /** The semantic IDs of the target-side fields the filter writes. */
  readonly fields?: readonly string[];
  readonly unserved?: true;
  readonly sources?: readonly string[];
}

/** A filter action as `state/actions.ts` declares it. */
export interface FilterActionSpec {
  readonly id: string;
  readonly caption: string;
  /** Each source chart's panes, by pane number (with several panes, the marks card for all panes, 0, draws nothing); `{}` when no target reads a field. */
  readonly sources: Readonly<Record<string, Readonly<Record<number, ActionPane>>>>;
  readonly targets: readonly FilterActionTarget[];
}

/** A filter action of the app. */
export interface FilterAction extends FilterActionSpec, SelectionAction {}

function pad(n: number, width = 2): string {
  return String(n).padStart(width, '0');
}

function isoDate(d: Date): string {
  return `${pad(d.getUTCFullYear(), 4)}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())}`;
}

/**
 * A selected mark's value as a literal of the column's type: dates and date-times by their UTC
 * fields (as the result decodes them), a date-time to the second; a boolean also as the text
 * `True` or `False`, as a query's text field carries it, or in lower case.
 * @throws {InputValueError} for a value not of the type.
 */
export function memberLiteral(type: ScalarType, value: Member): Literal {
  const bad = (): never => {
    throw new InputValueError(`a selected value not of type ${type}: ${String(value)}`);
  };
  if (value === null) return { kind: 'null' };
  switch (type) {
    case 'string':
      return typeof value === 'string' ? { kind: 'string', value } : bad();
    case 'boolean':
      if (typeof value === 'boolean') return { kind: 'boolean', value };
      if (value === 'True' || value === 'true') return { kind: 'boolean', value: true };
      return value === 'False' || value === 'false' ? { kind: 'boolean', value: false } : bad();
    case 'integer':
      return typeof value === 'number' && Number.isSafeInteger(value) ? { kind: 'integer', value } : bad();
    case 'real':
      return typeof value === 'number' && Number.isFinite(value) ? { kind: 'real', value: formatReal(value) } : bad();
    case 'date':
      if (value instanceof Date && !Number.isNaN(value.getTime())) return { kind: 'date', value: isoDate(value) };
      return typeof value === 'string' && /^\d{4}-\d\d-\d\d$/.test(value) ? { kind: 'date', value } : bad();
    case 'dateTime':
      if (value instanceof Date && !Number.isNaN(value.getTime())) return { kind: 'dateTime', value: value.toISOString().slice(0, 19) };
      return typeof value === 'string' && /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d$/.test(value) ? { kind: 'dateTime', value } : bad();
  }
}

/**
 * The state of a filter for marks' tuples (at least one): the tuples, or for a member list their
 * values, as selected (the renderer normalises).
 * @throws {InputValueError} for a tuple not of the filter's columns or a value not of its type.
 */
export function selectionState(filter: Filter, tuples: readonly (readonly Member[])[]): FilterPredicate {
  const rows = tuples.map((tuple) => {
    if (tuple.length !== filter.valueTypes.length) throw new InputValueError(`${filter.caption}: ${tuple.length} values for ${filter.valueTypes.length} columns`);
    return tuple.map((value, i) => memberLiteral(filter.valueTypes[i] as ScalarType, value));
  });
  if (filter.shape === 'tuples') return { kind: 'tuples', rows };
  if (filter.shape === 'members') return { kind: 'in', values: rows.map((row) => row[0] as Literal) };
  throw new InputValueError(`${filter.caption}: a selection does not set a filter of shape ${filter.shape}`);
}

/** The state a target takes when its action is cleared; none for `keepFiltered`, which keeps the current one. */
export function clearedState(clearing: ActionClearing): FilterPredicate | undefined {
  if (clearing === 'showAll') return { kind: 'all' };
  if (clearing === 'excludeAll') return { kind: 'empty' };
  return undefined;
}

function sameFields(a: ActionPane, b: ActionPane): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** Whether the mark is from a pane with no dimension at all: its own, or every one when its own is not known. */
function fromNoDimension(panes: Readonly<Record<number, ActionPane>>, mark: PaneMark): boolean {
  const drawn: readonly (ActionPane | undefined)[] = mark.pane === null ? Object.values(panes) : [panes[mark.pane]];
  return drawn.length > 0
    && drawn.every((p) => p !== undefined && !Array.isArray(p) && (p as { readonly noDimension?: true }).noDimension === true);
}

/** A mark's tuple of the action's fields, through the pane that drew it. @throws {InputValueError} */
export function tupleOf(caption: string, panes: Readonly<Record<number, ActionPane>>, mark: PaneMark): Member[] {
  let pane: ActionPane | undefined;
  if (mark.pane === null) {
    const all = Object.values(panes);
    if (all.length === 0 || !all.every((p) => sameFields(p, all[0] as ActionPane))) {
      throw new InputValueError(`${caption}: which pane drew the selected mark is not known, and its panes carry different fields`);
    }
    pane = all[0];
  } else {
    pane = panes[mark.pane];
    if (pane === undefined) throw new InputValueError(`${caption}: the selected mark is from pane ${mark.pane}, which the action does not read`);
  }
  if (pane === undefined) throw new InputValueError(`${caption}: the selected mark's pane is not known`);
  if (!Array.isArray(pane)) {
    const { absent } = pane as { readonly absent: readonly string[] };
    throw new InputValueError(`selectionFieldAbsent: ${caption}: the selected mark is from a pane that does not carry ${absent.join(', ')}, and what Tableau filters the targets to then is not shown`);
  }
  return (pane as readonly string[]).map((field) => {
    if (!Object.hasOwn(mark.values, field)) throw new InputValueError(`${caption}: a selected mark has no field ${field}`);
    return mark.values[field] ?? null;
  });
}

/** Declares a filter action over filters of the store (`state/actions.ts`). */
export function defineFilterAction(spec: FilterActionSpec): FilterAction {
  const changes = (chart: string, marks: readonly PaneMark[]): InputChanges => {
    if (marks.length === 0) {
      return spec.targets.flatMap((t) => {
        const state = clearedState(t.clearing);
        return state === undefined ? [] : [[t.filter.id, state] as const];
      });
    }
    const panes = spec.sources[chart];
    if (panes === undefined) throw new InputValueError(`${spec.caption}: ${chart} is not a source of the action`);
    if (marks.every((m) => fromNoDimension(panes, m))) {
      // Tableau filters nothing on such a selection: a no-op on screen, the refusal a diagnostic.
      console.warn(`selectionFieldAbsent: ${spec.caption}: the selected marks are from a pane with no dimension, which filters nothing`);
      return [];
    }
    const served = spec.targets.filter((t) => t.unserved !== true && (t.sources === undefined || t.sources.includes(chart)));
    const tuples = served.length === 0 ? [] : marks.map((m) => tupleOf(spec.caption, panes, m));
    return spec.targets.flatMap((t) => {
      if (t.unserved === true) return [[t.filter.id, { kind: 'empty' }] as const];
      if (t.sources !== undefined && !t.sources.includes(chart)) {
        const state = clearedState(t.clearing);
        return state === undefined ? [] : [[t.filter.id, state] as const];
      }
      return [[t.filter.id, selectionState(t.filter, tuples)] as const];
    });
  };
  return Object.freeze({ ...spec, targets: Object.freeze([...spec.targets]), changes });
}

/** Declares an action the app does not answer: it refuses every selection of marks on its sources, naming why. */
export function refusedAction(spec: { readonly id: string; readonly caption: string; readonly reason: string }): SelectionAction {
  const changes = (_chart: string, marks: readonly PaneMark[]): InputChanges => {
    if (marks.length > 0) throw new InputValueError(`${spec.caption}: ${spec.reason}`);
    return [];
  };
  return Object.freeze({ ...spec, changes });
}

const NO_SELECTION: Selection = Object.freeze([]);

interface DashboardSelectionScope {
  readonly sheets: readonly string[];
  readonly coSources?: readonly (readonly string[])[];
  /** Whether the inputs show a chart on this dashboard now, by its ID. A chart without an entry keeps its selection. */
  readonly shown?: Readonly<Record<string, () => boolean>> | undefined;
}

const NO_SCOPE: DashboardSelectionScope = { sheets: [] };
const dashboardScope = createContext(NO_SCOPE);

type SelectHandler = (selection: Selection, marks?: readonly SelectedMark[]) => string | undefined;

/** A chart's static selection registration, declared in `state/actions.ts`. */
export interface SelectionSource {
  readonly chart: string;
  readonly layerPanes: readonly number[];
  readonly actions: readonly SelectionAction[];
  /** The selection ends with the click: an action filters the clicked mark away. */
  readonly once?: boolean;
}

interface SelectionRegistration {
  readonly source: SelectionSource;
  readonly highlightStore: HighlightStore;
}

function isFilterAction(action: SelectionAction): action is FilterAction {
  return 'targets' in action && Array.isArray(action.targets);
}

function isHighlightAction(action: SelectionAction): action is HighlightAction {
  return action.highlights !== undefined && 'sources' in action;
}

function isParameterAction(action: SelectionAction): action is ParameterAction {
  return 'parameter' in action;
}

/**
 * Whether a selection on `chart` that set the inputs `written` lets another sheet's selection go:
 * it set a parameter the other had set, and each action of the other either sets a parameter that
 * keeps its value when cleared or highlights from `chart` too.
 */
function replaces(chart: string, written: ReadonlySet<string>, actions: readonly SelectionAction[]): boolean {
  return actions.some((a) => isParameterAction(a) && written.has(a.parameter.id))
    && actions.every((a) => isParameterAction(a) ? a.clearing.kind === 'keep' : isHighlightAction(a) && Object.hasOwn(a.sources, chart));
}

function releases(f: FilterActionTarget, g: FilterActionTarget): boolean {
  return f.target !== undefined && f.target === g.target
    && f.unserved !== true && g.unserved !== true
    && f.fields?.some((field) => g.fields?.includes(field)) === true;
}

function marksInPanes(layerPanes: readonly number[], selection: Selection, marks?: readonly SelectedMark[]): PaneMark[] {
  const onlyPane = layerPanes.length > 0 && layerPanes.every((p) => p === layerPanes[0]) ? (layerPanes[0] ?? null) : null;
  const drawn = marks !== undefined && marks.length === selection.length ? marks : selection.map((values) => ({ layer: null, values }));
  return drawn.map((m) => ({ pane: m.layer === null ? onlyPane : (layerPanes[m.layer] ?? null), values: m.values }));
}

class SelectionStore {
  readonly sheets = new Map<string, SelectionRegistration>();
  // A sheet appearing on two dashboards shares its selection, keyed by its DOM id.
  private readonly selections = new Map<string, Selection>();
  private readonly listeners = new Set<() => void>();
  private released = new Map<string, Set<string>>();

  constructor(private readonly inputs: InputStore) {}

  selection(chart: string): Selection {
    return this.selections.get(chart) ?? NO_SELECTION;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  reset(): void {
    this.released.clear();
    if (this.selections.size === 0) return;
    this.selections.clear();
    this.changed();
  }

  /** Whether a chart holds a selection. A release alone is none: it changes no filter and nothing drawn until a later click. */
  get held(): boolean {
    return this.selections.size > 0;
  }

  private changed(): void {
    for (const listener of this.listeners) listener();
  }

  private filterActions(): Iterable<FilterAction> {
    const actions = new Map<string, FilterAction>();
    for (const sheet of this.sheets.values()) {
      for (const action of sheet.source.actions) if (isFilterAction(action)) actions.set(action.id, action);
    }
    return actions.values();
  }

  commit(chart: string, scope: DashboardSelectionScope, selection: Selection, marks?: readonly SelectedMark[]): string | undefined {
    const sheet = this.sheets.get(chart);
    if (sheet === undefined || (selection.length === 0 && this.selection(chart).length === 0)) return undefined;
    try {
      const paneMarks = marksInPanes(sheet.source.layerPanes, selection, marks);
      const own = selection.length === 0 ? [] : sheet.source.actions.map((action) => ({
        action, writes: action.changes(chart, paneMarks), brushes: action.highlights?.(chart, paneMarks) ?? [],
      }));
      const running = own.flatMap(({ action, writes }) => isFilterAction(action) && writes.length > 0 ? [action] : []);
      const peers = scope.sheets.filter((other) => other !== chart && this.selection(other).length > 0);
      const cleared = new Set<string>();
      const released = new Map([...this.released].map(([id, targets]) => [id, new Set(targets)]));
      const releaseWrites = new Map<string, FilterPredicate>();
      const isReleased = (id: string, t: FilterActionTarget): boolean =>
        t.target !== undefined && t.unserved !== true && released.get(id)?.has(t.target) === true;

      if (selection.length === 0) {
        cleared.add(chart);
      } else {
        const groups = scope.coSources?.filter((group) => group.includes(chart)) ?? [];
        const written = new Set(own.flatMap(({ writes }) => writes.map(([id]) => id)));
        for (const other of peers) {
          if (running.some((f) => Object.hasOwn(f.sources, other)) || groups.some((group) => group.includes(other))
            || replaces(chart, written, this.sheets.get(other)?.source.actions ?? [])) cleared.add(other);
        }
      }

      if (running.length > 0) {
        for (const g of this.filterActions()) {
          if (Object.hasOwn(g.sources, chart)) continue;
          for (const t of g.targets) {
            if (t.target === undefined || !running.some((f) => f.targets.some((from) => releases(from, t)))) continue;
            const targets = released.get(g.id) ?? new Set<string>();
            targets.add(t.target);
            released.set(g.id, targets);
            releaseWrites.set(t.filter.id, { kind: 'all' });
          }
        }
        for (const f of running) released.delete(f.id);
        for (const other of peers) {
          const filters = this.sheets.get(other)?.source.actions.filter(isFilterAction) ?? [];
          if (filters.length > 0 && filters.every((g) => g.targets.length > 0 && g.targets.every((t) => isReleased(g.id, t)))) cleared.add(other);
        }
      }

      const writes = new Map<string, unknown>();
      const brushes: HighlightChange[] = [];
      const clearedActions = new Set<string>();
      for (const other of cleared) {
        for (const action of this.sheets.get(other)?.source.actions ?? []) {
          const skip = isFilterAction(action) ? new Set(action.targets.filter((t) => isReleased(action.id, t)).map((t) => t.filter.id)) : undefined;
          if (skip !== undefined) clearedActions.add(action.id);
          for (const [id, value] of action.changes(other, [])) if (skip?.has(id) !== true) writes.set(id, value);
          brushes.push(...(action.highlights?.(other, []) ?? []));
        }
      }
      for (const id of clearedActions) released.delete(id);
      for (const [id, value] of releaseWrites) writes.set(id, value);
      // Collapse duplicate IDs before setMany compares each value with the old state.
      for (const entry of own) {
        for (const [id, value] of entry.writes) writes.set(id, value);
        brushes.push(...entry.brushes);
      }
      const once = sheet.source.once === true;
      for (const { action } of once ? own : []) {
        for (const [id, value] of action.changes(chart, [])) writes.set(id, value);
        brushes.push(...(action.highlights?.(chart, []) ?? []));
      }
      if (writes.size > 0) this.inputs.setMany([...writes]);
      if (brushes.length > 0) sheet.highlightStore.apply(brushes);
      this.released = released;
      for (const other of cleared) this.selections.delete(other);
      // The click hid its own chart, and clearing its mark would change nothing: hold none.
      const gone = scope.shown?.[chart]?.() === false
        && own.every(({ action }) => isParameterAction(action) && action.clearing.kind === 'keep');
      if (gone) this.selections.delete(chart);
      else if (selection.length > 0 && !once) this.selections.set(chart, selection);
      this.changed();
      return undefined;
    } catch (error) {
      if (error instanceof InputValueError) return error.message;
      throw error;
    }
  }
}

const selectionStores = new WeakMap<InputStore, SelectionStore>();
const sourceStores = new WeakMap<SelectionSource, SelectionStore>();

function selectionStore(store: InputStore): SelectionStore {
  let state = selectionStores.get(store);
  if (state === undefined) {
    state = new SelectionStore(store);
    selectionStores.set(store, state);
  }
  return state;
}

export function resetSelections(): void {
  selectionStores.get(inputs)?.reset();
}

/** Whether a chart of the app holds a selection. */
export function selectionsHeld(): boolean {
  return selectionStore(inputs).held;
}

/** Calls `listener` after each change of a selection of the app; returns the unsubscribe. */
export function subscribeSelections(listener: () => void): () => void {
  return selectionStore(inputs).subscribe(listener);
}

/** Provides the DOM IDs of the sheets in this dashboard, not a global current dashboard. */
export function SelectionScope({ children, sheets, coSources, shown }: DashboardSelectionScope & { readonly children?: ReactNode }): ReactElement {
  // Generated dashboards pass fresh arrays even when the scope has not changed, and a fresh `shown` where they write one: there the scope is new at each render.
  const key = JSON.stringify({ sheets, coSources });
  const scope = useMemo<DashboardSelectionScope>(() => ({ ...(JSON.parse(key) as DashboardSelectionScope), shown }), [key, shown]);
  return createElement(dashboardScope.Provider, { value: scope }, children);
}

/** The chart's controlled selection and commit bound to its dashboard's scope; alone, it has no peers. */
export function useSelectOn(source: SelectionSource): { readonly selected: Selection; readonly onSelect: SelectHandler } {
  const scope = useContext(dashboardScope);
  const state = sourceStores.get(source);
  if (state === undefined) throw new Error('a selection source must be registered with selectOn or selectOnce');
  const { chart } = source;
  const selected = useSyncExternalStore(state.subscribe, () => state.selection(chart));
  const onSelect = useCallback<SelectHandler>((selection, marks) => state.commit(chart, scope, selection, marks), [chart, scope, state]);
  return { selected, onSelect };
}

/** Registers the actions and layer-to-pane mapping of a chart at module scope. */
export function selectOn(
  chart: string,
  layerPanes: readonly number[],
  actions: readonly SelectionAction[],
  store: InputStore = inputs,
  highlightStore: HighlightStore = highlights,
): SelectionSource {
  return register({ chart, layerPanes, actions }, store, highlightStore);
}

/** As {@link selectOn}, for a chart whose click an action filters away: each action takes its clearing state after the click. */
export function selectOnce(
  chart: string,
  layerPanes: readonly number[],
  actions: readonly SelectionAction[],
  store: InputStore = inputs,
  highlightStore: HighlightStore = highlights,
): SelectionSource {
  return register({ chart, layerPanes, actions, once: true }, store, highlightStore);
}

function register(source: SelectionSource, store: InputStore, highlightStore: HighlightStore): SelectionSource {
  const state = selectionStore(store);
  Object.freeze(source);
  state.sheets.set(source.chart, { source, highlightStore });
  sourceStores.set(source, state);
  return source;
}
