import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Dashboard, Zone, useZoneSize } from './layout.js';
import { daxLiteral, defineQuery, type TabularResult } from './query.js';
import { enableStateProbe, type RfmStateProbe } from './state/probe.js';
import { QueryProvider, useQuery, type QueryExecutor, type QueryState } from './useQuery.js';

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean | undefined;
}
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const totals = defineQuery({
  name: 'totals',
  text: 'EVALUATE ROW ( "Units", {{units}} )',
  slots: (p: { units: number }) => ({ units: daxLiteral.number(p.units) }),
  fields: { units: { column: '[Units]', type: 'number' } },
});

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

function deferred(): { promise: Promise<TabularResult>; resolve: (t: TabularResult) => void } {
  let resolve!: (t: TabularResult) => void;
  const promise = new Promise<TabularResult>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

describe('useQuery', () => {
  it('runs the bound DAX and ignores a result for superseded parameters', async () => {
    const calls: string[] = [];
    const pending: ReturnType<typeof deferred>[] = [];
    const executor: QueryExecutor = ({ dax }) => {
      calls.push(dax);
      const d = deferred();
      pending.push(d);
      return d.promise;
    };
    const seen: QueryState<{ units: number | null }>[] = [];
    function Probe({ units }: { units: number }) {
      seen.push(useQuery(totals, { units }));
      return null;
    }

    act(() => root.render(<QueryProvider executor={executor}><Probe units={1} /></QueryProvider>));
    act(() => root.render(<QueryProvider executor={executor}><Probe units={2} /></QueryProvider>));
    expect(calls).toEqual(['EVALUATE ROW ( "Units", 1 )', 'EVALUATE ROW ( "Units", 2 )']);

    await act(async () => {
      pending[0]?.resolve({ columns: [{ name: '[Units]' }], rows: [[1]] });
      await Promise.resolve();
    });
    expect(seen.at(-1)).toEqual({ status: 'loading' });
    await act(async () => {
      pending[1]?.resolve({ columns: [{ name: '[Units]' }], rows: [[2]] });
      await Promise.resolve();
    });
    expect(seen.at(-1)).toEqual({ status: 'success', rows: [{ units: 2 }] });
  });

  it('reports executor and decode failures as errors', async () => {
    const seen: QueryState<{ units: number | null }>[] = [];
    function Probe() {
      seen.push(useQuery(totals, { units: 1 }));
      return null;
    }
    await act(async () => {
      root.render(<QueryProvider executor={() => Promise.resolve({ columns: [{ name: '[Other]' }], rows: [] })}><Probe /></QueryProvider>);
      await Promise.resolve();
    });
    const last = seen.at(-1);
    expect(last?.status).toBe('error');
    expect(last?.status === 'error' && last.error.message).toMatch(/no column \[Units\]/);
  });

  it('runs a query without parameters when called without them', async () => {
    const fixed = defineQuery({ name: 'fixed', text: 'EVALUATE ROW ( "Units", 3 )', fields: { units: { column: '[Units]', type: 'number' } } });
    const seen: QueryState<{ units: number | null }>[] = [];
    function Probe() {
      seen.push(useQuery(fixed));
      return null;
    }
    await act(async () => {
      root.render(<QueryProvider executor={({ dax }) => Promise.resolve({ columns: [{ name: '[Units]' }], rows: [[dax.length > 0 ? 3 : 0]] })}><Probe /></QueryProvider>);
      await Promise.resolve();
    });
    expect(seen.at(-1)).toEqual({ status: 'success', rows: [{ units: 3 }] });
  });

  it('sends nothing for a query not written yet, unless the provider answers queries by name', async () => {
    enableStateProbe();
    const probe = (globalThis as { __rfmState?: RfmStateProbe }).__rfmState;
    probe?.clear();
    const unwritten = defineQuery({ name: 'unwritten', fields: { units: { column: '[Units]', type: 'number' } } });
    const sent: { name: string; dax: string }[] = [];
    const executor: QueryExecutor = ({ name, dax }) => {
      sent.push({ name, dax });
      return Promise.resolve({ columns: [{ name: '[Units]' }], rows: [[3]] });
    };
    const seen: QueryState<{ units: number | null }>[] = [];
    function Probe() {
      seen.push(useQuery(unwritten));
      return null;
    }
    await act(async () => {
      root.render(<QueryProvider executor={executor}><Probe /></QueryProvider>);
      await Promise.resolve();
    });
    expect(sent).toEqual([]);
    expect(seen.at(-1)).toEqual({ status: 'unwritten' });
    expect(probe?.events()).toMatchObject([{ event: 'unwritten', name: 'unwritten' }]);

    await act(async () => {
      root.render(<QueryProvider executor={executor} sendUnwritten><Probe /></QueryProvider>);
      await Promise.resolve();
    });
    expect(sent).toEqual([{ name: 'unwritten', dax: '' }]);
    expect(seen.at(-1)).toEqual({ status: 'success', rows: [{ units: 3 }] });
  });

  it('marks when a query is sent and when its answer has settled', async () => {
    performance.clearMarks();
    const fixed = defineQuery({ name: 'marked', text: 'EVALUATE ROW ( "Units", 3 )', fields: { units: { column: '[Units]', type: 'number' } } });
    function Probe() {
      useQuery(fixed);
      return null;
    }
    await act(async () => {
      root.render(<QueryProvider executor={() => Promise.resolve({ columns: [{ name: '[Units]' }], rows: [[3]] })}><Probe /></QueryProvider>);
      await Promise.resolve();
    });
    const marks = performance.getEntriesByType('mark').map((m) => m.name).filter((n) => n.startsWith('rfm:query:marked:'));
    expect(marks).toEqual(['rfm:query:marked:sent', 'rfm:query:marked:settled']);
  });

  it('reports a throttled query as late, not as empty, while it waits to be retried', async () => {
    vi.useFakeTimers();
    try {
      const fixed = defineQuery({ name: 'busy', text: 'EVALUATE ROW ( "Units", 3 )', fields: { units: { column: '[Units]', type: 'number' } } });
      const seen: QueryState<{ units: number | null }>[] = [];
      function Probe() {
        seen.push(useQuery(fixed));
        return null;
      }
      let calls = 0;
      const executor: QueryExecutor = () => {
        calls += 1;
        return calls === 1
          ? Promise.reject(Object.assign(new Error('Too Many Requests'), { status: 429 }))
          : Promise.resolve({ columns: [{ name: '[Units]' }], rows: [[3]] });
      };
      const limits = { delaysMs: [1_000], jitter: (ms: number) => ms };
      await act(async () => {
        root.render(<QueryProvider executor={executor} limits={limits}><Probe /></QueryProvider>);
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(seen.at(-1)).toEqual({ status: 'loading', retrying: { attempt: 1, delayMs: 1_000 } });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_000);
      });
      expect(seen.at(-1)).toEqual({ status: 'success', rows: [{ units: 3 }] });
      expect(calls).toBe(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it('marks a query that failed, so that a timed load can tell it drew no data', async () => {
    performance.clearMarks();
    const failing = defineQuery({ name: 'failing', text: 'EVALUATE ROW ( "Units", 3 )', fields: { units: { column: '[Units]', type: 'number' } } });
    const undecodable = defineQuery({ name: 'undecodable', text: 'EVALUATE ROW ( "Units", 3 )', fields: { units: { column: '[Units]', type: 'number' } } });
    function Probe() {
      useQuery(failing);
      useQuery(undecodable);
      return null;
    }
    const executor: QueryExecutor = ({ name }) =>
      name === 'failing' ? Promise.reject(new Error('HTTP 429')) : Promise.resolve({ columns: [{ name: '[Other]' }], rows: [] });
    await act(async () => {
      root.render(<QueryProvider executor={executor}><Probe /></QueryProvider>);
      await Promise.resolve();
    });
    const marks = (query: string) =>
      performance.getEntriesByType('mark').map((m) => m.name).filter((n) => n.startsWith(`rfm:query:${query}:`));
    expect(marks('failing')).toEqual(['rfm:query:failing:sent', 'rfm:query:failing:failed', 'rfm:query:failing:settled']);
    expect(marks('undecodable')).toEqual(['rfm:query:undecodable:sent', 'rfm:query:undecodable:failed', 'rfm:query:undecodable:settled']);
  });
});

describe('Dashboard and Zone', () => {
  it('place zones at fixed pixel rectangles and expose the zone size', () => {
    function Size() {
      const size = useZoneSize();
      return <span>{size ? `${size.width}x${size.height}` : 'none'}</span>;
    }
    act(() =>
      root.render(
        <Dashboard id="overview" width={800} height={600}>
          <Zone id="kpi" rect={[16, 24, 200, 90]}>
            <Size />
          </Zone>
        </Dashboard>,
      ),
    );
    const dashboard = host.querySelector<HTMLElement>('[data-rfm-dashboard="overview"]');
    const zone = host.querySelector<HTMLElement>('[data-rfm-zone="kpi"]');
    expect(dashboard?.style.width).toBe('800px');
    expect(zone?.style.cssText).toBe('position: absolute; left: 16px; top: 24px; width: 200px; height: 90px;');
    expect(zone?.textContent).toBe('200x90');
  });
});
