/**
 * Fused queries and requests, as a generated app holds them (`docs/spikes/fusion.md`, "The
 * contract for the app" and "The contract for the library and the generated modules"):
 *
 * - a fused query module (`defineFused`) answers several sheets of one dashboard with one query
 *   in the states its variants fuse; each member reads its rows (`[@grain]`) and its columns
 *   from the result, under its own names, so that its chart is the same fused or not;
 * - a request module (`defineRequest`) lists what a dashboard sends together: worksheet modules
 *   and fused modules, each contributing the statements it has in a state;
 * - the scheduler (`requestScheduler`, which `QueryProvider` builds from its `requests`) collects
 *   the queries the sheets want at one moment and sends each as a statement of the request that
 *   holds it, through the kit's request layer (`requestExecutor`): only the statements not in the
 *   session's cache, combined by the planner's rule (`combine`), each sheet failing alone when its
 *   statement fails.
 */

import { combine } from './dax/combine.js';
import type { State } from './dax/contract.js';
import type { DaxQuery } from './dax/fragment.js';
import { oversized, valuesOf, type ModuleInputs, type ValuesOf } from './dax/module.js';
import { RenderError } from './dax/render.js';
import {
  QueryError,
  requestExecutor,
  type CallHooks,
  type FusedStatementMember,
  type GuardedExecutor,
  type QueryExecutor,
  type RequestAnswer,
  type RequestCall,
  type RequestStatement,
  type RequestTransport,
  type StatementOutcome,
} from './executor.js';
import type { QueryDefinition, TabularResult } from './query.js';
import { InputValueError, type StoreInput } from './state/inputs.js';
import { markStage } from './timing.js';

/** Any query module, whatever its rows. */
export type AnyQuery = QueryDefinition<never, unknown, unknown>;

/** The column of a fused result that says which grain a row is at. */
export const GRAIN_COLUMN = '[@grain]';

/** One sheet a fused query answers, in the states of one variant. */
export interface FusedMember {
  readonly query: AnyQuery;
  /** Its rows are those whose `[@grain]` holds this; absent: every row of the result. */
  readonly grain?: number | undefined;
  /** Each column of its own result, in its order: its name there and in the fused result (names without brackets). */
  readonly columns: readonly (readonly [member: string, fused: string])[];
}

/** A fused module's query for some values, or that its members each send their own. */
export type FusedRendering =
  | { readonly kind: 'fused'; readonly text: string; readonly members: readonly FusedMember[] }
  | { readonly kind: 'unfused' };

/** The fused query (a `dax` text) and the members it answers. */
export function fused(query: DaxQuery, members: readonly FusedMember[]): FusedRendering {
  return { kind: 'fused', text: query.text, members };
}

/** The members do not share a query in these states: each sends its own. */
export function unfused(): FusedRendering {
  return { kind: 'unfused' };
}

export interface FusedSpec<I extends ModuleInputs> {
  readonly name: string;
  /** Every member, in the plan's order: those that send their own query when the group is unfused. */
  readonly members: readonly AnyQuery[];
  /** The inputs any member reads, by the key `query` names them with. */
  readonly inputs: I;
  readonly query: (values: ValuesOf<I>) => FusedRendering;
}

export interface FusedDefinition {
  readonly kind: 'fused';
  readonly name: string;
  readonly members: readonly AnyQuery[];
  readonly inputs: readonly StoreInput[];
  /** The group's query for a state (values by input id), or for the store's values when none is given. */
  render(state?: State): FusedRendering;
}

function checkFused(name: string, rendering: unknown): FusedRendering {
  const r = rendering as Partial<FusedRendering> | null | undefined;
  if (r !== null && typeof r === 'object' && (r.kind === 'unfused' || (r.kind === 'fused' && typeof r.text === 'string' && Array.isArray(r.members)))) {
    return r as FusedRendering;
  }
  throw new RenderError(`fused query ${name}: the query function returned neither fused(...) nor unfused()`);
}

/**
 * A fused query module. Past the filter size bound every member's own module is unserved, so
 * none is fused (the planner's rule): such a state is unfused before `query` runs.
 */
export function defineFused<I extends ModuleInputs>(spec: FusedSpec<I>): FusedDefinition {
  return {
    kind: 'fused',
    name: spec.name,
    members: spec.members,
    inputs: Object.freeze(Object.values(spec.inputs)),
    render(state?: State): FusedRendering {
      const values = valuesOf(spec.inputs, state);
      if (oversized(spec.inputs, values) !== undefined) return unfused();
      return checkFused(spec.name, spec.query(values));
    },
  };
}

/** What contributes statements to a request: a sheet's own query module, or a fused one. */
export type RequestIssuer = AnyQuery | FusedDefinition;

export interface RequestSpec {
  readonly name: string;
  /** In order: those whose statements can raise an error at query time last. */
  readonly issuers: readonly RequestIssuer[];
}

export interface RequestDefinition {
  readonly name: string;
  readonly issuers: readonly RequestIssuer[];
  /**
   * The statements the request issues in a state (or the store's), in order: each issuer's own
   * query (none where its module is unserved), a fused module's query where it fuses and each
   * member's own where it does not.
   * @throws {RenderError} where a module has no variant for the state.
   */
  statements(state?: State): RequestStatement[];
  /** The request's text in a state: its statements combined (`combine`); `undefined` when it issues none. */
  text(state?: State): string | undefined;
}

const isFused = (issuer: RequestIssuer): issuer is FusedDefinition => (issuer as Partial<FusedDefinition>).kind === 'fused';

/**
 * Statements' texts combined by the planner's rule (`combine`), each as its module gives it: the
 * planner's texts, as a static module's `.dax` file and a rendered module's text, end with a line
 * break, and one statement alone is the request's text unchanged, its line break included.
 */
export function combineStatements(texts: readonly string[]): string {
  return combine(texts).text;
}

/** A query module's own text in a state; `undefined` where it is unserved, or where the store holds a refused default it reads (the sheet then reports it alone). */
function ownText(query: AnyQuery, state: State | undefined): string | undefined {
  if (query.render === undefined) return query.text;
  let rendering;
  try {
    rendering = query.render(state);
  } catch (error) {
    if (error instanceof InputValueError) return undefined;
    throw error;
  }
  return rendering.kind === 'query' ? rendering.text : undefined;
}

/** A fused group's rendering; unfused where the store holds a refused default it reads, so that its other members are still sent. */
function fusedRendering(issuer: FusedDefinition, state: State | undefined): FusedRendering {
  try {
    return issuer.render(state);
  } catch (error) {
    if (error instanceof InputValueError) return { kind: 'unfused' };
    throw error;
  }
}

/** A request module: what one dashboard sends together. */
export function defineRequest(spec: RequestSpec): RequestDefinition {
  const statements = (state?: State): RequestStatement[] => {
    const out: RequestStatement[] = [];
    const own = (query: AnyQuery): void => {
      const dax = ownText(query, state);
      if (dax !== undefined) out.push({ name: query.name, dax });
    };
    for (const issuer of spec.issuers) {
      if (!isFused(issuer)) {
        own(issuer);
        continue;
      }
      const rendering = fusedRendering(issuer, state);
      if (rendering.kind === 'unfused') {
        for (const m of issuer.members) own(m);
        continue;
      }
      const members = rendering.members.map((m): FusedStatementMember => {
        const dax = ownText(m.query, state);
        if (dax === undefined) throw new RenderError(`fused query ${issuer.name}: its member ${m.query.name} is unserved in a state the group answers it in`);
        return { name: m.query.name, dax, grain: m.grain, columns: m.columns };
      });
      out.push({ name: issuer.name, dax: rendering.text, fused: { members } });
    }
    return out;
  };
  return {
    name: spec.name,
    issuers: spec.issuers,
    statements,
    text(state?: State): string | undefined {
      const all = statements(state);
      return all.length === 0 ? undefined : combineStatements(all.map((s) => s.dax));
    },
  };
}

const bracketed = (name: string): string => `[${name}]`;

/**
 * A member's rows and columns out of its fused statement's result: the rows at its grain, its
 * columns in its own order under its own names, nothing else reordered.
 * @throws {QueryError} (`malformed`) when the result lacks a column the member reads.
 */
export function sliceFused(table: TabularResult, member: Pick<FusedStatementMember, 'name' | 'grain' | 'columns'>, statement: string): TabularResult {
  // The query endpoint names columns only in rows: an empty result has none to read.
  if (table.rows.length === 0 && table.columns.length === 0) return table;
  const index = (name: string): number => {
    const i = table.columns.findIndex((c) => c.name === name);
    if (i < 0) throw new QueryError('malformed', `fused query ${statement}: the result has no column ${name} for ${member.name}`);
    return i;
  };
  const picks = member.columns.map(([, f]) => index(bracketed(f)));
  const grain = member.grain === undefined ? undefined : index(GRAIN_COLUMN);
  const rows = table.rows.filter((row) => grain === undefined || Number(row[grain]) === member.grain);
  return {
    columns: member.columns.map(([m]) => ({ name: bracketed(m) })),
    rows: rows.map((row) => picks.map((i) => row[i])),
  };
}

/**
 * A request's answer from an executor that runs one query at a time: fixture mode, and the gate
 * harness's live mode. The statements are sent together, as the page would send separate queries,
 * so that a request is not timed as the sum of its statements.
 */
export function statementTransport(executor: QueryExecutor): RequestTransport {
  return async ({ parts }): Promise<RequestAnswer> => {
    const settled = await Promise.allSettled(
      parts.map((part) => (part.fused === undefined ? executor({ name: part.name, dax: part.dax }) : fusedFromMembers(executor, part.name, part.fused.members))),
    );
    const outcomes: StatementOutcome[] = [];
    for (const result of settled) {
      if (result.status === 'fulfilled') {
        outcomes.push({ status: 'table', table: result.value });
        continue;
      }
      // As the engine does: a statement's error is the last outcome; those after it are not returned.
      const error: unknown = result.reason;
      outcomes.push({ status: 'error', error: error instanceof Error ? error : new Error(String(error)) });
      break;
    }
    return { kind: 'statements', outcomes };
  };
}

/**
 * A fused statement's result made from its members' own answers, for an executor that cannot run
 * the fused text: the members at one grain share its rows (the fused query gives each exactly the
 * rows its own query gives), joined on the columns they share.
 * @throws {Error} naming the fused query when the members at one grain answer different rows.
 */
async function fusedFromMembers(executor: QueryExecutor, name: string, members: readonly FusedStatementMember[]): Promise<TabularResult> {
  const tables = await Promise.all(members.map((m) => executor({ name: m.name, dax: m.dax })));
  const fusedColumns: string[] = [];
  for (const m of members) for (const [, f] of m.columns) if (!fusedColumns.includes(f)) fusedColumns.push(f);
  const rows: unknown[][] = [];
  const grains = [...new Set(members.map((m) => m.grain))];
  for (const grain of grains) {
    const where = `at grain ${grain ?? 'all'}`;
    let at: unknown[][] | undefined;
    const filled = new Set<number>();
    for (const [i, m] of members.entries()) {
      if (m.grain !== grain) continue;
      const mine = m.columns.map(([, f]) => fusedColumns.indexOf(f));
      const own = sliceFused(tables[i] as TabularResult, { name: m.name, columns: m.columns.map(([c]) => [c, c]) }, name).rows.map((row) => {
        const out = new Array<unknown>(fusedColumns.length).fill(null);
        mine.forEach((c, j) => {
          out[c] = row[j];
        });
        return out;
      });
      if (at === undefined) {
        at = own;
      } else {
        if (own.length !== at.length) throw new Error(`fused query ${name}: its members ${where} answer ${at.length} and ${own.length} rows`);
        const shared = mine.filter((c) => filled.has(c));
        const key = (row: readonly unknown[]): string => JSON.stringify(shared.map((c) => row[c] ?? null));
        const open = new Map<string, unknown[][]>();
        for (const row of at) open.set(key(row), [...(open.get(key(row)) ?? []), row]);
        for (const row of own) {
          const into = open.get(key(row))?.shift();
          if (into === undefined) throw new Error(`fused query ${name}: ${m.name} answers a row the other members ${where} do not`);
          for (const c of mine) into[c] = row[c];
        }
      }
      for (const c of mine) filled.add(c);
    }
    for (const row of at ?? []) rows.push(grain === undefined ? row : [...row, grain]);
  }
  const columns = fusedColumns.map((f) => ({ name: bracketed(f) }));
  if (grains.some((g) => g !== undefined)) columns.push({ name: GRAIN_COLUMN });
  return { columns, rows };
}

export interface RequestSchedulerOptions {
  /** How long the scheduler collects the queries sheets want before it sends them; default {@link REQUEST_BATCH_MS}. */
  readonly batchMs?: number | undefined;
  /** Each call made, for tests and measurements. */
  readonly onCall?: ((call: RequestCall) => void) | undefined;
}

/** How long the queries sheets want at one moment are collected into requests. */
export const REQUEST_BATCH_MS = 16;

export interface RequestScheduler {
  /** Whether a request module holds the query (`want` sends any query, alone when none does). */
  holds(name: string): boolean;
  /**
   * The rows `query` draws for `text` (its own query in the store's state): from the statement of
   * a request that holds it in that state (its own, or its slice of a fused one), sent with the
   * other queries wanted at the same moment; alone when no request holds it.
   */
  want(query: AnyQuery, text: string, hooks?: CallHooks): Promise<TabularResult>;
}

interface Want {
  readonly query: AnyQuery;
  readonly text: string;
  readonly hooks: CallHooks;
  readonly resolve: (table: TabularResult) => void;
  readonly reject: (error: unknown) => void;
}

interface Match {
  readonly statement: RequestStatement;
  readonly member?: FusedStatementMember | undefined;
}

/**
 * The data layer's requests for the app's request modules. `guarded` is the app's one guard
 * (`guardExecutor`): requests and single queries share its bound and throttle pause.
 */
export function requestScheduler(
  guarded: GuardedExecutor,
  modules: readonly RequestDefinition[],
  transport: RequestTransport,
  options: RequestSchedulerOptions = {},
): RequestScheduler {
  const executor = requestExecutor(guarded, transport, {
    combine: combineStatements,
    onCall: (call) => {
      markStage('request', call.request, 'sent');
      options.onCall?.(call);
    },
  });
  const batchMs = Math.max(0, options.batchMs ?? REQUEST_BATCH_MS);
  const holders = new Map<string, RequestDefinition[]>();
  for (const request of modules) {
    for (const issuer of request.issuers) {
      for (const query of isFused(issuer) ? issuer.members : [issuer]) {
        const list = holders.get(query.name) ?? [];
        if (!list.includes(request)) list.push(request);
        holders.set(query.name, list);
      }
    }
  }
  let pending: Want[] = [];
  let timer: ReturnType<typeof setTimeout> | undefined;

  function deliver(want: Want, answer: Promise<TabularResult>, member: FusedStatementMember | undefined, statement: string): void {
    answer.then(
      (table) => {
        try {
          want.resolve(member === undefined ? table : sliceFused(table, member, statement));
        } catch (error) {
          want.reject(error);
        }
      },
      (error: unknown) => {
        // The sheets that first asked for the call have gone, and it was dropped; this one joined it and still waits: it asks again.
        if (error instanceof QueryError && error.kind === 'cancelled' && want.hooks.signal?.aborted !== true) {
          pending.push(want);
          timer ??= setTimeout(flush, batchMs);
        } else want.reject(error);
      },
    );
  }

  function alone(want: Want): void {
    const [answer] = executor.run({ name: want.query.name, statements: [{ name: want.query.name, dax: want.text }] }, want.hooks);
    if (answer !== undefined) deliver(want, answer, undefined, want.query.name);
  }

  /** One call's hooks for the wants it serves: each sheet hears its send and retries; it is dropped only when every sheet has gone. */
  function sharedHooks(wants: readonly Want[]): CallHooks {
    const abort = new AbortController();
    let open = wants.length;
    for (const w of wants) {
      const signal = w.hooks.signal;
      if (signal === undefined) continue;
      const gone = (): void => {
        open -= 1;
        if (open === 0) abort.abort();
      };
      if (signal.aborted) gone();
      else signal.addEventListener('abort', gone, { once: true });
    }
    return {
      signal: abort.signal,
      onSend: () => {
        for (const w of wants) w.hooks.onSend?.();
      },
      onRetry: (retry) => {
        for (const w of wants) w.hooks.onRetry?.(retry);
      },
    };
  }

  function flush(): void {
    timer = undefined;
    let wants = pending;
    pending = [];
    const rendered = new Map<RequestDefinition, readonly RequestStatement[]>();
    const statementsOf = (request: RequestDefinition): readonly RequestStatement[] => {
      let out = rendered.get(request);
      if (out === undefined) {
        try {
          out = request.statements();
        } catch {
          // A request that cannot render the store's state serves no one: its sheets query alone and show their own outcome.
          out = [];
        }
        rendered.set(request, out);
      }
      return out;
    };
    const matchIn = (request: RequestDefinition, want: Want): Match | undefined => {
      for (const statement of statementsOf(request)) {
        if (statement.fused === undefined) {
          if (statement.name === want.query.name && statement.dax === want.text) return { statement };
          continue;
        }
        const member = statement.fused.members.find((m) => m.name === want.query.name && m.dax === want.text);
        if (member !== undefined) return { statement, member };
      }
      return undefined;
    };
    while (wants.length > 0) {
      let best: { readonly request: RequestDefinition; readonly matches: Map<Want, Match> } | undefined;
      for (const request of modules) {
        const matches = new Map<Want, Match>();
        for (const want of wants) {
          if (!(holders.get(want.query.name) ?? []).includes(request)) continue;
          const match = matchIn(request, want);
          if (match !== undefined) matches.set(want, match);
        }
        if (matches.size > (best?.matches.size ?? 0)) best = { request, matches };
      }
      if (best === undefined) break;
      const { request, matches } = best;
      const used = new Set([...matches.values()].map((m) => m.statement));
      const statements = statementsOf(request).filter((s) => used.has(s));
      const answers = executor.run({ name: request.name, statements }, sharedHooks([...matches.keys()]));
      const fusedWants = new Map<RequestStatement, Want[]>();
      for (const [want, match] of matches) {
        const answer = answers[statements.indexOf(match.statement)];
        if (answer === undefined) continue;
        if (match.member === undefined) deliver(want, answer, undefined, match.statement.name);
        else fusedWants.set(match.statement, [...(fusedWants.get(match.statement) ?? []), want]);
      }
      for (const [statement, members] of fusedWants) {
        const answer = answers[statements.indexOf(statement)] as Promise<TabularResult>;
        answer.then(
          (table) => {
            for (const want of members) deliver(want, Promise.resolve(table), matches.get(want)?.member, statement.name);
          },
          // A fused statement's failure is not its members': each is sent again with its own text,
          // together in one request, and draws or fails alone.
          () => apart(request.name, members),
        );
      }
      wants = wants.filter((w) => !matches.has(w));
    }
    for (const want of wants) alone(want);
  }

  function apart(name: string, members: readonly Want[]): void {
    const answers = executor.run({ name, statements: members.map((w) => ({ name: w.query.name, dax: w.text })) }, sharedHooks(members));
    members.forEach((want, i) => {
      const answer = answers[i];
      if (answer !== undefined) deliver(want, answer, undefined, want.query.name);
    });
  }

  return {
    holds: (name) => holders.has(name),
    want(query, text, hooks = {}) {
      return new Promise<TabularResult>((resolve, reject) => {
        const want: Want = { query, text, hooks, resolve, reject };
        if (!holders.has(query.name)) {
          alone(want);
          return;
        }
        pending.push(want);
        timer ??= setTimeout(flush, batchMs);
      });
    },
  };
}
