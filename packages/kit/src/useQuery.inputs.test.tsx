import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { dax, unserved } from './dax/fragment.js';
import type { RequestCall } from './executor.js';
import { defineQuery, type TabularResult } from './query.js';
import { defineRequest, statementTransport } from './requests.js';
import { InputStore } from './state/inputs.js';
import { enableStateProbe, type RfmStateProbe } from './state/probe.js';
import { ParameterControl } from './controls.js';
import { QueryProvider, useQuery, type QueryExecutor, type QueryRequests, type QueryState } from './useQuery.js';

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean | undefined;
}
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

function setup() {
  const store = new InputStore();
  const view = store.define('view', { id: 'p:view', caption: 'View', type: 'string', domain: { kind: 'list', values: ['YTD', 'QTD', 'MTD'] }, default: 'YTD' });
  const top = store.define('top', { id: 'p:top', caption: 'Top', type: 'integer', domain: { kind: 'range', min: 1, max: 100 }, default: 10 });
  const byView = defineQuery({
    name: 'byView',
    inputs: { view },
    query: ({ view }) => {
      switch (view) {
        case 'YTD':
          return dax`EVALUATE ROW ( "V", ${dax.string(view)} )`;
        case 'QTD':
          return dax`EVALUATE ROW ( "V (QTD)", ${dax.string(view)} )`.columns({ v: '[V (QTD)]' });
        default:
          return unserved('module:p:view in {"MTD"}', ['parameter:computedDimension']);
      }
    },
    fields: { v: { column: '[V]', type: 'string' } },
  });
  const byTop = defineQuery({
    name: 'byTop',
    inputs: { top },
    query: ({ top }) => dax`EVALUATE TOPN ( ${dax.integer(top)}, T )`,
    fields: { v: { column: '[V]', type: 'string' } },
  });
  return { store, view, top, byView, byTop };
}

const table = (column: string, value: string): TabularResult => ({ columns: [{ name: column }], rows: [[value]] });

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.useFakeTimers();
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.useRealTimers();
});

describe('useQuery with a module that reads inputs', () => {
  it('answers an empty Measure Names selection without a request, even with batching', async () => {
    const store = new InputStore();
    const names = store.defineFilter('names', {
      id: 'control:names',
      caption: 'Measure Names',
      shape: 'members',
      valueTypes: ['string'],
      source: { kind: 'control' },
      default: { kind: 'all' },
    });
    const byName = defineQuery({
      name: 'byName',
      inputs: { names },
      query: ({ names }) => names.kind === 'empty' ? dax.empty() : dax`EVALUATE ROW("V", 1)`,
      fields: { v: { column: '[V]', type: 'number' } },
    });
    const executor = vi.fn<QueryExecutor>(() => Promise.resolve({ columns: [{ name: '[V]' }], rows: [[1]] }));
    const onCall = vi.fn();
    const requests: QueryRequests = {
      modules: [defineRequest({ name: 'request-1', issuers: [byName] })],
      transport: statementTransport(executor),
      onCall,
    };
    const seen: QueryState<{ v: number | null }>[] = [];
    function Sheet() {
      seen.push(useQuery(byName));
      return null;
    }
    enableStateProbe();
    const probe = (globalThis as { __rfmState?: RfmStateProbe }).__rfmState;
    act(() => {
      root.render(<QueryProvider executor={executor} requests={requests} settleMs={0}><Sheet /></QueryProvider>);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    expect(seen.at(-1)).toEqual({ status: 'success', rows: [{ v: 1 }] });
    expect(executor).toHaveBeenCalledTimes(1);
    expect(onCall).toHaveBeenCalledTimes(1);
    probe?.clear();
    act(() => {
      names.set({ kind: 'empty' });
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    expect(seen.at(-1)).toEqual({ status: 'success', rows: [] });
    expect(executor).toHaveBeenCalledTimes(1);
    expect(onCall).toHaveBeenCalledTimes(1);
    expect(probe?.events()).toEqual([expect.objectContaining({ event: 'empty', name: 'byName' })]);
  });

  it('renders, settles, caches, shows unserved and follows only its own inputs', async () => {
    const { view, top, byView, byTop } = setup();
    const calls: string[] = [];
    const executor: QueryExecutor = ({ dax }) => {
      calls.push(dax);
      const m = /"(V(?: \(QTD\))?)", "(\w+)"/.exec(dax);
      return Promise.resolve(m ? table(`[${m[1] ?? ''}]`, m[2] ?? '') : table('[V]', 'top'));
    };
    const renders = { byView: 0, byTop: 0 };
    const seen: QueryState<{ v: string | null }>[] = [];
    function ViewSheet() {
      renders.byView += 1;
      seen.push(useQuery(byView));
      return null;
    }
    function TopSheet() {
      renders.byTop += 1;
      useQuery(byTop);
      return null;
    }
    enableStateProbe();
    const probe = (globalThis as { __rfmState?: RfmStateProbe }).__rfmState;
    await act(async () => {
      root.render(
        <QueryProvider executor={executor} settleMs={100}>
          <ViewSheet />
          <TopSheet />
        </QueryProvider>,
      );
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(calls).toEqual(['EVALUATE ROW ( "V", "YTD" )', 'EVALUATE TOPN ( 10, T )']);
    expect(seen.at(-1)).toEqual({ status: 'success', rows: [{ v: 'YTD' }] });

    // Another sheet's input: this sheet neither re-renders nor re-queries.
    const before = renders.byView;
    await act(async () => {
      top.set(20);
      await vi.advanceTimersByTimeAsync(200);
    });
    expect(renders.byView).toBe(before);
    expect(calls.slice(2)).toEqual(['EVALUATE TOPN ( 20, T )']);

    // A control that changes continuously: only the value it settles on is queried.
    probe?.clear();
    await act(async () => {
      view.set('MTD');
      await vi.advanceTimersByTimeAsync(50);
      view.set('QTD');
      await vi.advanceTimersByTimeAsync(50);
    });
    expect(seen.at(-1)).toEqual({ status: 'loading' });
    expect(calls).toHaveLength(3);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
    });
    expect(calls.slice(3)).toEqual(['EVALUATE ROW ( "V (QTD)", "QTD" )']);
    expect(seen.at(-1)).toEqual({ status: 'success', rows: [{ v: 'QTD' }] });
    expect(probe?.events().map((e) => e.event)).toEqual(['issued', 'drawn']);

    // Unserved: shown, nothing sent.
    await act(async () => {
      view.set('MTD');
      await vi.advanceTimersByTimeAsync(150);
    });
    expect(calls).toHaveLength(4);
    expect(seen.at(-1)).toEqual({ status: 'unserved', check: 'module:p:view in {"MTD"}', constructs: ['parameter:computedDimension'] });
    expect(probe?.events().at(-1)).toMatchObject({ event: 'unserved', name: 'byView', check: 'module:p:view in {"MTD"}' });

    // Back to a state the session has seen: drawn from the cache, nothing sent.
    await act(async () => {
      view.set('YTD');
      await vi.advanceTimersByTimeAsync(150);
    });
    expect(calls).toHaveLength(4);
    expect(seen.at(-1)).toEqual({ status: 'success', rows: [{ v: 'YTD' }] });
    expect(probe?.events().at(-2)).toMatchObject({ event: 'issued', cached: true, text: 'EVALUATE ROW ( "V", "YTD" )' });
  });

  it('never draws the result of a superseded state', async () => {
    const { view, byView } = setup();
    const pending: { dax: string; resolve: (t: TabularResult) => void }[] = [];
    const executor: QueryExecutor = ({ dax }) =>
      new Promise((resolve) => {
        pending.push({ dax, resolve });
      });
    const seen: QueryState<{ v: string | null }>[] = [];
    function ViewSheet() {
      seen.push(useQuery(byView));
      return null;
    }
    await act(async () => {
      root.render(
        <QueryProvider executor={executor} settleMs={0}>
          <ViewSheet />
        </QueryProvider>,
      );
      await vi.advanceTimersByTimeAsync(0);
    });
    await act(async () => {
      view.set('QTD');
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(pending.map((p) => p.dax)).toEqual(['EVALUATE ROW ( "V", "YTD" )', 'EVALUATE ROW ( "V (QTD)", "QTD" )']);
    await act(async () => {
      pending[0]?.resolve(table('[V]', 'YTD'));
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(seen.every((s) => s.status !== 'success')).toBe(true);
    await act(async () => {
      pending[1]?.resolve(table('[V (QTD)]', 'QTD'));
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(seen.at(-1)).toEqual({ status: 'success', rows: [{ v: 'QTD' }] });
  });

  it('sends the sheets of a dashboard as one request, and again only what a state change changes', async () => {
    const { view, byView, byTop } = setup();
    const executor: QueryExecutor = ({ dax }) => {
      const m = /"(V(?: \(QTD\))?)", "(\w+)"/.exec(dax);
      return Promise.resolve(m ? table(`[${m[1] ?? ''}]`, m[2] ?? '') : table('[V]', 'top'));
    };
    const calls: RequestCall[] = [];
    const requests: QueryRequests = {
      modules: [defineRequest({ name: 'request-1', issuers: [byView, byTop] })],
      transport: statementTransport(executor),
      onCall: (call) => calls.push(call),
    };
    const seen: QueryState<{ v: string | null }>[] = [];
    function ViewSheet() {
      seen.push(useQuery(byView));
      return null;
    }
    function TopSheet() {
      useQuery(byTop);
      return null;
    }
    act(() => {
      root.render(
        <QueryProvider executor={executor} settleMs={0} requests={requests}>
          <ViewSheet />
          <TopSheet />
        </QueryProvider>,
      );
    });
    // The sheets' effects run as the render commits: their wants are collected for one batch.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    expect(calls).toEqual([{ request: 'request-1', statements: ['byView', 'byTop'], alone: false }]);
    expect(seen.at(-1)).toEqual({ status: 'success', rows: [{ v: 'YTD' }] });
    await act(async () => {
      view.set('QTD');
      await vi.advanceTimersByTimeAsync(0);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    expect(calls.slice(1)).toEqual([{ request: 'request-1', statements: ['byView'], alone: false }]);
    expect(seen.at(-1)).toEqual({ status: 'success', rows: [{ v: 'QTD' }] });
  });

  it('loads with a refused default: the sheet that reads it shows its error, its neighbours are sent and drawn', async () => {
    const { store, byTop } = setup();
    const odd = store.define('odd', { id: 'p:odd', caption: 'Odd', type: 'string', domain: { kind: 'list', values: ['a'] }, default: 'b' });
    const byOdd = defineQuery({
      name: 'byOdd',
      inputs: { odd },
      query: ({ odd }) => dax`EVALUATE ROW ( "V", ${dax.string(odd)} )`,
      fields: { v: { column: '[V]', type: 'string' } },
    });
    const executor: QueryExecutor = ({ dax }) => {
      const m = /"V", "(\w+)"/.exec(dax);
      return Promise.resolve(table('[V]', m?.[1] ?? 'top'));
    };
    const calls: RequestCall[] = [];
    const requests: QueryRequests = {
      modules: [defineRequest({ name: 'request-1', issuers: [byOdd, byTop] })],
      transport: statementTransport(executor),
      onCall: (call) => calls.push(call),
    };
    const seen: { odd?: QueryState<{ v: string | null }>; top?: QueryState<{ v: string | null }> } = {};
    function OddSheet() {
      seen.odd = useQuery(byOdd);
      return null;
    }
    function TopSheet() {
      seen.top = useQuery(byTop);
      return null;
    }
    act(() => {
      root.render(
        <QueryProvider executor={executor} settleMs={0} requests={requests}>
          <OddSheet />
          <TopSheet />
        </QueryProvider>,
      );
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    expect(calls).toEqual([{ request: 'request-1', statements: ['byTop'], alone: false }]);
    expect(seen.top).toEqual({ status: 'success', rows: [{ v: 'top' }] });
    expect(seen.odd?.status).toBe('error');
    expect(seen.odd?.status === 'error' && seen.odd.error.message).toMatch(/refused: Odd: b is not one of its values/);
    expect(byOdd.text).toBe('EVALUATE ROW ( "V", "b" )');

    // A valid value lifts the refusal: the sheet is sent and drawn.
    await act(async () => {
      odd.set('a');
      await vi.advanceTimersByTimeAsync(0);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
    expect(calls.slice(1)).toEqual([{ request: 'request-1', statements: ['byOdd'], alone: false }]);
    expect(seen.odd).toEqual({ status: 'success', rows: [{ v: 'a' }] });
  });

  it('renders for a plan state, and the saved text is its default rendering', () => {
    const { byView } = setup();
    expect(byView.text).toBe('EVALUATE ROW ( "V", "YTD" )');
    expect(byView.render?.({ 'p:view': { kind: 'string', value: 'QTD' } })).toMatchObject({ kind: 'query', columnNames: { v: '[V (QTD)]' } });
    expect(byView.render?.({ 'p:view': { kind: 'string', value: 'MTD' } })).toMatchObject({ kind: 'unserved' });
    expect(() => byView.render?.({ 'p:view': { kind: 'integer', value: 1 } })).toThrow(/no value of type string/);
  });
});

describe('useQuery with a parameter that opens on a field value', () => {
  function opening() {
    const store = new InputStore();
    const start = store.define('start', {
      id: 'p:start',
      caption: 'Start',
      type: 'date',
      domain: { kind: 'any' },
      default: '2021-09-01',
      opening: { kind: 'query', query: 'opening-start', dax: 'EVALUATE ROW ( "v", MAX ( T[d] ) )', column: '[v]' },
    });
    const byStart = defineQuery({
      name: 'byStart',
      inputs: { start },
      query: ({ start }) => dax`EVALUATE ROW ( "V", ${dax.date(start)} )`,
      fields: { v: { column: '[V]', type: 'string' } },
    });
    return { store, start, byStart };
  }

  it('sends the opening query first, then queries for the value it opened on', async () => {
    const { store, byStart } = opening();
    const calls: string[] = [];
    const executor: QueryExecutor = ({ name, dax }) => {
      calls.push(name);
      return Promise.resolve(name === 'opening-start' ? table('[v]', '2021-12-01T00:00:00') : table('[V]', dax));
    };
    const seen: QueryState<{ v: string | null }>[] = [];
    function Sheet() {
      seen.push(useQuery(byStart));
      return null;
    }
    await act(async () => {
      root.render(
        <QueryProvider executor={executor} settleMs={100} store={store}>
          <Sheet />
        </QueryProvider>,
      );
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(calls).toEqual(['opening-start']);
    expect(seen.at(-1)).toEqual({ status: 'loading' });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
    });
    expect(calls).toEqual(['opening-start', 'byStart']);
    expect(seen.at(-1)).toEqual({ status: 'success', rows: [{ v: expect.stringMatching(/2021, 12, 0?1/) as string }] });
  });

  it('shows the refusal on each sheet that reads it and on its control, when the answer is not one value', async () => {
    const { store, start, byStart } = opening();
    const calls: string[] = [];
    const executor: QueryExecutor = ({ name }) => {
      calls.push(name);
      return Promise.resolve({ columns: [{ name: '[v]' }], rows: [] });
    };
    const seen: QueryState<{ v: string | null }>[] = [];
    function Sheet() {
      seen.push(useQuery(byStart));
      return null;
    }
    await act(async () => {
      root.render(
        <QueryProvider executor={executor} settleMs={100} store={store}>
          <Sheet />
          <ParameterControl id="start" input={start} mode="typeIn" />
        </QueryProvider>,
      );
      await vi.advanceTimersByTimeAsync(0);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
    });
    expect(calls).toEqual(['opening-start']);
    const last = seen.at(-1);
    expect(last?.status).toBe('error');
    expect(last?.status === 'error' ? last.error.message : '').toMatch(/parameter:fieldDefault: .*0 rows, not one/);
    expect(host.querySelector('[role="status"]')?.textContent).toMatch(/parameter:fieldDefault: .*0 rows, not one/);
  });
});
