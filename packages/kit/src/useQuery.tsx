import { createContext, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactElement, type ReactNode } from 'react';
import { guardExecutor, QueryError, type GuardedExecutor, type GuardOptions, type QueryExecutor, type RequestCall, type RequestTransport, type RetryInfo } from './executor.js';
import type { QueryDefinition, TabularResult } from './query.js';
import { requestScheduler, type RequestDefinition, type RequestScheduler } from './requests.js';
import { Resettable } from './Reset.js';
import { inputs as appInputs, InputPendingError, isFilter, valueKey, type InputStore, type StoreInput } from './state/inputs.js';
import { noteQuery } from './state/probe.js';
import { markStage } from './timing.js';

export type { QueryExecutor } from './executor.js';

export type QueryState<R> =
  /** `retrying` is set while a throttled request waits to be sent again: the data is late, not absent. */
  | { readonly status: 'loading'; readonly retrying?: RetryInfo }
  | { readonly status: 'success'; readonly rows: readonly R[] }
  | { readonly status: 'error'; readonly error: Error }
  /**
   * The module has no query for the inputs' state: `check` names the case (`module:…`) and
   * `constructs` why. Nothing was sent.
   */
  | { readonly status: 'unserved'; readonly check: string; readonly constructs: readonly string[] }
  /** The query is not written yet ({@link QueryDefinition.unwritten}): its sheet is not migrated. Nothing was sent. */
  | { readonly status: 'unwritten' };

/** How long the inputs a module reads must hold still before it queries for them: a slider settles first. */
export const SETTLE_MS = 200;

interface QueryContext {
  readonly executor: GuardedExecutor;
  readonly settleMs: number;
  /** The session's results of modules that read inputs, by query name and rendered text. */
  readonly cache: Map<string, TabularResult>;
  /** Where the app sends its queries as statements of its request modules. */
  readonly scheduler: RequestScheduler | undefined;
  readonly sendUnwritten: boolean;
}

/** The app's request modules (`queries/requests/`) and how a request is sent. */
export interface QueryRequests {
  readonly modules: readonly RequestDefinition[];
  /** Sends one request's combined text and splits the answer by statement (`requestAnswer`). */
  readonly transport: RequestTransport;
  /** How long the queries sheets want at one moment are collected; default `REQUEST_BATCH_MS`. */
  readonly batchMs?: number | undefined;
  /** Each call made, for tests and measurements. */
  readonly onCall?: ((call: RequestCall) => void) | undefined;
}

const ExecutorContext = createContext<QueryContext | null>(null);

export interface QueryProviderProps {
  executor: QueryExecutor;
  /** The guard's limits; default: those of the deployed connector (see `guardExecutor`). Keep the object stable. */
  limits?: GuardOptions;
  /** How long a module's inputs must hold still before it queries; default {@link SETTLE_MS}. */
  settleMs?: number;
  /**
   * The app's requests: when given, a query that a request module holds is sent as a statement of
   * that request, together with the others wanted at the same moment, through the same guard.
   * Without it every query is sent alone. Keep the object stable.
   */
  requests?: QueryRequests | undefined;
  /**
   * Sends the queries not written yet too ({@link QueryDefinition.unwritten}), by name with no
   * text: only to an executor that answers by name, as the fixtures do. Without it they send
   * nothing.
   */
  sendUnwritten?: boolean;
  children?: ReactNode;
  /** The store whose parameters open on a field's value: their opening queries are sent on mount. Default the app's. */
  store?: InputStore;
}

/**
 * Sends the opening query of each parameter of `store` that opens on a field's value, once, through
 * `executor`, and opens the parameter on its answer ({@link InputStore.open}): until then every
 * sheet that reads it is loading, and an answer that is not one value refuses it.
 */
export function openParameters(executor: GuardedExecutor, store: InputStore = appInputs): Promise<void> {
  const sent = store.openings().map(([id, opening]) =>
    executor.run({ name: opening.query, dax: opening.dax }).then(
      (table) => store.open(id, { table }),
      (error: unknown) => store.open(id, { error }),
    ),
  );
  return Promise.all(sent).then(() => undefined);
}

/** Provides the executor to `useQuery`, behind one guard shared by every query of the app, and draws the Reset control before `children` while the app is away from its opening. */
export function QueryProvider({ executor, limits, settleMs = SETTLE_MS, requests, sendUnwritten = false, children, store = appInputs }: QueryProviderProps): ReactElement {
  const context = useMemo(() => {
    const guarded = guardExecutor(executor, limits);
    const scheduler =
      requests === undefined
        ? undefined
        : requestScheduler(guarded, requests.modules, requests.transport, { batchMs: requests.batchMs, onCall: requests.onCall });
    return { executor: guarded, settleMs, cache: new Map<string, TabularResult>(), scheduler, sendUnwritten };
  }, [executor, limits, settleMs, requests, sendUnwritten]);
  useEffect(() => {
    void openParameters(context.executor, store);
  }, [context, store]);
  return <ExecutorContext.Provider value={context}><Resettable>{children}</Resettable></ExecutorContext.Provider>;
}

interface Settled<R> {
  readonly dax: string;
  readonly state: QueryState<R>;
}

const NO_INPUTS: readonly StoreInput[] = [];

/** The values of `inputs` as one string, re-read on a change of one of them only. */
function useInputsKey(inputs: readonly StoreInput[]): string {
  const subscribe = useMemo(
    () => (listener: () => void) => {
      const offs = inputs.map((input) => input.subscribe(listener));
      return () => {
        for (const off of offs) off();
      };
    },
    [inputs],
  );
  const snapshot = useMemo(
    () => () =>
      inputs
        .map((input) => (isFilter(input) ? valueKey(input.get()) : `${valueKey(input.get())}\u0001${input.pending() ? 'pending' : ''}\u0001${input.refusal() ?? ''}`))
        .join('\u0000'),
    [inputs],
  );
  return useSyncExternalStore(subscribe, snapshot, snapshot);
}

/** What to show for the settled state: a query to run, an unserved case, a query not written, a failure to render, or still settling. */
type Target =
  | { readonly kind: 'query'; readonly text: string; readonly columnNames: Readonly<Record<string, string>> | undefined; readonly module: boolean }
  | { readonly kind: 'empty' }
  | { readonly kind: 'unserved'; readonly check: string; readonly constructs: readonly string[] }
  | { readonly kind: 'unwritten' }
  | { readonly kind: 'error'; readonly error: Error }
  | { readonly kind: 'settling' };

function targetId(target: Target): string {
  switch (target.kind) {
    case 'query':
      return `query\n${target.text}\n${JSON.stringify(target.columnNames ?? {})}`;
    case 'unserved':
      return `unserved\n${target.check}`;
    case 'unwritten':
      return 'unwritten';
    case 'empty':
      return 'empty';
    case 'error':
      return `error\n${target.error.message}`;
    case 'settling':
      return 'settling';
  }
}

/**
 * Runs a query and decodes its rows. Calls in flight are bounded and a throttled call is retried
 * (see `guardExecutor`). A result is discarded if the query changed while it was in flight, and a
 * call still queued for it is dropped. A query without parameters takes none.
 *
 * A module that reads inputs (`defineQuery({ inputs, query, ... })`) follows exactly those
 * inputs: a change to another input neither re-renders nor re-queries the sheet. After a change
 * it waits until the inputs have held still for the provider's `settleMs`, renders its query for
 * them and runs it, unless the session already has that text's result; a state the module does
 * not serve is `unserved` and sends nothing. A query not written yet is `unwritten` and sends
 * nothing, unless the provider has `sendUnwritten`.
 *
 * Under a provider with `requests`, a query a request module holds is sent as that request's
 * statement (or its slice of a fused one) together with the other queries wanted at the same
 * moment; its rows, its error and its events are its own, as when it is sent alone.
 */
export function useQuery<R>(definition: QueryDefinition<void, R>): QueryState<R>;
export function useQuery<P, R>(definition: QueryDefinition<P, R>, params: P): QueryState<R>;
export function useQuery<P, R>(definition: QueryDefinition<P, R>, params?: P): QueryState<R> {
  const context = useContext(ExecutorContext);
  if (context === null) throw new Error('useQuery needs a QueryProvider');
  const { executor, settleMs, cache, scheduler, sendUnwritten } = context;
  const key = useInputsKey(definition.inputs ?? NO_INPUTS);
  const [settledKey, setSettledKey] = useState(key);
  useEffect(() => {
    if (key === settledKey) return;
    const timer = setTimeout(() => setSettledKey(key), Math.max(0, settleMs));
    return () => clearTimeout(timer);
  }, [key, settledKey, settleMs]);

  let target: Target;
  if (key !== settledKey) {
    target = { kind: 'settling' };
  } else if (definition.unwritten === true && !sendUnwritten) {
    target = { kind: 'unwritten' };
  } else if (definition.render === undefined) {
    // The overloads let params be absent only where P is void.
    target = { kind: 'query', text: definition.bind(params as P), columnNames: undefined, module: false };
  } else {
    try {
      const rendering = definition.render();
      target =
        rendering.kind === 'query'
          ? { kind: 'query', text: rendering.text, columnNames: rendering.columnNames, module: true }
          : rendering;
    } catch (error) {
      target = error instanceof InputPendingError ? { kind: 'settling' } : { kind: 'error', error: error instanceof Error ? error : new Error(String(error)) };
    }
  }
  const id = targetId(target);
  const latest = useRef(target);
  latest.current = target;

  const [settled, setSettled] = useState<Settled<R> | null>(null);
  const [retrying, setRetrying] = useState<{ readonly dax: string; readonly retry: RetryInfo } | null>(null);

  useEffect(() => {
    const target = latest.current;
    if (target.kind === 'settling') return;
    if (target.kind === 'empty') {
      markStage('query', definition.name, 'settled');
      noteQuery({ event: 'empty', name: definition.name });
      setSettled({ dax: id, state: { status: 'success', rows: [] } });
      return;
    }
    if (target.kind === 'unserved') {
      noteQuery({ event: 'unserved', name: definition.name, check: target.check, constructs: target.constructs });
      return;
    }
    if (target.kind === 'unwritten') {
      noteQuery({ event: 'unwritten', name: definition.name });
      return;
    }
    if (target.kind === 'error') {
      // The sheet's own error (a refused default it reads, a state it cannot render): reported as its failure, issued nothing.
      noteQuery({ event: 'failed', name: definition.name, text: '', message: target.error.message, refused: false });
      setSettled({ dax: id, state: { status: 'error', error: target.error } });
      return;
    }
    const { text, columnNames, module } = target;
    let current = true;
    const abort = new AbortController();
    const fail = (error: unknown): void => {
      markStage('query', definition.name, 'failed');
      markStage('query', definition.name, 'settled');
      noteQuery({
        event: 'failed',
        name: definition.name,
        text,
        message: error instanceof Error ? error.message : String(error),
        refused: error instanceof QueryError && error.kind === 'refused',
      });
      setSettled({ dax: id, state: { status: 'error', error: error instanceof Error ? error : new Error(String(error)) } });
    };
    const draw = (table: TabularResult): void => {
      let rows: R[];
      try {
        rows = definition.decode(table, columnNames);
      } catch (error) {
        fail(error);
        return;
      }
      markStage('query', definition.name, 'settled');
      noteQuery({ event: 'drawn', name: definition.name, text, table });
      setSettled({ dax: id, state: { status: 'success', rows } });
    };
    const cacheKey = `${definition.name}\n${text}`;
    const cached = module ? cache.get(cacheKey) : undefined;
    noteQuery({ event: 'issued', name: definition.name, text, cached: cached !== undefined });
    if (cached !== undefined) {
      draw(cached);
      return;
    }
    const hooks = {
      signal: abort.signal,
      background: definition.background === true,
      onSend: () => markStage('query', definition.name, 'sent'),
      onRetry: (retry: RetryInfo) => {
        markStage('query', definition.name, 'retry');
        if (current) setRetrying({ dax: id, retry });
      },
    };
    const answer =
      scheduler?.holds(definition.name) === true
        ? scheduler.want(definition, text, hooks)
        : executor.run({ name: definition.name, dax: text }, hooks);
    answer
      .then(
        (table) => {
          if (module) cache.set(cacheKey, table);
          if (current) draw(table);
        },
        (error: unknown) => {
          if (current) fail(error);
        },
      );
    return () => {
      current = false;
      abort.abort();
    };
  }, [executor, scheduler, cache, definition, id]);

  if (target.kind === 'unserved') return { status: 'unserved', check: target.check, constructs: target.constructs };
  if (target.kind === 'unwritten') return { status: 'unwritten' };
  if (settled !== null && settled.dax === id) return settled.state;
  return retrying !== null && retrying.dax === id ? { status: 'loading', retrying: retrying.retry } : { status: 'loading' };
}