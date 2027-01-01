import { describe, expect, it } from 'vitest';
import { combine } from './dax/combine.js';
import { dax, unserved } from './dax/fragment.js';
import { guardExecutor, QueryError, type QueryExecutor, type RequestCall } from './executor.js';
import { defineQuery, type TabularResult } from './query.js';
import { combineStatements, defineFused, defineRequest, fused, requestScheduler, sliceFused, statementTransport, unfused, type AnyQuery } from './requests.js';
import { InputStore } from './state/inputs.js';

const one = (column: string, value: unknown): TabularResult => ({ columns: [{ name: column }], rows: [[value]] });

/** Three sheets of one dashboard: two that a fused group answers at `view = 'fused'`, and one that is unserved at `view = 'off'`. */
function dashboard() {
  const store = new InputStore();
  const view = store.define('view', { id: 'p:view', caption: 'View', type: 'string', domain: { kind: 'list', values: ['fused', 'apart', 'off'] }, default: 'fused' });
  const a = defineQuery({
    name: 'a',
    inputs: { view },
    query: ({ view }) => dax`EVALUATE ROW ( "A", ${dax.string(view)} )`,
    fields: { a: { column: '[A]', type: 'string' } },
  });
  const b = defineQuery({
    name: 'b',
    inputs: { view },
    query: ({ view }) => dax`EVALUATE ROW ( "B", ${dax.string(view)} )`,
    fields: { b: { column: '[B]', type: 'string' } },
  });
  const c = defineQuery({
    name: 'c',
    inputs: { view },
    query: ({ view }) => (view === 'off' ? unserved('module:p:view in {"off"}', ['parameter:value']) : dax`EVALUATE ROW ( "C", ${dax.string(view)} )`),
    fields: { c: { column: '[C]', type: 'string' } },
  });
  const group = defineFused({
    name: 'fused-1',
    members: [a, b],
    inputs: { view },
    query: ({ view }) =>
      view === 'fused'
        ? fused(dax`EVALUATE UNION ( ROW ( "A", "fused", "B", BLANK(), "@grain", 1 ), ROW ( "A", BLANK(), "B", "fused", "@grain", 2 ) )`, [
            { query: a, grain: 1, columns: [['A', 'A']] },
            { query: b, grain: 2, columns: [['B', 'B']] },
          ])
        : unfused(),
  });
  const request = defineRequest({ name: 'request-1', issuers: [group, c] });
  return { store, view, a, b, c, group, request };
}

/** Answers each sheet's own text with its one value, `@grain` included for the fused text; fails a name in `failing`. */
function engine(failing: ReadonlySet<string> = new Set()) {
  const sent: string[] = [];
  const executor: QueryExecutor = ({ name, dax }) => {
    sent.push(name);
    if (failing.has(name)) return Promise.reject(new Error(`query ${name}: a run-time error`));
    const m = /ROW \( "(\w)", "(\w+)" \)/.exec(dax);
    if (m === null) return Promise.reject(new Error(`query ${name}: not a sheet's text`));
    return Promise.resolve(one(`[${m[1] ?? ''}]`, m[2]));
  };
  return { executor, sent };
}

describe('request modules', () => {
  it('issue a fused statement where the group fuses, the members own where it does not, and nothing for an unserved sheet', () => {
    const { store, view, request } = dashboard();
    const fusedNow = request.statements();
    expect(fusedNow.map((s) => [s.name, s.fused?.members.map((m) => [m.name, m.grain])])).toEqual([
      ['fused-1', [['a', 1], ['b', 2]]],
      ['c', undefined],
    ]);
    expect(fusedNow[0]?.fused?.members[0]?.dax).toBe('EVALUATE ROW ( "A", "fused" )');

    store.set(view.id, 'apart');
    expect(request.statements().map((s) => s.name)).toEqual(['a', 'b', 'c']);
    expect(request.text()).toBe(combine(request.statements().map((s) => s.dax)).text);

    expect(request.statements({ 'p:view': { kind: 'string', value: 'off' } }).map((s) => s.name)).toEqual(['a', 'b']);
  });

  it('slice a member out of a fused result by its grain, under its own column names', () => {
    const table: TabularResult = {
      columns: [{ name: '[Area]' }, { name: '[Total]' }, { name: '[Count]' }, { name: '[@grain]' }],
      rows: [
        ['N', 1, null, 1],
        ['S', 2, null, 1],
        ['N', null, 7, 2],
      ],
    };
    expect(sliceFused(table, { name: 'count', grain: 2, columns: [['Area', 'Area'], ['Count of Rows', 'Count']] }, 'fused-1')).toEqual({
      columns: [{ name: '[Area]' }, { name: '[Count of Rows]' }],
      rows: [['N', 7]],
    });
    expect(() => sliceFused(table, { name: 'x', grain: 1, columns: [['Y', 'Y']] }, 'fused-1')).toThrow(QueryError);
  });

  it("combine the modules' texts as the planner does: one statement is the request unchanged, its line break included", () => {
    const s = defineQuery({ name: 's', text: 'EVALUATE ROW ( "S", 1 )\n', fields: {} });
    const t = defineQuery({ name: 't', text: 'EVALUATE ROW ( "T", 2 )\n', fields: {} });
    const request = defineRequest({ name: 'request-1', issuers: [s, t] });
    expect(request.statements().map((x) => x.dax)).toEqual([s.text, t.text]);
    expect(request.text()).toBe(combine([s.text, t.text]).text);
    expect(combineStatements([s.text])).toBe(s.text);
  });
});

describe('statementTransport', () => {
  it('answers a fused statement from its members own answers, and stops at the first error', async () => {
    const { request } = dashboard();
    const { executor } = engine(new Set(['c']));
    const transport = statementTransport(executor);
    const parts = request.statements();
    const answer = await transport({ name: 'request-1', dax: '', statements: parts.length, parts });
    expect(answer.kind).toBe('statements');
    if (answer.kind !== 'statements') return;
    const [first, second] = answer.outcomes;
    expect(first).toEqual({
      status: 'table',
      table: {
        columns: [{ name: '[A]' }, { name: '[B]' }, { name: '[@grain]' }],
        rows: [
          ['fused', null, 1],
          [null, 'fused', 2],
        ],
      },
    });
    expect(second?.status).toBe('error');
  });

  it('sends every statement before any answers, and returns nothing after the first error', async () => {
    const started: string[] = [];
    const release: Array<() => void> = [];
    const executor: QueryExecutor = ({ name }) => {
      started.push(name);
      return new Promise((resolve, reject) => {
        release.push(() => (name === 'b' ? reject(new Error('refused b')) : resolve({ columns: [{ name: '[X]' }], rows: [[name]] })));
      });
    };
    const parts = ['a', 'b', 'c'].map((name) => ({ name, dax: `EVALUATE ${name}` }));
    const pending = statementTransport(executor)({ name: 'request-1', dax: '', statements: parts.length, parts });
    await Promise.resolve();
    expect(started).toEqual(['a', 'b', 'c']);
    for (const r of release) r();
    const answer = await pending;
    if (answer.kind !== 'statements') throw new Error('expected statements');
    expect(answer.outcomes.map((o) => o.status)).toEqual(['table', 'error']);
  });
});

describe('requestScheduler', () => {
  function run(failing: ReadonlySet<string> = new Set()) {
    const fixture = dashboard();
    const { executor, sent } = engine(failing);
    const calls: RequestCall[] = [];
    const scheduler = requestScheduler(guardExecutor(executor), [fixture.request], statementTransport(executor), {
      batchMs: 0,
      onCall: (call) => calls.push(call),
    });
    const want = (q: AnyQuery) => {
      const r = q.render?.();
      return scheduler.want(q, r?.kind === 'query' ? r.text : '');
    };
    return { ...fixture, scheduler, want, calls, sent };
  }

  it('sends the sheets wanted at one moment as one call, and their slices to each', async () => {
    const { a, b, c, want, calls } = run();
    const [ta, tb, tc] = await Promise.all([want(a as AnyQuery), want(b as AnyQuery), want(c as AnyQuery)]);
    expect(calls).toEqual([{ request: 'request-1', statements: ['fused-1', 'c'], alone: false }]);
    expect(ta).toEqual(one('[A]', 'fused'));
    expect(tb).toEqual(one('[B]', 'fused'));
    expect(tc).toEqual(one('[C]', 'fused'));
  });

  it('sends again only the statements whose text a state change changes', async () => {
    const { store, view, a, b, c, want, calls } = run();
    await Promise.all([want(a as AnyQuery), want(b as AnyQuery), want(c as AnyQuery)]);
    store.set(view.id, 'apart');
    await Promise.all([want(a as AnyQuery), want(b as AnyQuery), want(c as AnyQuery)]);
    expect(calls.map((x) => x.statements)).toEqual([['fused-1', 'c'], ['a', 'b', 'c']]);
    store.set(view.id, 'fused');
    const [ta] = await Promise.all([want(a as AnyQuery), want(b as AnyQuery), want(c as AnyQuery)]);
    // Every text of the saved state is in the session's cache: no call.
    expect(calls).toHaveLength(2);
    expect(ta).toEqual(one('[A]', 'fused'));
  });

  it('fails the sheet whose statement fails, by name, and not its neighbours', async () => {
    const { store, view, a, b, c, want, calls } = run(new Set(['a']));
    store.set(view.id, 'apart');
    const [ra, rb, rc] = await Promise.allSettled([want(a as AnyQuery), want(b as AnyQuery), want(c as AnyQuery)]);
    expect(ra.status === 'rejected' && String(ra.reason)).toMatch(/query a: a run-time error/);
    expect(rb).toEqual({ status: 'fulfilled', value: one('[B]', 'apart') });
    expect(rc).toEqual({ status: 'fulfilled', value: one('[C]', 'apart') });
    // The statements after the failed one were not returned: each is sent again alone.
    expect(calls.map((x) => [x.statements, x.alone])).toEqual([
      [['a', 'b', 'c'], false],
      [['b'], true],
      [['c'], true],
    ]);
  });

  it('sends the members of a fused statement that fails again with their own texts, each drawing or failing alone', async () => {
    const { a, b, c, want, calls } = run(new Set(['b']));
    const [ra, rb, rc] = await Promise.allSettled([want(a as AnyQuery), want(b as AnyQuery), want(c as AnyQuery)]);
    expect(ra).toEqual({ status: 'fulfilled', value: one('[A]', 'fused') });
    expect(rb.status === 'rejected' && String(rb.reason)).toMatch(/query b: a run-time error/);
    expect(rc).toEqual({ status: 'fulfilled', value: one('[C]', 'fused') });
    expect(calls.map((x) => [x.statements, x.alone])).toEqual(
      expect.arrayContaining([
        [['fused-1', 'c'], false],
        [['a', 'b'], false],
      ]),
    );
  });

  it('asks again for a sheet that joined a waiting call when the sheet that first asked for it goes', async () => {
    const { a, c, request } = dashboard();
    const { executor, sent } = engine();
    let open = (): void => undefined;
    const opened = new Promise<void>((resolve) => { open = resolve; });
    const scheduler = requestScheduler(guardExecutor(executor, { maxInFlight: 1 }), [request], async (sending) => {
      await opened;
      return statementTransport(executor)(sending);
    }, { batchMs: 0 });
    const flushed = () => new Promise((resolve) => setTimeout(resolve, 5));
    const elsewhere = 'EVALUATE ROW ( "A", "elsewhere" )';
    const first = scheduler.want(c, 'EVALUATE ROW ( "C", "fused" )');
    await flushed();
    const abort = new AbortController();
    const gone = scheduler.want(a as AnyQuery, elsewhere, { signal: abort.signal }).catch((error: unknown) => error);
    await flushed();
    const joined = scheduler.want(a, elsewhere);
    await flushed();
    abort.abort();
    open();
    expect(await gone).toMatchObject({ kind: 'cancelled' });
    expect(await Promise.all([first, joined])).toEqual([one('[C]', 'fused'), one('[A]', 'elsewhere')]);
    expect(sent).toEqual(['c', 'a']);
  });

  it('sends a query no request holds, or whose text no request issues, alone', async () => {
    const { scheduler, a, calls, sent } = run();
    const other = defineQuery({ name: 'other', text: 'EVALUATE ROW ( "O", "x" )', fields: {} });
    expect(scheduler.holds('other')).toBe(false);
    await expect(scheduler.want(other as AnyQuery, other.text)).resolves.toEqual(one('[O]', 'x'));
    await expect(scheduler.want(a as AnyQuery, 'EVALUATE ROW ( "A", "elsewhere" )')).resolves.toEqual(one('[A]', 'elsewhere'));
    expect(calls).toEqual([
      { request: 'other', statements: ['other'], alone: false },
      { request: 'a', statements: ['a'], alone: false },
    ]);
    expect(sent).toEqual(['other', 'a']);
  });

  it('sends a served member outside the selected fused variant with its own text', async () => {
    const { a, b, c, group } = dashboard();
    const request = defineRequest({ name: 'request-1', issuers: [{ ...group, members: [a, b, c] }] });
    const { executor, sent } = engine();
    const calls: RequestCall[] = [];
    const scheduler = requestScheduler(guardExecutor(executor), [request], statementTransport(executor), {
      batchMs: 0,
      onCall: (call) => calls.push(call),
    });
    const want = (q: AnyQuery) => {
      const rendering = q.render?.();
      if (rendering?.kind !== 'query') throw new Error('expected a served member');
      return scheduler.want(q, rendering.text);
    };
    expect(scheduler.holds(c.name)).toBe(true);
    const [, , answer] = await Promise.all([want(a), want(b), want(c)]);
    expect(answer).toEqual(one('[C]', 'fused'));
    expect(calls.map((call) => call.statements)).toEqual([['fused-1'], ['c']]);
    expect(sent).toContain('c');
  });
});
