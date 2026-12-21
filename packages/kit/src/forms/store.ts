import { useEffect, useMemo, useSyncExternalStore } from 'react';
import type { EntityDef, FieldValue, FilterTerm, OrderTerm, RecordReader, RecordRow } from '../records.js';

export type FormView = 'single' | 'continuous' | 'datasheet';
export type FormWindow = 'page' | 'popUp' | 'modal' | 'dialog';
export type FormDataMode = 'propertySettings' | 'edit' | 'readOnly' | 'add';
export type RecordMove = 'first' | 'previous' | 'next' | 'last' | 'new' | number;
export type RecordMoveResult = 'moved' | 'unchanged' | 'notSupported';
export type FormReaders = Readonly<Record<string, RecordReader>>;

export interface FormPermissions {
  readonly edits: boolean;
  readonly additions: boolean;
  readonly deletions: boolean;
  readonly dataEntry?: boolean;
}

export interface FormDef {
  readonly id: string;
  readonly view: FormView;
  readonly window: FormWindow;
  readonly permissions: FormPermissions;
  readonly source?: {
    readonly entity: EntityDef;
    readonly order?: readonly OrderTerm[];
    readonly updatable: boolean;
  };
}

export interface FormOpen {
  readonly at?: readonly FilterTerm[];
  readonly filter?: readonly FilterTerm[];
  readonly noRecords?: boolean;
  readonly dataMode?: Exclude<FormDataMode, 'add'>;
  readonly window?: FormWindow;
  readonly openArgs?: string;
}

export interface FormReadState {
  readonly status: 'loading' | 'ready' | 'error';
  readonly error?: Error;
  readonly position: number;
  /** The total if known, otherwise the lowest possible count observed so far. */
  readonly count: number;
  readonly countUnavailable?: NonNullable<RecordReader['countUnavailable']>;
  readonly current: RecordRow | null;
  readonly key: readonly FilterTerm[];
  readonly rowVersion: FieldValue;
  /** The zero-based offset of the first shown record. */
  readonly first: number;
  readonly rows: readonly RecordRow[];
  readonly reads: number;
  readonly revision: number;
}

export interface FormStore {
  readonly definition: FormDef;
  readonly open: FormOpen;
  readonly permissions: Required<FormPermissions>;
  readonly state: FormReadState;
  goTo(this: void, to: RecordMove): Promise<RecordMoveResult>;
  show(this: void, first: number, take: number): Promise<void>;
  requery(this: void): Promise<void>;
  refresh(this: void): Promise<void>;
  aggregate(this: void, fn: 'sum' | 'count', field?: string): Promise<FieldValue>;
}

const PAGE_SIZE = 32;
const MAX_CACHED_PAGES = 8;
const EMPTY_OPEN = Object.freeze({});

export function effectiveOrder(def: EntityDef, stated: readonly OrderTerm[] = []): readonly OrderTerm[] {
  const terms = [...stated];
  const fields = new Set(stated.map(({ field }) => field));
  for (const field of def.key?.length ? def.key : (def.fields ?? []).map(({ name }) => name)) {
    if (!fields.has(field)) {
      terms.push({ field });
      fields.add(field);
    }
  }
  return terms;
}

function permissions(def: FormDef, mode: FormOpen['dataMode']): Required<FormPermissions> {
  if (mode === 'edit') return { edits: true, additions: true, deletions: true, dataEntry: false };
  if (mode === 'readOnly') return { edits: false, additions: false, deletions: false, dataEntry: false };
  return { dataEntry: false, ...def.permissions };
}

function fieldValue(record: RecordRow, field: string): FieldValue {
  const value = Object.hasOwn(record, field) ? record[field] : undefined;
  if (value === undefined) throw new TypeError(`Record is missing field ${JSON.stringify(field)}`);
  return value;
}

export function formLink(row: RecordRow | null, master: readonly string[], child: readonly string[]): FormOpen {
  if (master.length === 0 || master.length !== child.length) throw new RangeError('Invalid form link');
  if (row === null) return { noRecords: true };
  return {
    filter: child.map((field, i) => {
      const masterField = master[i];
      if (masterField === undefined) throw new RangeError('Invalid master link field');
      return { field, equals: fieldValue(row, masterField) };
    }),
  };
}

function whole(value: number, min: number, name: string): number {
  if (!Number.isSafeInteger(value) || value < min) throw new RangeError(`Invalid form ${name}`);
  return value;
}

export function createFormStore(definition: FormDef, readers: FormReaders, open: FormOpen = EMPTY_OPEN) {
  const entity = definition.source?.entity;
  const filter = [...open.filter ?? [], ...open.at ?? []];
  const order = entity && effectiveOrder(entity, definition.source?.order);
  const reader = entity && Object.hasOwn(readers, entity.id) ? readers[entity.id] : undefined;
  const countUnavailable = open.noRecords ? undefined : reader?.countUnavailable;
  const listeners = new Set<() => void>();
  const cache = new Map<number, readonly RecordRow[]>();
  let reads = 0;
  let shown = 1;
  let tail: Promise<unknown> = Promise.resolve();
  let started: Promise<void> | undefined;
  let recordEnd: number | undefined;
  let extent = 0;
  let state: FormReadState = {
    status: 'loading', position: 0, count: 0, key: [], current: null, rowVersion: null,
    first: 0, rows: [], reads, revision: 0,
    ...(countUnavailable === undefined ? {} : { countUnavailable }),
  };

  function publish(next: FormReadState): void {
    state = next;
    for (const listen of listeners) listen();
  }

  function enqueue<T>(operation: () => Promise<T>): Promise<T> {
    const next = tail.then(operation);
    tail = next.catch((cause: unknown) => {
      const error = cause instanceof Error ? cause : new Error('Form read failed', { cause });
      publish({ ...state, status: 'error', error, reads });
    });
    return next;
  }

  async function rowsAt(first: number, take: number): Promise<readonly RecordRow[]> {
    if (!reader || take === 0) return [];
    const end = first + take;
    const result: RecordRow[] = [];
    for (let offset = first; offset < end && (recordEnd === undefined || offset < recordEnd);) {
      const pageAt = Math.floor(offset / PAGE_SIZE) * PAGE_SIZE;
      const within = offset - pageAt;
      let rows = cache.get(pageAt);
      if (rows === undefined) {
        reads += 1;
        const page = await reader.list({ filter, order: order ?? [], skip: pageAt, take: PAGE_SIZE });
        const after = pageAt + page.rows.length;
        if (recordEnd !== undefined
          ? page.rows.length !== Math.min(PAGE_SIZE, recordEnd - pageAt) || page.more !== (recordEnd > pageAt + PAGE_SIZE)
          : page.rows.length > PAGE_SIZE || (page.more ? page.rows.length < PAGE_SIZE : after < extent)) {
          throw new Error(`${definition.id}: record count changed while reading the window`);
        }
        if (!page.more) recordEnd = after;
        extent = Math.max(extent, after + Number(page.more));
        rows = page.rows;
        cache.set(pageAt, rows);
        if (cache.size > MAX_CACHED_PAGES) {
          const oldest = cache.keys().next();
          if (!oldest.done) cache.delete(oldest.value);
        }
      }
      const step = Math.min(end - offset, rows.length - within);
      if (step <= 0) break;
      result.push(...rows.slice(within, within + step));
      offset += step;
    }
    return result;
  }

  function current(row: RecordRow | null) {
    return {
      key: row === null ? [] : (entity?.key ?? []).map((field) => ({ field, equals: fieldValue(row, field) })),
      current: row,
      rowVersion: row === null || entity?.rowVersion === undefined ? null : fieldValue(row, entity.rowVersion),
    };
  }

  async function reload(reset: boolean): Promise<void> {
    if (entity !== undefined && reader === undefined && !open.noRecords) {
      throw new Error(`${definition.id}: no reader for ${entity.id}`);
    }
    recordEnd = !reader || open.noRecords ? 0 : countUnavailable === undefined
      ? whole(await reader.count(filter), 0, 'record count') : undefined;
    extent = recordEnd ?? 0;
    cache.clear();
    const first = reset ? 0 : Math.min(state.first, Math.max(0, extent - shown));
    const rows = await rowsAt(first, shown);
    const position = extent === 0 ? 0 : reset ? 1 : Math.min(extent, state.position || 1);
    const row = position === 0 ? null : rows[position - first - 1] ?? (await rowsAt(position - 1, 1))[0] ?? null;
    publish({
      status: 'ready', count: extent, first, rows, position, ...current(row), reads,
      revision: state.revision + (reset ? 1 : 0),
      ...(countUnavailable === undefined ? {} : { countUnavailable }),
    });
  }

  function start(): Promise<void> {
    started ??= enqueue(() => reload(true)).catch((error: unknown) => {
      started = undefined;
      throw error;
    });
    return started;
  }

  const actions = {
    definition,
    open,
    permissions: permissions(definition, open.dataMode),
    async goTo(to: RecordMove): Promise<RecordMoveResult> {
      if (to === 'new' || (to === 'last' && countUnavailable !== undefined)) return 'notSupported';
      await start();
      return enqueue(async () => {
        const n = typeof to === 'number' ? whole(to, 1, 'position')
          : to === 'first' ? 1 : to === 'last' ? state.count
            : to === 'previous' ? state.position - 1 : state.position + 1;
        const position = state.count === 0 ? 0 : Math.max(1, Math.min(n, state.count));
        if (position === state.position) return 'unchanged';
        const offset = position - 1;
        const first = offset >= state.first && offset < state.first + state.rows.length
          ? state.first : Math.min(offset, Math.max(0, state.count - shown));
        const rows = await rowsAt(first, shown);
        publish({ ...state, first, rows, position, count: extent, ...current(rows[offset - first] ?? null), reads });
        return 'moved';
      });
    },
    async show(first: number, take: number): Promise<void> {
      whole(first, 0, 'window offset');
      whole(take, 1, 'window length');
      await start();
      return enqueue(async () => {
        const offset = Math.min(first, Math.max(0, state.count - 1));
        if (offset === state.first && take === shown) return;
        const rows = await rowsAt(offset, take);
        shown = take;
        publish({ ...state, first: offset, rows, count: extent, reads });
      });
    },
    requery: () => started === undefined ? start() : enqueue(() => reload(true)),
    refresh: () => started === undefined ? start() : enqueue(() => reload(false)),
    async aggregate(fn: 'sum' | 'count', field?: string): Promise<FieldValue> {
      await start();
      if (!reader || open.noRecords) throw new Error(`${definition.id}: no record source for ${fn}`);
      return reader.aggregate({ fn, ...(field === undefined ? {} : { field }), filter });
    },
  } satisfies Omit<FormStore, 'state'>;

  return {
    actions,
    start,
    snapshot: () => state,
    subscribe(this: void, listen: () => void) {
      listeners.add(listen);
      return () => { listeners.delete(listen); };
    },
  };
}

export function useFormStore(def: FormDef, readers: FormReaders, open: FormOpen = EMPTY_OPEN): FormStore {
  const store = useMemo(() => createFormStore(def, readers, open), [def, readers, open]);
  useEffect(() => { void store.start().catch(() => { /* published in state */ }); }, [store]);
  const state = useSyncExternalStore(store.subscribe, store.snapshot, store.snapshot);
  return useMemo(() => ({ ...store.actions, state }), [store, state]);
}
