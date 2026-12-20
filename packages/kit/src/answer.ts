/**
 * Reads the semantic-model connector's Arrow answer whole, before the Rayfin package decodes it.
 *
 * `executeDaxQueries` answers with HTTP 200 and one or more Arrow IPC streams: one per result set,
 * and an error rowset (`ErrorCode`, `ErrorMessage`, …) as a stream of its own when the query fails
 * (Learn: "Datasets - Execute Dax Queries", "Response Format"). A query that raises `ERROR(…)` (a
 * guard that refuses) sends its result's schema with no rows and then the error rowset; a query
 * that fails part way sends the rows it had produced and then the error rowset. The kit reads
 * every stream itself, so that an error anywhere in the answer reaches the app as an error.
 *
 * {@link wholeAnswers} wraps the app's connector runtimes so that every Arrow answer is read to its
 * end first: an answer that carries an error rowset anywhere, or more than one result set, or none,
 * becomes the connector's own error envelope, which the package then reports as `status: 'error'`.
 * An answer of exactly one result set is handed on unchanged and decoded by the package as before.
 *
 * A request of several `EVALUATE` statements answers with one stream per statement, in order. With
 * `wholeAnswers(runtimes, { split: true })` such an answer is split by statement
 * ({@link splitArrowAnswer}): each statement's table is handed to the package as if it had been
 * the only one, a runtime error belongs to the statement whose schema it follows and the
 * statements after it are reported as not run (the engine evaluates them but returns nothing for them;
 * the request layer issues them again alone), and an error before the first stream (the engine binds
 * every statement before it runs any: a syntax error or an unknown column) fails them all.
 * The error's line is not used: a syntax error is reported on the next statement's line.
 */

import { CompressionType, Message, MessageHeader, MessageReader, RecordBatchReader, compressionRegistry, type Schema } from 'apache-arrow';
import { compress, decompress } from 'lz4js';

import { QUERY_REFUSED, QueryError, queryFailure, type RequestAnswer, type StatementOutcome } from './executor.js';
import type { TabularResult } from './query.js';

export { QUERY_REFUSED };

/** Analysis Services' code for an error the query raised itself with `ERROR(…)`. */
const USER_ERROR = '3241804130';

/** The columns that make a stream Analysis Services' error rowset (as the Rayfin package reads it). */
const ERROR_COLUMNS = ['ErrorCode', 'ErrorMessage', 'ErrorDescription'] as const;

/** What an Arrow answer holds, read to its end. */
export type ArrowAnswer =
  | { readonly kind: 'table' }
  | {
      readonly kind: 'error';
      /** The query raised the error itself with `ERROR(…)`: a guard that refuses. */
      readonly refused: boolean;
      /** The engine's message without its markup; for a refusal, the text the query gave `ERROR`. */
      readonly message: string;
      /** The engine's error code, when the answer carries one. */
      readonly code?: string;
      /** Rows of result sets that came before the error. */
      readonly rowsBefore: number;
    };

function isErrorSchema(schema: Schema): boolean {
  const names = new Set(schema.fields.map((f) => f.name));
  return ERROR_COLUMNS.every((c) => names.has(c));
}

function text(value: unknown): string | undefined {
  const s = typeof value === 'string' ? value : typeof value === 'number' || typeof value === 'bigint' ? value.toString() : undefined;
  return s !== undefined && s.length > 0 ? s : undefined;
}

/** The text a query gave `ERROR`, from the engine's `Query (5, 45) <ccon>…</ccon>`; else the message without markup. */
function cleanMessage(raw: string, refused: boolean): string {
  const quoted = /<ccon>([\s\S]*?)<\/ccon>/i.exec(raw);
  if (refused && quoted?.[1] !== undefined) return quoted[1];
  return raw.replace(/(?:<\/?crlf>)+/gi, '\n').replace(/<\/?(?:ccon|pii|oii|ii)>/gi, '');
}

/**
 * Power BI compresses an answer's record batches with LZ4 frames; apache-arrow has the registry
 * but no codec. Registered on first use (as the connector package does on load) unless one is.
 */
function lz4(): void {
  if (compressionRegistry.get(CompressionType.LZ4_FRAME) === null) {
    compressionRegistry.set(CompressionType.LZ4_FRAME, { decode: decompress, encode: compress });
  }
}

/** The first row of the first error rowset, decoded. Only read on the error path. */
function errorRow(bytes: Uint8Array): Record<string, unknown> {
  lz4();
  for (const reader of RecordBatchReader.readAll(bytes)) {
    const batches = reader.readAll();
    if (!isErrorSchema(reader.schema)) continue;
    for (const batch of batches) {
      const row: Record<string, unknown> | undefined = batch.get(0)?.toJSON();
      if (row !== undefined) return row;
    }
    return {};
  }
  return {};
}

/**
 * Reads an Arrow answer to its end without decoding its record batches: only the message headers
 * are parsed and every body is skipped, so an answer of one result set costs a pass over its headers.
 */
export function readArrowAnswer(answer: Uint8Array | ArrayBuffer): ArrowAnswer {
  const bytes = answer instanceof Uint8Array ? answer : new Uint8Array(answer);
  const reader = new MessageReader(bytes);
  let tables = 0;
  let rows = 0;
  let error = false;
  let ended = true;
  for (;;) {
    const next = reader.next();
    if (next.done === true) {
      // A stream ends with its end-of-stream marker; two ends in a row are the end of the answer.
      if (ended) break;
      ended = true;
      continue;
    }
    ended = false;
    const message = next.value;
    if (message.headerType === MessageHeader.Schema) {
      if (isErrorSchema(message.header() as Schema)) error = true;
      else tables += 1;
    } else if (message.headerType === MessageHeader.RecordBatch && !error) {
      rows += Number((message.header() as { length: number | bigint }).length);
    }
    reader.readMessageBody(message.bodyLength);
    if (error) break;
  }
  if (error) {
    const row = errorRow(bytes);
    const code = text(row['ErrorCode']);
    const refused = code === USER_ERROR;
    const raw = text(row['ErrorMessage']) ?? 'unknown error';
    return { kind: 'error', refused, message: cleanMessage(raw, refused), ...(code !== undefined ? { code } : {}), rowsBefore: rows };
  }
  if (tables === 1) return { kind: 'table' };
  return {
    kind: 'error',
    refused: false,
    message: tables === 0 ? 'the answer holds no result set' : `the answer holds ${tables} result sets; the query has one`,
    rowsBefore: rows,
  };
}

/**
 * The error code of a statement whose table the answer did not return because one before it failed.
 * The engine evaluated it (measured through the Arrow endpoint: a heavy statement took as long after
 * an `ERROR` as alone); only its table is not sent, so it must be issued again alone.
 */
export const STATEMENT_NOT_RUN = 'notRun';

/** One statement's part of an answer to several `EVALUATE`s, by {@link splitArrowAnswer}. */
export type StatementAnswer =
  | {
      readonly kind: 'table';
      /** The statement's own result set: an answer of one stream, which the Rayfin package decodes as it would alone. */
      readonly answer: Uint8Array;
      readonly rows: number;
    }
  | {
      readonly kind: 'error';
      readonly refused: boolean;
      readonly message: string;
      readonly code?: string;
      /** Rows of this statement's result set that came before its error (a statement failing part way). */
      readonly rowsBefore: number;
      /**
       * The request failed before any statement ran (the engine binds every statement first: a syntax
       * error, or a column that does not exist, in any of them). Every statement carries the same error;
       * the position in the message is not a reliable pointer to the statement (a syntax error is
       * reported where the parser stopped, which can be the next statement).
       */
      readonly request: boolean;
    }
  | { readonly kind: 'notRun' };

interface Stream {
  readonly start: number;
  readonly end: number;
  readonly error: boolean;
  readonly rows: number;
}

/** The Arrow IPC streams of an answer, by byte range: the framing is walked and only message headers are decoded. */
function arrowStreams(bytes: Uint8Array): Stream[] {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const streams: Stream[] = [];
  let open: { start: number; error: boolean; rows: number } | undefined;
  const close = (end: number): void => {
    if (open !== undefined) streams.push({ ...open, end });
    open = undefined;
  };
  let at = 0;
  while (at + 4 <= bytes.byteLength) {
    let length = view.getInt32(at, true);
    let prefix = 4;
    if (length === -1) {
      if (at + 8 > bytes.byteLength) throw new Error(`the answer ends inside a message at byte ${at}`);
      length = view.getInt32(at + 4, true);
      prefix = 8;
    }
    if (length === 0) {
      at += prefix;
      close(at);
      continue;
    }
    if (length < 0 || at + prefix + length > bytes.byteLength) throw new Error(`the answer ends inside a message at byte ${at}`);
    const message = Message.decode(bytes.subarray(at + prefix, at + prefix + length));
    const end = at + prefix + length + message.bodyLength;
    if (end > bytes.byteLength) throw new Error(`the answer ends inside a message body at byte ${at}`);
    if (message.headerType === MessageHeader.Schema) {
      close(at);
      open = { start: at, error: isErrorSchema(message.header() as Schema), rows: 0 };
    } else if (message.headerType === MessageHeader.RecordBatch && open !== undefined) {
      open.rows += Number((message.header() as { length: number | bigint }).length);
    }
    at = end;
  }
  close(at);
  return streams;
}

function statementError(bytes: Uint8Array, stream: Stream, rowsBefore: number, request: boolean): StatementAnswer {
  const row = errorRow(bytes.subarray(stream.start, stream.end));
  const code = text(row['ErrorCode']);
  const refused = code === USER_ERROR;
  const raw = text(row['ErrorMessage']) ?? 'unknown error';
  return { kind: 'error', refused, message: cleanMessage(raw, refused), ...(code !== undefined ? { code } : {}), rowsBefore, request };
}

/**
 * Splits the answer to a request of `statements` `EVALUATE`s into one part per statement, in order.
 *
 * Analysis Services answers several `EVALUATE`s with one Arrow stream per statement, in order, and
 * stops at the first that fails: it sends that statement's schema (and any rows it had produced) and
 * then the error rowset, and nothing for the statements after it. So an error rowset after a result
 * set belongs to the statement of that result set, and the statements after it are not returned (the
 * engine evaluates them, but sends nothing for them). An error
 * rowset before any result set is the request's: the engine binds every statement before it runs any,
 * so a syntax error or an unknown column in any statement fails them all. Measured on the deployed
 * connector (`docs/spikes/connector-path.md`, "Several statements in one request").
 *
 * An answer that does not fit that layout (a different number of result sets, a stream after an
 * error) gives every statement a `malformed` request error rather than a guess.
 */
export function splitArrowAnswer(answer: Uint8Array | ArrayBuffer, statements: number): StatementAnswer[] {
  const bytes = answer instanceof Uint8Array ? answer : new Uint8Array(answer);
  const malformed = (message: string): StatementAnswer[] =>
    Array.from({ length: statements }, () => ({ kind: 'error', refused: false, message, code: 'malformed', rowsBefore: 0, request: true }) as const);
  let streams: Stream[];
  try {
    streams = arrowStreams(bytes);
  } catch (e) {
    return malformed(e instanceof Error ? e.message : String(e));
  }
  const failed = streams.findIndex((s) => s.error);
  if (failed === 0) {
    const error = statementError(bytes, streams[0] as Stream, 0, true);
    return Array.from({ length: statements }, () => error);
  }
  const tables = failed === -1 ? streams : streams.slice(0, failed);
  if (failed !== -1 && failed !== streams.length - 1) return malformed('the answer has a stream after its error');
  if (failed === -1 ? tables.length !== statements : tables.length > statements) {
    return malformed(`the answer holds ${tables.length} result sets for ${statements} statements`);
  }
  const parts: StatementAnswer[] = tables.map((s) => ({ kind: 'table', answer: bytes.subarray(s.start, s.end), rows: s.rows }));
  if (failed !== -1) {
    const last = tables.length - 1;
    parts[last] = statementError(bytes, streams[failed] as Stream, (tables[last] as Stream).rows, false);
  }
  while (parts.length < statements) parts.push({ kind: 'notRun' });
  return parts;
}

/** The connector's error envelope (its JSON wire shape), which its `toQueryResult` reports as an error. */
function errorEnvelope(answer: Extract<ArrowAnswer, { kind: 'error' }>): unknown {
  const after = answer.rowsBefore > 0 ? ` (after ${answer.rowsBefore.toLocaleString('en-US')} rows)` : '';
  return {
    status: 'Succeeded',
    output: {
      tables: [],
      requestId: '',
      queryError: {
        message: `${answer.message}${after}`,
        code: answer.refused ? QUERY_REFUSED : (answer.code ?? 'malformed'),
      },
    },
    errors: [],
  };
}

/** Checks one transport answer: Arrow bytes are read whole; anything else is handed on unchanged. */
export function checkAnswer(answer: unknown): unknown {
  const bytes = asBytes(answer);
  if (bytes === undefined) return answer;
  const read = readArrowAnswer(bytes);
  return read.kind === 'table' ? answer : errorEnvelope(read);
}

type Invoke = (ctx: unknown, next: (ctx: unknown) => Promise<unknown>) => Promise<unknown>;

/** Options of {@link wholeAnswers}. */
export interface WholeAnswersOptions {
  /**
   * Split an answer of several result sets by statement ({@link SplitResult}) instead of reporting it
   * as `malformed`. For a request of several `EVALUATE`s; off by default, as every query the app
   * sends today is one statement.
   */
  readonly split?: boolean;
}

/**
 * What a wrapped operation returns, with {@link WholeAnswersOptions.split}, for an Arrow answer:
 * the operation's own result for each statement the answer speaks for, in order, each decoded as
 * the operation would decode an answer to that statement alone. A failed statement is the last
 * entry (`status: 'error'`; a guard's refusal with code `refused`); the statements after it were
 * not returned and have no entry. `requestFailed` is true when the request failed before any statement
 * ran: then the one entry is the request's error, and no statement ran.
 */
export interface SplitResult {
  readonly status: 'split';
  readonly results: readonly unknown[];
  readonly requestFailed: boolean;
}

function asBytes(answer: unknown): Uint8Array | undefined {
  return answer instanceof ArrayBuffer
    ? new Uint8Array(answer)
    : ArrayBuffer.isView(answer)
      ? new Uint8Array(answer.buffer, answer.byteOffset, answer.byteLength)
      : undefined;
}

/** The payload a statement's part hands the operation's decoder: its own stream, or the error envelope. */
function partPayload(part: StatementAnswer): unknown {
  if (part.kind === 'table') return part.answer.slice().buffer;
  if (part.kind === 'error') return errorEnvelope({ ...part, kind: 'error' });
  return errorEnvelope({ kind: 'error', refused: false, message: 'not returned: a statement before it failed', code: STATEMENT_NOT_RUN, rowsBefore: 0 });
}

function splitInvoke(invoke: Invoke): Invoke {
  return async (ctx, next) => {
    let parts: StatementAnswer[] | undefined;
    const first = await invoke(ctx, async (c) => {
      const raw = await next(c);
      const bytes = asBytes(raw);
      if (bytes === undefined) return raw;
      let answered: number;
      try {
        answered = arrowStreams(bytes).filter((s) => !s.error).length;
      } catch {
        return checkAnswer(raw);
      }
      parts = splitArrowAnswer(bytes, Math.max(answered, 1));
      return partPayload(parts[0] as StatementAnswer);
    });
    if (parts === undefined) return first;
    const head = parts[0] as StatementAnswer;
    const requestFailed = head.kind === 'error' && head.request;
    const results: unknown[] = [first];
    if (!requestFailed) {
      for (const part of parts.slice(1)) {
        if (part.kind === 'notRun') break;
        results.push(await invoke(ctx, () => Promise.resolve(partPayload(part))));
      }
    }
    return { status: 'split', results, requestFailed } satisfies SplitResult;
  };
}

/**
 * The shape of the Rayfin connectors' runtime map (`ConnectorsRuntime`), structurally, so that the
 * kit does not depend on the Rayfin packages. (`never` parameters accept any operation's context.)
 */
export type ConnectorRuntimes = Record<
  string,
  { readonly operations?: Record<string, { readonly invoke?: (ctx: never, next: never) => Promise<unknown> }> }
>;

/**
 * Wraps every operation of the app's connector runtimes so that the transport's answer is read whole
 * (by {@link checkAnswer}) before the operation's own middleware decodes it.
 */
export function wholeAnswers<R extends ConnectorRuntimes>(runtimes: R, options: WholeAnswersOptions = {}): R {
  const wrapped: Record<string, unknown> = {};
  for (const [name, runtime] of Object.entries(runtimes)) {
    const operations: Record<string, unknown> = {};
    for (const [op, hooks] of Object.entries(runtime.operations ?? {})) {
      const invoke = hooks.invoke as Invoke | undefined;
      operations[op] =
        invoke === undefined
          ? hooks
          : {
              ...hooks,
              invoke: options.split === true ? splitInvoke(invoke) : (((ctx, next) => invoke(ctx, async (c) => checkAnswer(await next(c)))) satisfies Invoke),
            };
    }
    wrapped[name] = { ...runtime, operations };
  }
  return wrapped as R;
}

/**
 * The operation's result for a query of one statement, whether or not the runtime splits answers
 * ({@link WholeAnswersOptions.split}): a split result's first entry, which speaks for the one
 * statement (or for the request, when it failed before any statement ran); anything else as it is.
 * So that one connector runtime serves both a request and a query sent alone.
 */
export function soleResult<T>(answer: T): T {
  const split = answer as Partial<SplitResult> | null | undefined;
  if (typeof split === 'object' && split !== null && split.status === 'split' && Array.isArray(split.results) && split.results.length > 0) {
    return split.results[0] as T;
  }
  return answer;
}

/** The shape of one connector operation result (the package's `SemanticModelQueryResult`), structurally. */
interface OperationResult {
  readonly status?: unknown;
  readonly table?: unknown;
  readonly error?: { readonly category?: unknown; readonly message?: unknown; readonly code?: unknown };
}

function failure(name: string, result: OperationResult): Error {
  const e = result.error ?? {};
  return queryFailure(name, {
    category: typeof e.category === 'string' ? e.category : 'query',
    message: typeof e.message === 'string' ? e.message : 'the answer carries an error',
    code: typeof e.code === 'string' ? e.code : undefined,
  });
}

/**
 * Reads what the connector operation returned for a request of `names.length` statements, with
 * `wholeAnswers(runtimes, { split: true })`, as the request layer's {@link RequestAnswer}
 * (`requestExecutor` in `executor.ts`): each statement's table or error (a guard's refusal as a
 * `refused` error with the guard's text); a statement marked not run, and every one after it, left
 * out, so that the request layer issues them again alone; a request that failed before any
 * statement, or an answer that is not split (an HTTP failure, a throttle), as `requestFailed`.
 */
export function requestAnswer(request: string, names: readonly string[], answer: unknown): RequestAnswer {
  const result = (typeof answer === 'object' && answer !== null ? answer : {}) as Partial<SplitResult> & OperationResult;
  if (result.status !== 'split') {
    if (result.status === 'success' && names.length === 1) {
      return { kind: 'statements', outcomes: [{ status: 'table', table: result.table as TabularResult }] };
    }
    return { kind: 'requestFailed', error: result.status === 'error' ? failure(request, result) : new QueryError('malformed', `request ${request}: the answer is not split by statement`) };
  }
  const results = (result.results ?? []) as readonly OperationResult[];
  if (result.requestFailed === true) return { kind: 'requestFailed', error: failure(request, results[0] ?? {}) };
  const outcomes: StatementOutcome[] = [];
  for (const [i, r] of results.entries()) {
    if (r.status === 'error' && r.error?.code === STATEMENT_NOT_RUN) break;
    const name = names[i] ?? request;
    outcomes.push(r.status === 'success' ? { status: 'table', table: r.table as TabularResult } : { status: 'error', error: failure(name, r) });
  }
  return { kind: 'statements', outcomes };
}