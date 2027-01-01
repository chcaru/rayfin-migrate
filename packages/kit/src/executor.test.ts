import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { combine } from './dax/combine.js';
import {
  guardExecutor,
  QueryError,
  queryFailure,
  requestExecutor,
  RESULT_ROW_CAP,
  type QueryExecutor,
  type RequestAnswer,
  type RequestCall,
  type RequestTransport,
  type StatementOutcome,
} from './executor.js';
import type { TabularResult } from './query.js';

const table = (rows: number): TabularResult => ({ columns: [{ name: '[X]' }], rows: new Array<readonly unknown[]>(rows).fill([1]) });
const throttled = (): Error => Object.assign(new Error('Too Many Requests'), { status: 429 });
const noJitter = { jitter: (ms: number) => ms };

interface Pending {
  readonly name: string;
  readonly resolve: (t: TabularResult) => void;
  readonly reject: (e: unknown) => void;
}

function controlled(): { executor: QueryExecutor; pending: Pending[] } {
  const pending: Pending[] = [];
  const executor: QueryExecutor = ({ name }) =>
    new Promise((resolve, reject) => {
      pending.push({ name, resolve, reject });
    });
  return { executor, pending };
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe('guardExecutor', () => {
  it('fails a result of exactly the row limit, which may have been cut short, and passes one row fewer', async () => {
    const guard = guardExecutor(({ name }) => Promise.resolve(table(name === 'cut' ? RESULT_ROW_CAP : RESULT_ROW_CAP - 1)));
    await expect(guard.run({ name: 'whole', dax: '' })).resolves.toHaveProperty('rows.length', RESULT_ROW_CAP - 1);
    const error: unknown = await guard.run({ name: 'cut', dax: '' }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(QueryError);
    expect(error).toMatchObject({ kind: 'truncated', message: /1,000,000 rows.*may be cut short/ });
  });

  it('fails an answer that carries an error or is not a table, rather than drawing it as no data', async () => {
    const answers: Record<string, unknown> = {
      envelope: { status: 'error', error: { category: 'api', message: 'Resource Governance: memory limit' } },
      empty: { columns: [], rows: [], error: { message: 'query failed' } },
      shapeless: { table: { columns: [], rows: [] } },
    };
    const guard = guardExecutor(({ name }) => Promise.resolve(answers[name] as TabularResult));
    await expect(guard.run({ name: 'envelope', dax: '' })).rejects.toMatchObject({ kind: 'malformed', message: /Resource Governance/ });
    await expect(guard.run({ name: 'empty', dax: '' })).rejects.toMatchObject({ kind: 'malformed', message: /query failed/ });
    await expect(guard.run({ name: 'shapeless', dax: '' })).rejects.toMatchObject({ kind: 'malformed', message: /not a table/ });
  });

  it('keeps at most three calls in flight and starts the next as one ends', async () => {
    const { executor, pending } = controlled();
    const guard = guardExecutor(executor);
    const results = ['a', 'b', 'c', 'd', 'e'].map((name) => guard.run({ name, dax: '' }).catch((e: unknown) => e));
    expect(pending.map((p) => p.name)).toEqual(['a', 'b', 'c']);
    pending[1]?.resolve(table(1));
    await vi.advanceTimersByTimeAsync(0);
    expect(pending.map((p) => p.name)).toEqual(['a', 'b', 'c', 'd']);
    pending[0]?.reject(new Error('boom'));
    await vi.advanceTimersByTimeAsync(0);
    expect(pending.map((p) => p.name)).toEqual(['a', 'b', 'c', 'd', 'e']);
    for (const p of pending.slice(2)) p.resolve(table(1));
    expect(await results[0]).toMatchObject({ message: 'boom' });
    for (const result of await Promise.all(results.slice(1))) expect(result).toHaveProperty('rows');
  });

  it('sends a background call only when no other call has been queued or in flight for a while, one at a time', async () => {
    const { executor, pending } = controlled();
    const guard = guardExecutor(executor, { backgroundIdleMs: 100 });
    const names = (): string[] => pending.map((p) => p.name);
    const runs = [guard.run({ name: 'list', dax: '' }, { background: true }), ...['a', 'b', 'c', 'd'].map((name) => guard.run({ name, dax: '' }))];
    await vi.advanceTimersByTimeAsync(200);
    expect(names()).toEqual(['a', 'b', 'c']);
    for (const p of pending.slice(0, 3)) p.resolve(table(1));
    await vi.advanceTimersByTimeAsync(0);
    expect(names()).toEqual(['a', 'b', 'c', 'd']);
    pending[3]?.resolve(table(1));
    await vi.advanceTimersByTimeAsync(99);
    expect(names()).toHaveLength(4);
    await vi.advanceTimersByTimeAsync(1);
    expect(names()).toEqual(['a', 'b', 'c', 'd', 'list']);
    runs.push(guard.run({ name: 'list2', dax: '' }, { background: true }), guard.run({ name: 'e', dax: '' }));
    await vi.advanceTimersByTimeAsync(0);
    expect(names()).toEqual(['a', 'b', 'c', 'd', 'list', 'e']);
    pending[4]?.resolve(table(1));
    pending[5]?.resolve(table(1));
    await vi.advanceTimersByTimeAsync(100);
    expect(names()).toEqual(['a', 'b', 'c', 'd', 'list', 'e', 'list2']);
    pending[6]?.resolve(table(1));
    for (const result of await Promise.all(runs)) expect(result).toHaveProperty('rows');
  });

  it('retries a throttled call after growing delays, holding back every queued call meanwhile', async () => {
    const { executor, pending } = controlled();
    const retries: unknown[] = [];
    const guard = guardExecutor(executor, { ...noJitter, maxInFlight: 1, delaysMs: [1_000, 2_000] });
    const first = guard.run({ name: 'a', dax: '' }, { onRetry: (r) => retries.push(r) });
    const second = guard.run({ name: 'b', dax: '' });
    pending[0]?.reject(throttled());
    await vi.advanceTimersByTimeAsync(999);
    expect(pending.map((p) => p.name)).toEqual(['a']);
    await vi.advanceTimersByTimeAsync(1);
    expect(pending.map((p) => p.name)).toEqual(['a', 'a']);
    pending[1]?.reject(throttled());
    await vi.advanceTimersByTimeAsync(1_999);
    expect(pending.map((p) => p.name)).toEqual(['a', 'a']);
    await vi.advanceTimersByTimeAsync(1);
    pending[2]?.resolve(table(2));
    await expect(first).resolves.toHaveProperty('rows.length', 2);
    expect(retries).toEqual([
      { attempt: 1, delayMs: 1_000 },
      { attempt: 2, delayMs: 2_000 },
    ]);
    await vi.advanceTimersByTimeAsync(0);
    expect(pending.map((p) => p.name)).toEqual(['a', 'a', 'a', 'b']);
    pending[3]?.resolve(table(1));
    await expect(second).resolves.toBeDefined();
  });

  it('gives up on a throttled call after the last delay, with an error that says the service is busy', async () => {
    let calls = 0;
    const guard = guardExecutor(() => {
      calls += 1;
      return Promise.reject(throttled());
    }, { ...noJitter, delaysMs: [10, 20] });
    const result = guard.run({ name: 'a', dax: '' }).catch((e: unknown) => e);
    await vi.advanceTimersByTimeAsync(30);
    expect(calls).toBe(3);
    expect(await result).toMatchObject({ kind: 'throttled', message: /busy.*3 tries/ });
  });

  it('honours a delay the service asks for, and reads a throttle from the error code', async () => {
    const answers = [Object.assign(new Error('busy'), { code: 'TooManyRequests', retryAfterSeconds: 5 })];
    const guard = guardExecutor(() => {
      const next = answers.shift();
      return next === undefined ? Promise.resolve(table(1)) : Promise.reject(next);
    }, noJitter);
    const delays: number[] = [];
    const result = guard.run({ name: 'a', dax: '' }, { onRetry: (r) => delays.push(r.delayMs) });
    await vi.advanceTimersByTimeAsync(5_000);
    await expect(result).resolves.toBeDefined();
    expect(delays).toEqual([5_000]);
  });

  it('does not retry an error that is not a throttle', async () => {
    let calls = 0;
    const guard = guardExecutor(() => {
      calls += 1;
      return Promise.reject(Object.assign(new Error('bad query'), { status: 400 }));
    });
    await expect(guard.run({ name: 'a', dax: '' })).rejects.toThrow('bad query');
    expect(calls).toBe(1);
  });

  it('drops a queued call whose caller has gone, without sending it', async () => {
    const { executor, pending } = controlled();
    const guard = guardExecutor(executor, { maxInFlight: 1 });
    void guard.run({ name: 'a', dax: '' });
    const abort = new AbortController();
    const dropped = guard.run({ name: 'b', dax: '' }, { signal: abort.signal }).catch((e: unknown) => e);
    abort.abort();
    expect(await dropped).toMatchObject({ kind: 'cancelled' });
    pending[0]?.resolve(table(1));
    await vi.advanceTimersByTimeAsync(0);
    expect(pending.map((p) => p.name)).toEqual(['a']);
  });
});

describe('requestExecutor', () => {
  it('sends conflicting definitions alone and settles both original promises', async () => {
    const statements = [1, 2].map((n) => ({
      name: `s${n}`, dax: `DEFINE\n    MEASURE 'T'[M] = ${n}\nEVALUATE ROW("X", [M])\n`,
    }));
    const sent: { dax: string; statements: number }[] = [];
    const requests = requestExecutor(guardExecutor(() => Promise.reject(new Error('unexpected API'))),
      ({ dax, statements: n }) => {
        sent.push({ dax, statements: n });
        return Promise.resolve({ kind: 'statements', outcomes: [{ status: 'table', table: table(dax === statements[0]?.dax ? 1 : 2) }] });
      }, { combine: (texts) => combine(texts).text });
    const out = await Promise.all(requests.run({ name: 'r', statements }));
    expect(out.map((t) => t.rows.length)).toEqual([1, 2]);
    expect(sent).toEqual(statements.map(({ dax }) => ({ dax, statements: 1 })));
  });

  const ok = (rows: number): StatementOutcome => ({ status: 'table', table: table(rows) });
  const refused = (): StatementOutcome => ({
    status: 'error',
    error: queryFailure('b', { category: 'query', message: 'rfm guard: a member is missing', code: 'refused' }),
  });
  const statements = (...names: string[]) => names.map((name) => ({ name, dax: `EVALUATE ${name}` }));

  /** A transport that answers each call from `answers` in turn and records what was sent. */
  function scripted(answers: RequestAnswer[]): { transport: RequestTransport; sent: { dax: string; statements: number }[] } {
    const sent: { dax: string; statements: number }[] = [];
    const transport: RequestTransport = ({ dax, statements: n }) => {
      sent.push({ dax, statements: n });
      const next = answers.shift();
      return next === undefined ? Promise.reject(new Error('unexpected call')) : Promise.resolve(next);
    };
    return { transport, sent };
  }

  function layer(answers: RequestAnswer[], options: { maxInFlight?: number; delaysMs?: number[] } = {}) {
    const { transport, sent } = scripted(answers);
    const calls: RequestCall[] = [];
    const guard = guardExecutor(() => Promise.reject(new Error('no single queries here')), { ...noJitter, ...options });
    const requests = requestExecutor(guard, transport, { onCall: (c) => calls.push(c) });
    return { guard, requests, sent, calls };
  }

  const settled = (promises: Promise<TabularResult>[]) =>
    Promise.all(promises.map((p) => p.then((t) => t.rows.length, (e: unknown) => e)));

  it('falls back for three conflicting statements without resending in-flight or cached text', async () => {
    const conflicting = [1, 2, 3].map((n) => ({
      name: `s${n}`, dax: `DEFINE\n    MEASURE 'T'[M] = ${n}\nEVALUATE ROW("X", [M])\n`,
    }));
    const prior = { name: 'prior', dax: 'EVALUATE ROW("X", 4)\n' };
    let finishPrior!: (answer: RequestAnswer) => void;
    const priorAnswer = new Promise<RequestAnswer>((resolve) => { finishPrior = resolve; });
    const guard = guardExecutor(() => Promise.reject(new Error('unexpected API')), { maxInFlight: 1 });
    const calls: RequestCall[] = [];
    const sent: { dax: string; statements: number }[] = [];
    const requests = requestExecutor(guard, ({ dax, statements: n }) => {
      sent.push({ dax, statements: n });
      if (dax === prior.dax) return priorAnswer;
      return Promise.resolve({ kind: 'statements', outcomes: [ok(conflicting.findIndex((s) => s.dax === dax) + 1)] });
    }, { combine: (texts) => combine(texts).text, onCall: (call) => calls.push(call) });
    const [inFlight] = requests.run({ name: 'earlier', statements: [prior] });
    const batch = { name: 'r', statements: [prior, ...conflicting] };
    const onSend = vi.fn();
    const pending = requests.run(batch, { onSend });
    await vi.advanceTimersByTimeAsync(0);
    expect(pending[0]).toBe(inFlight);
    expect(sent).toEqual([{ dax: prior.dax, statements: 1 }]);
    expect(onSend).not.toHaveBeenCalled();

    finishPrior({ kind: 'statements', outcomes: [ok(4)] });
    expect(await settled(pending)).toEqual([4, 1, 2, 3]);
    expect(calls.slice(1)).toEqual(conflicting.map(({ name }) => ({ request: 'r', statements: [name], alone: false })));
    expect(onSend).toHaveBeenCalledTimes(3);
    expect(await settled(requests.run(batch, { onSend }))).toEqual([4, 1, 2, 3]);
    expect(onSend).toHaveBeenCalledTimes(3);
    expect(sent).toEqual(batch.statements.map(({ dax }) => ({ dax, statements: 1 })));
  });

  it('splits a request with one conflict into a few calls, in order, and keeps every other statement combined', async () => {
    const define = (n: number, m: string) => `DEFINE\n    MEASURE 'T'[${m}] = ${n}\nEVALUATE ROW("X", [${m}])\n`;
    const many = Array.from({ length: 42 }, (_, n) => ({ name: `s${n}`, dax: define(n, n === 0 || n === 1 ? 'M' : `M${n}`) }));
    const calls: RequestCall[] = [];
    const guard = guardExecutor(() => Promise.reject(new Error('unexpected API')));
    const requests = requestExecutor(guard, ({ parts }) => Promise.resolve({ kind: 'statements', outcomes: parts.map((p) => ok(many.findIndex((s) => s.dax === p.dax))) }),
      { combine: (texts) => combine(texts).text, onCall: (call) => calls.push(call) });
    expect(await settled(requests.run({ name: 'r', statements: many }))).toEqual(many.map((_, n) => n));
    expect(calls.map((c) => c.statements.length)).toEqual([1, 1, 1, 3, 5, 10, 21]);
    expect(calls.flatMap((c) => c.statements)).toEqual(many.map((s) => s.name));
  });

  it('settles each statement of an uncombinable request by its own outcome, and sends a failed one again only when asked', async () => {
    const batch = ['x', 'y', 'bystander', 'z'].map((name, n) => ({
      name, dax: name === 'bystander' ? 'EVALUATE ROW("X", 0)\n' : `DEFINE\n    MEASURE 'T'[M] = ${n}\nEVALUATE ROW("X", [M])\n`,
    }));
    const sent: string[] = [];
    let broken = true;
    const guard = guardExecutor(() => Promise.reject(new Error('unexpected API')));
    const requests = requestExecutor(guard, ({ parts }) => {
      const names = parts.map((p) => p.name);
      sent.push(...names);
      if (broken && names[0] === 'x') return Promise.reject(new Error('connection lost'));
      if (broken && names[0] === 'y') return Promise.resolve({ kind: 'statements', outcomes: [refused()] });
      return Promise.resolve({ kind: 'statements', outcomes: names.map(() => ok(1)) });
    }, { combine: (texts) => combine(texts).text });
    const first = await settled(requests.run({ name: 'r', statements: batch }));
    expect(first).toEqual([expect.objectContaining({ message: 'connection lost' }), expect.objectContaining({ kind: 'refused' }), 1, 1]);
    expect(sent).toEqual(['x', 'y', 'bystander', 'z']);
    broken = false;
    expect(await settled(requests.run({ name: 'r', statements: batch }))).toEqual([1, 1, 1, 1]);
    expect(sent.slice(4)).toEqual(['x', 'y']);
  });

  it('lets other combiner exceptions escape unchanged without sending anything', () => {
    const error = new TypeError('unexpected combiner error');
    const { sent, transport } = scripted([]);
    const guard = guardExecutor(() => Promise.reject(new Error('unexpected API')));
    const requests = requestExecutor(guard, transport, { combine: () => { throw error; } });
    expect(() => requests.run({ name: 'r', statements: statements('a', 'b') })).toThrow(error);
    expect(sent).toEqual([]);
  });

  it('sends a request as one call and gives each statement its own table, cut at the row cap per statement', async () => {
    const { requests, sent } = layer([{ kind: 'statements', outcomes: [ok(2), ok(RESULT_ROW_CAP), ok(3)] }]);
    const out = await settled(requests.run({ name: 'r', statements: statements('a', 'b', 'c') }));
    expect(sent).toEqual([{ dax: 'EVALUATE a\nEVALUATE b\nEVALUATE c', statements: 3 }]);
    expect(out[0]).toBe(2);
    expect(out[1]).toMatchObject({ kind: 'truncated' });
    expect(out[2]).toBe(3);
  });

  it("gives a refusing statement the guard's message, and issues the statements not returned after it alone, once", async () => {
    const { requests, calls } = layer([
      { kind: 'statements', outcomes: [ok(1), refused()] },
      { kind: 'statements', outcomes: [ok(4)] },
    ]);
    const out = await settled(requests.run({ name: 'r', statements: statements('a', 'b', 'c') }));
    expect(out[0]).toBe(1);
    expect(out[1]).toBeInstanceOf(QueryError);
    expect(out[1]).toMatchObject({ kind: 'refused', message: 'This view cannot be shown for the current data: rfm guard: a member is missing' });
    expect(out[2]).toBe(4);
    expect(calls).toEqual([
      { request: 'r', statements: ['a', 'b', 'c'], alone: false },
      { request: 'c', statements: ['c'], alone: true },
    ]);
  });

  it('issues every statement alone when the request fails as a whole, and keeps each one’s own outcome', async () => {
    const bind = new Error('query r failed (query): Query (3, 1) The syntax for EVALUATE is incorrect.');
    const { requests, calls } = layer([
      { kind: 'requestFailed', error: bind },
      { kind: 'statements', outcomes: [ok(1)] },
      { kind: 'requestFailed', error: new Error('query b failed (query): bad column') },
    ]);
    const out = await settled(requests.run({ name: 'r', statements: statements('a', 'b') }));
    expect(out[0]).toBe(1);
    expect(out[1]).toMatchObject({ message: /bad column/ });
    expect(calls.map((c) => [c.statements, c.alone])).toEqual([
      [['a', 'b'], false],
      [['a'], true],
      [['b'], true],
    ]);
  });

  it('does not guess when an answer holds more result sets than statements', async () => {
    const { requests, calls } = layer([
      { kind: 'statements', outcomes: [ok(1), ok(1), ok(1)] },
      { kind: 'statements', outcomes: [ok(5)] },
      { kind: 'statements', outcomes: [ok(6)] },
    ]);
    expect(await settled(requests.run({ name: 'r', statements: statements('a', 'b') }))).toEqual([5, 6]);
    expect(calls.filter((c) => c.alone)).toHaveLength(2);
  });

  it('sends only the statements neither cached nor in flight, so a cached statement does not force the request', async () => {
    const { requests, sent } = layer([
      { kind: 'statements', outcomes: [ok(1), ok(2)] },
      { kind: 'statements', outcomes: [ok(3)] },
    ]);
    // Two requests at once share statement `b`: it is sent once.
    const first = requests.run({ name: 'r1', statements: statements('a', 'b') });
    const second = requests.run({ name: 'r2', statements: statements('b', 'c') });
    expect(await settled([...first, ...second])).toEqual([1, 2, 2, 3]);
    expect(sent.map((s) => s.dax)).toEqual(['EVALUATE a\nEVALUATE b', 'EVALUATE c']);
    // Everything cached: no call at all.
    expect(await settled(requests.run({ name: 'r1', statements: statements('c', 'a') }))).toEqual([3, 1]);
    expect(sent).toHaveLength(2);
  });

  it('retries a throttled request as one call after the pause, and shares the bound with single queries', async () => {
    const throttle = queryFailure('r', { category: 'api', message: 'Too Many Requests', code: '429' });
    const { transport, sent } = scripted([
      { kind: 'requestFailed', error: throttle },
      { kind: 'statements', outcomes: [ok(1), ok(2)] },
    ]);
    const { executor, pending } = controlled();
    const guard = guardExecutor(executor, { ...noJitter, maxInFlight: 1, delaysMs: [1_000] });
    const single = guard.run({ name: 'single', dax: '' });
    const out = settled(requestExecutor(guard, transport).run({ name: 'r', statements: statements('a', 'b') }));
    await vi.advanceTimersByTimeAsync(0);
    expect(sent).toHaveLength(0);
    pending[0]?.resolve(table(1));
    await single;
    await vi.advanceTimersByTimeAsync(0);
    expect(sent).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(await out).toEqual([1, 2]);
    expect(sent.map((s) => s.statements)).toEqual([2, 2]);
  });

  it('does not multiply calls for a request that stayed throttled: every statement fails as busy', async () => {
    const throttle = queryFailure('r', { category: 'api', message: 'Too Many Requests', code: '429' });
    const { requests, sent } = layer([{ kind: 'requestFailed', error: throttle }, { kind: 'requestFailed', error: throttle }], { delaysMs: [10] });
    const out = settled(requests.run({ name: 'r', statements: statements('a', 'b') }));
    await vi.advanceTimersByTimeAsync(10);
    for (const e of await out) expect(e).toMatchObject({ kind: 'throttled' });
    expect(sent).toHaveLength(2);
  });
});