import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

import { tableFromArrays, tableToIPC } from 'apache-arrow';
import { describe, expect, it } from 'vitest';

import { checkAnswer, readArrowAnswer, requestAnswer, soleResult, splitArrowAnswer, wholeAnswers, type SplitResult } from './answer.js';
import { isThrottle, QueryError, queryFailure } from './executor.js';

/** Concatenates Arrow IPC streams, as Analysis Services' `executeDaxQueries` answers. */
function answer(...streams: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(streams.reduce((n, s) => n + s.byteLength, 0));
  let at = 0;
  for (const s of streams) {
    out.set(s, at);
    at += s.byteLength;
  }
  return out;
}

const rows = (n: number): Uint8Array =>
  tableToIPC(tableFromArrays({ 'Orders[Region]': Array.from({ length: n }, (_, i) => `r${i}`), '[Sales]': Float64Array.from({ length: n }, (_, i) => i) }), 'stream');

const errorRowset = (code: string, message: string): Uint8Array =>
  tableToIPC(
    tableFromArrays({
      ErrorCode: [code],
      ErrorMessage: [message],
      ErrorDescription: ['%{ccon_errortext/}'],
      StartLine: Int32Array.from([5]),
      StartColumn: Int32Array.from([45]),
    }),
    'stream',
  );

/** An answer the deployed connector gave, from `testdata/`. */
const received = (name: string): Uint8Array =>
  Buffer.from(readFileSync(join(dirname(expect.getState().testPath ?? ''), `../testdata/${name}.arrow.b64`), 'utf8').trim(), 'base64');

const GUARD = 'Query (5, 45) <ccon>rfm guard: a member of the date range is missing</ccon>';

describe('readArrowAnswer', () => {
  it('passes an answer of one result set', () => {
    expect(readArrowAnswer(rows(3))).toEqual({ kind: 'table' });
    expect(readArrowAnswer(rows(0))).toEqual({ kind: 'table' });
  });

  it("reads a guard's refusal after an empty result set as refused, with the guard's text", () => {
    expect(readArrowAnswer(answer(rows(0), errorRowset('3241804130', GUARD)))).toEqual({
      kind: 'error',
      refused: true,
      message: 'rfm guard: a member of the date range is missing',
      code: '3241804130',
      rowsBefore: 0,
    });
  });

  it('reads an error after some rows (over the memory limit) as an error, not a partial result', () => {
    const read = readArrowAnswer(answer(rows(5), errorRowset('3242065924', 'Resource Governance: This operation was canceled because there wasn’t enough memory.')));
    expect(read).toMatchObject({ kind: 'error', refused: false, code: '3242065924', rowsBefore: 5 });
  });

  it('reads an error rowset that comes first', () => {
    expect(readArrowAnswer(errorRowset('3238920193', 'Query (1, 1) The end of the input was reached.'))).toMatchObject({
      kind: 'error',
      refused: false,
      message: 'Query (1, 1) The end of the input was reached.',
    });
  });

  it('refuses an answer of several result sets, or of none', () => {
    expect(readArrowAnswer(answer(rows(2), rows(1)))).toMatchObject({ kind: 'error', message: 'the answer holds 2 result sets; the query has one' });
    expect(readArrowAnswer(new Uint8Array(0))).toMatchObject({ kind: 'error', message: 'the answer holds no result set' });
  });

  it("reads Power BI's own answer, whose batches are LZ4-compressed", () => {
    // `executeDaxQueries`' answer to `EVALUATE ROW("x", ERROR("rfm guard: refusal"))`, as received.
    expect(readArrowAnswer(received('refusal'))).toEqual({
      kind: 'error',
      refused: true,
      message: 'rfm guard: refusal',
      code: '3241804130',
      rowsBefore: 0,
    });
  });
});

describe('wholeAnswers', () => {
  type Ctx = { readonly query: string };
  const decode = (raw: unknown): unknown => (raw instanceof Uint8Array ? 'decoded' : raw);
  const runtimes = {
    model: { operations: { executeQuery: { invoke: async (ctx: Ctx, next: (c: Ctx) => Promise<unknown>) => decode(await next(ctx)) } } },
  };

  it("hands one result set on to the package's decoder unchanged", async () => {
    const bytes = rows(3);
    const guarded = wholeAnswers(runtimes);
    await expect(guarded.model.operations.executeQuery.invoke({ query: 'q' }, () => Promise.resolve(bytes))).resolves.toBe('decoded');
  });

  it("turns a refusal into the connector's error envelope, which the executor throws as refused", async () => {
    const guarded = wholeAnswers(runtimes);
    const out = (await guarded.model.operations.executeQuery.invoke({ query: 'q' }, () =>
      Promise.resolve(answer(rows(0), errorRowset('3241804130', GUARD))),
    )) as { output: { queryError: { message: string; code: string } } };
    expect(out.output.queryError).toEqual({ message: 'rfm guard: a member of the date range is missing', code: 'refused' });
    const thrown = queryFailure('totals', { category: 'query', ...out.output.queryError });
    expect(thrown).toBeInstanceOf(QueryError);
    expect((thrown as QueryError).kind).toBe('refused');
    expect(thrown.message).toBe('This view cannot be shown for the current data: rfm guard: a member of the date range is missing');
  });

  it('leaves a JSON answer alone', () => {
    const json = { status: 'Succeeded', output: { tables: [] } };
    expect(checkAnswer(json)).toBe(json);
  });
});

describe('splitArrowAnswer', () => {
  it('gives every statement its own result set, each an answer the package decodes alone', () => {
    // The deployed connector's answer to `EVALUATE ROW("a", 1, "b", "one")` and `EVALUATE UNION(ROW("c", 2), ROW("c", 3))`.
    const parts = splitArrowAnswer(received('statements-two'), 2);
    expect(parts.map((p) => (p.kind === 'table' ? p.rows : p.kind))).toEqual([1, 2]);
    for (const p of parts) expect(p.kind === 'table' && readArrowAnswer(p.answer)).toEqual({ kind: 'table' });
  });

  it('attributes a refusal to its statement and reports the statements after it as not run', () => {
    // Statement 2 of 3 raises `ERROR("rfm guard: second")`: its schema arrives, then the error rowset, then nothing.
    expect(splitArrowAnswer(received('statements-refusal'), 3).map((p) => (p.kind === 'table' ? p.rows : p))).toEqual([
      1,
      { kind: 'error', refused: true, message: 'rfm guard: second', code: '3241804130', rowsBefore: 0, request: false },
      { kind: 'notRun' },
    ]);
  });

  it('attributes a failure part way to its statement, with the rows it had produced', () => {
    const parts = splitArrowAnswer(answer(rows(2), rows(5), errorRowset('3242065924', 'Resource Governance: over the limit')), 3);
    expect(parts[1]).toMatchObject({ kind: 'error', refused: false, code: '3242065924', rowsBefore: 5, request: false });
    expect(parts[2]).toEqual({ kind: 'notRun' });
  });

  it('gives every statement the error of a request that failed before any ran', () => {
    const parts = splitArrowAnswer(errorRowset('3238920194', 'Query (3, 1) The syntax for EVALUATE is incorrect.'), 2);
    expect(parts).toHaveLength(2);
    for (const p of parts) expect(p).toMatchObject({ kind: 'error', request: true, code: '3238920194' });
  });

  it('refuses to guess when the result sets do not match the statements', () => {
    for (const p of splitArrowAnswer(answer(rows(1), rows(1)), 3)) expect(p).toMatchObject({ kind: 'error', code: 'malformed', request: true });
    expect(splitArrowAnswer(answer(rows(1), errorRowset('1', 'x'), rows(1)), 3)[0]).toMatchObject({ code: 'malformed' });
    expect(splitArrowAnswer(rows(3).subarray(0, 20), 1)[0]).toMatchObject({ code: 'malformed' });
  });
});

describe('wholeAnswers with split', () => {
  type Ctx = { readonly query: string };
  // The package's decoder, in miniature: an Arrow answer is decoded, an error envelope is reported as an error.
  const decode = (raw: unknown): unknown =>
    raw instanceof ArrayBuffer || raw instanceof Uint8Array
      ? { status: 'success', rows: readArrowAnswer(raw).kind }
      : { status: 'error', error: (raw as { output: { queryError: unknown } }).output.queryError };
  const runtimes = {
    model: { operations: { executeQuery: { invoke: async (ctx: Ctx, next: (c: Ctx) => Promise<unknown>) => decode(await next(ctx)) } } },
  };
  const split = wholeAnswers(runtimes, { split: true }).model.operations.executeQuery.invoke;

  it("returns each answered statement's own result, the failed one last", async () => {
    await expect(split({ query: 'q' }, () => Promise.resolve(received('statements-refusal')))).resolves.toEqual({
      status: 'split',
      requestFailed: false,
      results: [
        { status: 'success', rows: 'table' },
        { status: 'error', error: { message: 'rfm guard: second', code: 'refused' } },
      ],
    });
  });

  it("reports a request that failed before any statement ran as the request's error", async () => {
    const out = (await split({ query: 'q' }, () => Promise.resolve(errorRowset('3238920194', 'syntax')))) as SplitResult;
    expect(out.requestFailed).toBe(true);
    expect(out.results).toEqual([{ status: 'error', error: { message: 'syntax', code: '3238920194' } }]);
  });

  it('is off by default: several result sets stay malformed', async () => {
    const out = await wholeAnswers(runtimes).model.operations.executeQuery.invoke({ query: 'q' }, () => Promise.resolve(received('statements-two')));
    expect(out).toMatchObject({ status: 'error', error: { code: 'malformed' } });
  });

  it('gives a query sent alone the result it has without split (soleResult)', async () => {
    const plain = wholeAnswers(runtimes).model.operations.executeQuery.invoke;
    for (const raw of [answer(rows(2)), answer(rows(1), errorRowset('1', 'late')), errorRowset('3238920194', 'syntax')]) {
      const unsplit = await plain({ query: 'q' }, () => Promise.resolve(raw.slice()));
      const got = await split({ query: 'q' }, () => Promise.resolve(raw.slice()));
      expect((got as SplitResult).status).toBe('split');
      expect(soleResult(got)).toEqual(unsplit);
    }
    const envelope = { status: 'error', error: { code: '429' } };
    expect(soleResult(envelope)).toBe(envelope);
  });
});

describe('requestAnswer', () => {
  it("reads a split answer as each statement's outcome, a refusal as the guard's message", () => {
    const got = requestAnswer('r', ['a', 'b', 'c'], {
      status: 'split',
      requestFailed: false,
      results: [
        { status: 'success', table: { columns: [{ name: 'a' }], rows: [[1]] } },
        { status: 'error', error: { category: 'query', message: 'rfm guard: second', code: 'refused' } },
      ],
    });
    expect(got.kind).toBe('statements');
    const outcomes = got.kind === 'statements' ? got.outcomes : [];
    expect(outcomes).toHaveLength(2);
    expect(outcomes[0]).toMatchObject({ status: 'table', table: { rows: [[1]] } });
    expect(outcomes[1]).toMatchObject({ status: 'error', error: { kind: 'refused', message: /cannot be shown.*rfm guard: second/ } });
  });

  it('reads a request that failed before any statement, and a throttle, as the request failing', () => {
    const bind = requestAnswer('r', ['a', 'b'], { status: 'split', requestFailed: true, results: [{ status: 'error', error: { category: 'query', message: 'syntax', code: '3238920194' } }] });
    expect(bind).toMatchObject({ kind: 'requestFailed', error: { message: 'query r failed (query): syntax' } });
    const busy = requestAnswer('r', ['a', 'b'], { status: 'error', error: { category: 'api', message: 'Too Many Requests', code: '429' } });
    expect(busy.kind === 'requestFailed' && isThrottle(busy.error)).toBe(true);
  });

  it('accepts an unsplit table only for a request of one statement', () => {
    const one = { status: 'success', table: { columns: [], rows: [] } };
    expect(requestAnswer('a', ['a'], one)).toMatchObject({ kind: 'statements', outcomes: [{ status: 'table' }] });
    expect(requestAnswer('r', ['a', 'b'], one)).toMatchObject({ kind: 'requestFailed', error: { kind: 'malformed' } });
  });
});

describe('queryFailure', () => {
  it('keeps the code of any other failure so that the guard can tell a throttle', () => {
    const e = queryFailure('totals', { category: 'api', message: 'Too Many Requests', code: '429' }) as Error & { code?: string };
    expect(e).not.toBeInstanceOf(QueryError);
    expect(e.code).toBe('429');
    expect(e.message).toBe('query totals failed (api): Too Many Requests');
  });
});
