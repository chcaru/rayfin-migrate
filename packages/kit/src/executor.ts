/**
 * The guard every query passes through on its way to the app's executor, for the limits of the
 * deployed semantic-model connector (see `docs/spikes/connector-path.md`):
 *
 * - at most {@link MAX_IN_FLIGHT} calls are in flight; more queue in the order they were asked for;
 * - a throttled call (HTTP 429) is retried after a growing delay (or after the `Retry-After` the
 *   error carries), and every queued call waits with it, because a throttle applies to every call
 *   of the app, not to one call. When the delays run out it fails;
 * - a result of {@link RESULT_ROW_CAP} rows or more is an error, as it may be incomplete;
 * - an answer that is not a table, or that carries an error, is an error. (`wholeAnswers` in
 *   `answer.ts` reads every stream of an Arrow answer itself and turns an error rowset anywhere
 *   into an error; this catches an executor that does not.)
 * - a query that refused with DAX's `ERROR(…)` (a guard) fails as `refused`, with the guard's text.
 * - a background call (a filter control's list of members) waits behind every other call: it is
 *   sent only when no other call is queued or in flight, one at a time, so that it never delays a
 *   sheet.
 */

import { CombineError } from './dax/combine.js';
import type { TabularResult } from './query.js';

/** The error code `wholeAnswers` (`answer.ts`) gives a query that refused with DAX's `ERROR(…)`. */
export const QUERY_REFUSED = 'refused';

/** Runs one DAX query. The app supplies one that calls its semantic-model connector; tests supply fixtures. */
export type QueryExecutor = (request: { readonly name: string; readonly dax: string }) => Promise<TabularResult>;

/**
 * A result of this many rows or more may be incomplete: 1,000,000 is the default
 * `resultSetRowCountLimit` of `executeDaxQueries` (Learn: "Datasets - Execute Dax Queries").
 */
export const RESULT_ROW_CAP = 1_000_000;

/** Calls in flight at once. */
export const MAX_IN_FLIGHT = 3;

/** Background calls ({@link CallHooks.background}) in flight at once. */
export const MAX_BACKGROUND_IN_FLIGHT = 1;

/** How long the guard has been free of other calls before it sends a background call. */
export const BACKGROUND_IDLE_MS = 100;

/** Delays before each retry of a throttled call, before jitter. */
export const THROTTLE_DELAYS_MS: readonly number[] = [2_000, 4_000, 8_000, 16_000, 32_000, 32_000];

/** Why the guard failed a query; absent for an error the executor threw for its own reasons. */
export type QueryErrorKind = 'throttled' | 'truncated' | 'malformed' | 'cancelled' | 'refused';

export class QueryError extends Error {
  override readonly name = 'QueryError';
  readonly kind: QueryErrorKind;
  constructor(kind: QueryErrorKind, message: string, options?: { cause?: unknown }) {
    super(message, options);
    this.kind = kind;
  }
}

/** The error the connector's `toQueryResult` reports. */
export interface ConnectorFailure {
  readonly category: string;
  readonly message: string;
  readonly code?: string | undefined;
}

/**
 * The error an app's executor throws for a failed connector result: a refusal (code
 * `refused`, from `wholeAnswers`) as a `refused` {@link QueryError} whose message is what the sheet
 * shows; anything else as an error carrying the result's code, so that the guard can tell a
 * throttle from a failure.
 */
export function queryFailure(name: string, error: ConnectorFailure): Error {
  if (error.code === QUERY_REFUSED) {
    return new QueryError('refused', `This view cannot be shown for the current data: ${error.message}`);
  }
  return Object.assign(new Error(`query ${name} failed (${error.category}): ${error.message}`), { code: error.code });
}

/** A throttled call waiting to be retried. */
export interface RetryInfo {
  /** 1 for the first retry. */
  readonly attempt: number;
  readonly delayMs: number;
}

export interface CallHooks {
  /** Called each time the request is handed to the executor (again after a retry). */
  readonly onSend?: (() => void) | undefined;
  readonly onRetry?: ((retry: RetryInfo) => void) | undefined;
  /** Abort to drop a call that is queued or waiting to retry; a call in flight runs to its end. */
  readonly signal?: AbortSignal | undefined;
  /**
   * A call the app can draw without (a filter control's list of members): it waits until no
   * other call is queued or in flight and none has been for {@link BACKGROUND_IDLE_MS}, and at
   * most {@link MAX_BACKGROUND_IN_FLIGHT} such calls run at once.
   */
  readonly background?: boolean | undefined;
}

/**
 * The guard's schedule alone: the bound on calls in flight and the shared throttle pause, for any
 * call (one query, or a request of several statements).
 */
interface CallGuard {
  /**
   * Runs `send` when the bound allows; a throttled call (see {@link isThrottle}) is sent again after
   * the pause, and fails as `throttled` when the delays run out. `send` is called once per attempt.
   */
  call<T>(name: string, send: () => Promise<T>, hooks?: CallHooks): Promise<T>;
}

export interface GuardedExecutor {
  run(request: { readonly name: string; readonly dax: string }, hooks?: CallHooks): Promise<TabularResult>;
}

export interface GuardOptions {
  readonly maxInFlight?: number;
  readonly delaysMs?: readonly number[];
  readonly rowCap?: number;
  /** Scales each delay; default: a random factor between 0.8 and 1, so that clients do not retry in step. */
  readonly jitter?: (delayMs: number) => number;
  /** How long the guard must be free of other calls before a background call; default {@link BACKGROUND_IDLE_MS}. */
  readonly backgroundIdleMs?: number;
}

function toError(error: unknown): Error {
  return error instanceof Error ? error : new Error(typeof error === 'string' ? error : JSON.stringify(error));
}

const defaultJitter = (ms: number): number => Math.round(ms * (0.8 + 0.2 * Math.random()));

/** Is this error the service's throttle? Reads the shapes the Rayfin client and the app's executor use. */
export function isThrottle(error: unknown): boolean {
  if (typeof error !== 'object' || error === null) return false;
  const e = error as { status?: unknown; httpStatus?: unknown; code?: unknown; serverErrorCode?: unknown };
  return (
    e.status === 429 ||
    e.httpStatus === 429 ||
    e.code === '429' ||
    e.code === 'TooManyRequests' ||
    e.serverErrorCode === 'TooManyRequests'
  );
}

function retryAfterMs(error: unknown): number | undefined {
  const seconds = (error as { retryAfterSeconds?: unknown }).retryAfterSeconds;
  return typeof seconds === 'number' && Number.isFinite(seconds) && seconds > 0 ? seconds * 1000 : undefined;
}

function checkTable(name: string, value: unknown, rowCap: number): TabularResult {
  if (typeof value !== 'object' || value === null) throw new QueryError('malformed', `query ${name}: the answer is not a table`);
  const { columns, rows, error } = value as { columns?: unknown; rows?: unknown; error?: unknown };
  if (error !== undefined && error !== null) {
    const message = typeof error === 'object' && typeof (error as { message?: unknown }).message === 'string'
      ? (error as { message: string }).message
      : typeof error === 'string' ? error : JSON.stringify(error);
    throw new QueryError('malformed', `query ${name}: the answer carries an error: ${message}`);
  }
  if (!Array.isArray(columns) || !Array.isArray(rows)) throw new QueryError('malformed', `query ${name}: the answer is not a table`);
  if (rows.length >= rowCap) {
    throw new QueryError(
      'truncated',
      `query ${name}: the result has ${rows.length.toLocaleString('en-US')} rows, the row limit; it may be cut short`,
    );
  }
  return value as TabularResult;
}

interface Waiting {
  readonly background: boolean;
  readonly start: () => void;
  readonly signal: AbortSignal | undefined;
  readonly drop: () => void;
}

/** The schedule of each guard, for the requests that share it ({@link requestExecutor}). */
const schedules = new WeakMap<GuardedExecutor, CallGuard>();

/** Wraps an executor in the guard. One guard per app, so that the bound and the throttle pause are shared. */
export function guardExecutor(executor: QueryExecutor, options: GuardOptions = {}): GuardedExecutor {
  const maxInFlight = Math.max(1, options.maxInFlight ?? MAX_IN_FLIGHT);
  const delays = options.delaysMs ?? THROTTLE_DELAYS_MS;
  const rowCap = options.rowCap ?? RESULT_ROW_CAP;
  const jitter = options.jitter ?? defaultJitter;
  const idleMs = Math.max(0, options.backgroundIdleMs ?? BACKGROUND_IDLE_MS);
  const queue: Waiting[] = [];
  // Background calls wait in their own queue, behind every other call.
  const idle: Waiting[] = [];
  let inFlight = 0;
  let foregroundInFlight = 0;
  let backgroundInFlight = 0;
  // The last moment another call was asked for or ended; from the guard's creation, so that the
  // sheets' first queries go first.
  let busyAt = Date.now();
  let resumeAt = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;

  function later(wait: number): void {
    if (timer !== undefined) return;
    timer = setTimeout(() => {
      timer = undefined;
      pump();
    }, wait);
  }

  function pump(): void {
    while (queue.length > 0) {
      const head = queue[0];
      if (head?.signal?.aborted === true) {
        queue.shift();
        head.drop();
        continue;
      }
      if (inFlight >= maxInFlight) return;
      const wait = resumeAt - Date.now();
      if (wait > 0) {
        later(wait);
        return;
      }
      queue.shift();
      inFlight += 1;
      foregroundInFlight += 1;
      busyAt = Date.now();
      head?.start();
    }
    while (idle.length > 0) {
      const head = idle[0];
      if (head?.signal?.aborted === true) {
        idle.shift();
        head.drop();
        continue;
      }
      if (foregroundInFlight > 0 || backgroundInFlight >= MAX_BACKGROUND_IN_FLIGHT || inFlight >= maxInFlight) return;
      const wait = Math.max(resumeAt, busyAt + idleMs) - Date.now();
      if (wait > 0) {
        later(wait);
        return;
      }
      idle.shift();
      inFlight += 1;
      backgroundInFlight += 1;
      head?.start();
    }
  }

  /** A call has ended, one way or another. */
  function release(background: boolean): void {
    inFlight -= 1;
    if (background) {
      backgroundInFlight -= 1;
    } else {
      foregroundInFlight -= 1;
      busyAt = Date.now();
    }
  }

  function enqueue(waiting: Waiting, first: boolean): void {
    const into = waiting.background ? idle : queue;
    if (!waiting.background) busyAt = Date.now();
    if (first) into.unshift(waiting);
    else into.push(waiting);
    pump();
  }

  function call<T>(name: string, send: () => Promise<T>, hooks: CallHooks = {}): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      const cancelled = (): QueryError => new QueryError('cancelled', `query ${name}: cancelled`);
      // Wakes the queue when a waiting call is aborted, so that it is dropped without waiting its turn.
      hooks.signal?.addEventListener('abort', () => pump(), { once: true });
      const background = hooks.background === true;
      const attempt = (retries: number, first: boolean): void => {
        enqueue(
          {
            background,
            signal: hooks.signal,
            drop: () => reject(cancelled()),
            start: () => {
              hooks.onSend?.();
              let answer: Promise<T>;
              try {
                answer = send();
              } catch (error) {
                answer = Promise.reject(toError(error));
              }
              answer.then(
                (value) => {
                  release(background);
                  pump();
                  resolve(value);
                },
                (error: unknown) => {
                  release(background);
                  if (hooks.signal?.aborted === true) {
                    pump();
                    reject(cancelled());
                    return;
                  }
                  if (isThrottle(error) && retries < delays.length) {
                    const delayMs = retryAfterMs(error) ?? jitter(delays[retries] ?? 0);
                    resumeAt = Math.max(resumeAt, Date.now() + delayMs);
                    hooks.onRetry?.({ attempt: retries + 1, delayMs });
                    attempt(retries + 1, true);
                    return;
                  }
                  pump();
                  reject(
                    isThrottle(error)
                      ? new QueryError(
                          'throttled',
                          `query ${name}: the data service is busy and did not answer after ${retries + 1} tries`,
                          { cause: error },
                        )
                      : toError(error),
                  );
                },
              );
            },
          },
          first,
        );
      };
      attempt(0, false);
    });
  }

  const guarded: GuardedExecutor = {
    run: ({ name, dax }, hooks) => call(name, () => executor({ name, dax }), hooks).then((table) => checkTable(name, table, rowCap)),
  };
  schedules.set(guarded, { call });
  return guarded;
}
/** One statement of a request: the query it serves and its text as it would be sent alone. */
export interface RequestStatement {
  readonly name: string;
  /** The statement's text alone, with its own `DEFINE`; also its key in the cache. */
  readonly dax: string;
  /**
   * For a fused query's statement: the members it answers, each with its own query's name and
   * text in the state, its grain and where its columns are (`fused` in `requests.ts`). A
   * transport that cannot send the fused text (fixture mode) answers it from these.
   */
  readonly fused?: { readonly members: readonly FusedStatementMember[] } | undefined;
}

/** One member of a fused statement ({@link RequestStatement.fused}). */
export interface FusedStatementMember {
  readonly name: string;
  /** The member's own query in the state, as it would be sent alone. */
  readonly dax: string;
  /** Its rows are those whose `[@grain]` holds this; absent: every row. */
  readonly grain?: number | undefined;
  /** Each column of its own result, in its order: its name there and in the fused result. */
  readonly columns: readonly (readonly [member: string, fused: string])[];
}

/** One statement's outcome in an answer to a request. */
export type StatementOutcome =
  | { readonly status: 'table'; readonly table: TabularResult }
  | { readonly status: 'error'; readonly error: Error };

/**
 * What a request's transport hands back (`requestAnswer` in `answer.ts` builds it from the
 * connector's split result).
 *
 * - `statements`: one outcome per statement the answer speaks for, in order. A failed statement is
 *   the last; fewer outcomes than statements means the statements after the last were not returned
 *   (the engine evaluates them after a run-time error but sends nothing for them).
 * - `requestFailed`: the answer belongs to no statement (a bind or syntax error in any of them, an
 *   answer that does not fit the layout, an HTTP failure). A throttle arrives this way too, and the
 *   guard retries it.
 */
export type RequestAnswer =
  | { readonly kind: 'statements'; readonly outcomes: readonly StatementOutcome[] }
  | { readonly kind: 'requestFailed'; readonly error: Error };

/**
 * Sends one request (the combined text of `statements` statements) through the app's connector.
 * `parts` are the statements combined, in order (`statements` is their number).
 */
export type RequestTransport = (request: {
  readonly name: string;
  readonly dax: string;
  readonly statements: number;
  readonly parts: readonly RequestStatement[];
}) => Promise<RequestAnswer>;

/** One call the request layer made, for tests and measurements. */
export interface RequestCall {
  readonly request: string;
  /** The names of the statements sent, in order. */
  readonly statements: readonly string[];
  /** Sent alone because the request's answer did not return it. */
  readonly alone: boolean;
}

export interface RequestOptions {
  /**
   * Combines statements' texts into one request's text, in the order given. Any subset of a
   * request's statements should combine (the planner's rule), so that the cache can leave some out. The
   * default joins them with a newline, which is right only for statements without a `DEFINE`; a
   * generated request module supplies its own (`combine`, pooling the measures). A `CombineError`
   * from it splits the request; any other error leaves `run`, and no statement is sent.
   */
  readonly combine?: (texts: readonly string[]) => string;
  readonly rowCap?: number;
  /** The tables answered so far, by statement text. One per model; shared between requests. */
  readonly cache?: Map<string, TabularResult>;
  readonly onCall?: (call: RequestCall) => void;
}

export interface RequestExecutor {
  /**
   * Issues a request: the statements in the cache are answered from it, those already in flight
   * (in another request or alone) wait for that call, and the rest go in one call through the
   * guard. Returns one promise per statement, in order: its table, or its own error (a guard's
   * refusal as `refused`, a table at the row cap as `truncated`). A statement the answer did not
   * return, or every statement of a request that failed as a whole, is issued again alone, once.
   * If the statements cannot be combined, each half of them is issued as a request of its own, and so
   * on down to one statement, which goes as it is.
   */
  run(request: { readonly name: string; readonly statements: readonly RequestStatement[] }, hooks?: CallHooks): Promise<TabularResult>[];
}

interface Deferred {
  readonly statement: RequestStatement;
  readonly promise: Promise<TabularResult>;
  readonly resolve: (table: TabularResult) => void;
  readonly reject: (error: Error) => void;
}

function deferred(statement: RequestStatement): Deferred {
  let resolve!: (table: TabularResult) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<TabularResult>((ok, fail) => {
    resolve = ok;
    reject = fail;
  });
  // A sheet that has gone away leaves its promise unobserved; its failure is not the page's.
  promise.catch(() => undefined);
  return { statement, promise, resolve, reject };
}

/**
 * The data layer's side of requests (several `EVALUATE`s in one call; `docs/spikes/fusion.md`,
 * "Requests"). `guarded` is the app's one guard ({@link guardExecutor}), so that requests and single
 * queries share the bound on calls in flight and the throttle pause; a request is one call against both.
 *
 * @throws TypeError when `guarded` was not made by {@link guardExecutor}.
 */
export function requestExecutor(guarded: GuardedExecutor, transport: RequestTransport, options: RequestOptions = {}): RequestExecutor {
  const schedule = schedules.get(guarded);
  if (schedule === undefined) throw new TypeError('requestExecutor needs a guard made by guardExecutor');
  const guard: CallGuard = schedule;
  const combine = options.combine ?? ((texts: readonly string[]) => texts.join('\n'));
  const rowCap = options.rowCap ?? RESULT_ROW_CAP;
  const cache = options.cache ?? new Map<string, TabularResult>();
  const inFlight = new Map<string, Promise<TabularResult>>();

  function settle(d: Deferred, outcome: StatementOutcome): void {
    inFlight.delete(d.statement.dax);
    if (outcome.status === 'error') {
      d.reject(outcome.error);
      return;
    }
    try {
      const table = checkTable(d.statement.name, outcome.table, rowCap);
      cache.set(d.statement.dax, table);
      d.resolve(table);
    } catch (error) {
      d.reject(toError(error));
    }
  }

  function fail(d: Deferred, error: unknown): void {
    inFlight.delete(d.statement.dax);
    d.reject(toError(error));
  }

  function send(name: string, pending: readonly Deferred[], alone: boolean, hooks: CallHooks | undefined): void {
    const statements = pending.map((d) => d.statement);
    let dax: string;
    try {
      dax = statements.length === 1 ? (statements[0] as RequestStatement).dax : combine(statements.map((s) => s.dax));
    } catch (error) {
      if (!(error instanceof CombineError)) throw error;
      // In halves rather than one by one: two conflicting statements cost a few calls, not one each.
      const half = Math.ceil(pending.length / 2);
      send(name, pending.slice(0, half), false, hooks);
      send(name, pending.slice(half), false, hooks);
      return;
    }
    const answer = guard.call(
      name,
      async () => {
        options.onCall?.({ request: name, statements: statements.map((s) => s.name), alone });
        const got = await transport({ name, dax, statements: statements.length, parts: statements });
        // A throttle fails the request as a whole: the guard waits and sends it again.
        if (got.kind === 'requestFailed' && isThrottle(got.error)) throw got.error;
        return got;
      },
      hooks,
    );
    answer.then(
      (got) => {
        if (got.kind === 'statements' && got.outcomes.length <= pending.length) {
          pending.forEach((d, i) => {
            const outcome = got.outcomes[i];
            if (outcome !== undefined) settle(d, outcome);
            else if (alone) fail(d, new QueryError('malformed', `query ${d.statement.name}: the answer holds no result set`));
            else send(d.statement.name, [d], true, hooks);
          });
          return;
        }
        const error =
          got.kind === 'requestFailed'
            ? got.error
            : new QueryError('malformed', `request ${name}: the answer holds ${got.outcomes.length} result sets for ${pending.length} statements`);
        if (alone || pending.length === 1) pending.forEach((d) => fail(d, error));
        else for (const d of pending) send(d.statement.name, [d], true, hooks);
      },
      (error: unknown) => {
        // Throttled after every retry, or cancelled: sending each statement alone would only add calls.
        const retryAlone = !alone && pending.length > 1 && !(error instanceof QueryError);
        if (retryAlone) for (const d of pending) send(d.statement.name, [d], true, hooks);
        else pending.forEach((d) => fail(d, error));
      },
    );
  }

  return {
    run(request, hooks) {
      const pending: Deferred[] = [];
      const promises = request.statements.map((statement) => {
        const cached = cache.get(statement.dax);
        if (cached !== undefined) return Promise.resolve(cached);
        const shared = inFlight.get(statement.dax);
        if (shared !== undefined) return shared;
        const d = deferred(statement);
        inFlight.set(statement.dax, d.promise);
        pending.push(d);
        return d.promise;
      });
      if (pending.length > 0) send(request.name, pending, false, hooks);
      return promises;
    },
  };
}