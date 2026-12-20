import { act, type ReactElement } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { dualAxis, field, unpivotedMeasures, type Field } from './fields.js';
import { Chart, Layer, describeChart, type ChartProps } from './grammar/Chart.js';
import { colorScale } from './grammar/scales.js';
import type { ChartDescription } from './grammar/types.js';
import { MARK_BUDGET, chromeLines, withinBudget } from './grammar/window.js';
import { Dashboard, Zone } from './layout.js';
import { PROBE_VERSION, disableProbe, enableProbe, type ProbeChart, type ProbeSnapshot } from './probe.js';
import type { Row } from './render.js';
import { DEFAULT_ROW_HEIGHT, ScrollingTable } from './ScrollingTable.js';

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean | undefined;
}
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  enableProbe();
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  disableProbe();
});

const snap = (): ProbeSnapshot => globalThis.__rfmProbe?.snapshot() ?? { version: PROBE_VERSION, charts: [], components: [] };

async function render(element: ReactElement): Promise<ProbeChart> {
  await act(async () => {
    root.render(element);
    await Promise.resolve();
  });
  await vi.waitFor(() => expect(snap().charts.every((c) => c.status !== 'pending')).toBe(true), { timeout: 60_000 });
  const chart = snap().charts[0];
  if (!chart) throw new Error('no chart');
  return chart;
}

const marks = (chart: ProbeChart): number => chart.layers.reduce((n, l) => n + l.items.length, 0);

// A table made of marks: a row per id, six columns, each a shape mark on a constant axis labelled
// by a field, which is how authors draw a table Tableau scrolls.
const id = field('id', 'number', { role: 'dimension', title: 'Id' });
const name = field('name', 'string', { title: 'Name' });
const zeros = [0, 1, 2, 3, 4, 5].map((i) => field(`zero${i}`, 'number', { title: `AVG(0) ${i}` }));
const tableRows = (n: number): Row[] =>
  Array.from({ length: n }, (_, i) => ({ id: i + 1, name: `n${i + 1}`, ...Object.fromEntries(zeros.map((z) => [z.name, 0])) }));
const layers = zeros.map((z) => <Layer key={z.name} mark="shape" measure={z} label={name.discrete} />);

describe('ScrollingTable', () => {
  it('reports only kept Measure Names members, including one outside the scrolling window', async () => {
    const mv = unpivotedMeasures(field('measureNames', 'string'), field('measureValues', 'number'), [
      { key: 'z', title: 'Zulu' },
      { key: 'a', title: 'Amber' },
      { key: 'c', title: 'Central' },
    ]);
    const color = colorScale.categorical(mv.names.discrete, { members: ['Zulu', 'Amber', 'Central'] });
    const data = tableRows(10).map((r, i) => ({ ...r, measureNames: i < 9 ? 'a' : 'c', measureValues: i + 1 }));
    const chart = await render(
      <ScrollingTable id="kept-measures" data={data} rows={[id.discrete]} columns={[mv.values.continuous]} width={600} height={100} keptMeasureNames={['Amber', 'Central']}>
        <Layer mark="bar" color={color} />
      </ScrollingTable>,
    );
    expect(chart.window).toMatchObject({ by: 'headers', total: data.length });
    expect(chart.window?.shown).toBeLessThan(data.length);
    expect(chart.scales.find((s) => s.name === 'color')?.domain).toEqual(['Amber', 'Central']);
  });

  it('draws only the rows in view of a table of 75,000 rows, and says which', async () => {
    const data = tableRows(75_000);
    const chart = await render(
      <ScrollingTable id="t" data={data} rows={[id.discrete]} columns={zeros.map((z) => z.continuous)} width={600} height={400}>
        {layers}
      </ScrollingTable>,
    );
    const available = 400 - 2 * 20;
    const full = Math.floor(available / 20);
    const shown = Math.ceil(available / 20);
    expect(chart.status).toBe('rendered');
    expect(chart.window).toEqual({ by: 'headers', first: 0, shown, total: 75_000 });
    expect(marks(chart)).toBeLessThanOrEqual(2 * zeros.length * shown);
    const scroller = host.querySelector<HTMLDivElement>('[data-rfm-scroll="t"]');

    // Scrolled to the end, it draws the last rows.
    Object.defineProperty(scroller, 'scrollTop', { value: 75_000 * DEFAULT_ROW_HEIGHT, configurable: true });
    await act(async () => {
      scroller?.dispatchEvent(new Event('scroll', { bubbles: true }));
      await Promise.resolve();
    });
    await vi.waitFor(() => expect(snap().charts[0]?.window?.first).toBe(75_000 - full));
    await vi.waitFor(() => {
      const ids = snap().charts[0]?.layers.flatMap((l) => l.items.map((item) => (item.datum as Record<string, unknown> | null)?.['id']));
      expect(Math.min(...(ids as number[]))).toBe(75_000 - full + 1);
    });
  }, 120_000);

  it("keeps the workbook's row height and draws the row cut by the zone's edge", async () => {
    const chart = await render(
      <ScrollingTable id="pitch" rowHeight={89} data={tableRows(20)} rows={[id.discrete]} width={600} height={461}>
        <Layer mark="text" label={name.discrete} />
      </ScrollingTable>,
    );
    expect(chart.status).toBe('rendered');
    expect(chart.window).toEqual({ by: 'headers', first: 0, shown: 6, total: 20 });
    const element = host.querySelector<HTMLElement>('[data-rfm-chart="pitch"]');
    const clip = element?.closest<HTMLElement>('[style*="sticky"]');
    expect(element?.style.height).toBe('534px');
    expect(clip?.style.height).toBe('461px');
    expect(clip?.style.overflow).toBe('hidden');

    const scroller = host.querySelector<HTMLDivElement>('[data-rfm-scroll="pitch"]');
    Object.defineProperty(scroller, 'scrollTop', { value: 15 * 89, configurable: true });
    await act(async () => {
      scroller?.dispatchEvent(new Event('scroll', { bubbles: true }));
      await Promise.resolve();
    });
    await vi.waitFor(() => {
      const last = snap().charts[0];
      expect(last?.window).toEqual({ by: 'headers', first: 15, shown: 5, total: 20 });
      const ids = last?.layers.flatMap((layer) => layer.items.map((item) => (item.datum as Row | null)?.['id']));
      expect(new Set(ids)).toEqual(new Set([16, 17, 18, 19, 20]));
      expect(element?.style.height).toBe('445px');
    });
  });

  it('lists every row header in the evidence, those scrolled out of view too', async () => {
    const group = field('group', 'string', { role: 'dimension', title: 'Group' });
    const zero = zeros[0] as Field;
    const data = Array.from({ length: 20 }, (_, i) => ({ group: `g${Math.floor(i / 5) + 1}`, name: `n${String(i + 1).padStart(2, '0')}`, zero0: 0 }));
    const chart = await render(
      <Dashboard id="d" width={400} height={200}>
        <Zone id="z" rect={[0, 0, 400, 200]}>
          <ScrollingTable id="t" data={data} rows={[group.discrete, name.discrete]} columns={[zero.continuous]}>
            <Layer mark="shape" measure={zero} />
          </ScrollingTable>
        </Zone>
      </Dashboard>,
    );
    expect(chart.window?.shown).toBeLessThan(20);
    const headers = globalThis.__rfmProbe?.evidence('[data-rfm-dashboard]').axes[0]?.headers.find((h) => h.position === 'left');
    expect(headers?.labels).toEqual([...['g1', 'g2', 'g3', 'g4'], ...data.map((r) => r.name)]);
    expect(headers?.levels).toEqual([4, 20]);
  });

  it('lists each row once in the evidence when the rows in view hold every combination of theirs', async () => {
    const group = field('group', 'string', { role: 'dimension', title: 'Group' });
    const zero = zeros[0] as Field;
    const data = Array.from({ length: 20 }, (_, i) => ({ group: `g${Math.floor(i / 5) + 1}`, name: `n${String(i + 1).padStart(2, '0')}`, zero0: 0 }));
    const chart = await render(
      <Dashboard id="d" width={400} height={60}>
        <Zone id="z" rect={[0, 0, 400, 60]}>
          <ScrollingTable id="t" data={data} rows={[group.discrete, name.discrete]} columns={[zero.continuous]}>
            <Layer mark="shape" measure={zero} />
          </ScrollingTable>
        </Zone>
      </Dashboard>,
    );
    expect(chart.window?.shown).toBe(1);
    const headers = globalThis.__rfmProbe?.evidence('[data-rfm-dashboard]').axes[0]?.headers.find((h) => h.position === 'left');
    expect(headers?.levels).toEqual([4, 20]);
  });

  it('is a plain chart when every row fits', async () => {
    const chart = await render(
      <ScrollingTable id="t" data={tableRows(5)} rows={[id.discrete]} columns={zeros.map((z) => z.continuous)} width={600} height={400}>
        {layers}
      </ScrollingTable>,
    );
    expect(chart.window).toBeNull();
    expect(host.querySelector('[data-rfm-scroll]')).toBeNull();
  });

  it('spends no lines on a dual axis whose axes are hidden', () => {
    const [a, b] = [zeros[0], zeros[1]] as [Field, Field];
    const desc = (visible: boolean): ChartDescription => ({
      id: 't',
      rows: [id.discrete],
      columns: [dualAxis(a.continuous, b.continuous)],
      layers: [],
      axes: [a, b].map((f) => ({ field: f, visible })),
    });
    expect(chromeLines(desc(false))).toBe(0);
    expect(chromeLines(desc(true))).toBe(2);
  });
});

describe('the mark budget', () => {
  it('bounds what a chart draws to its first rows and states the omission', async () => {
    const data = tableRows(20_000);
    const element = (
      <Chart id="c" data={data} rows={[id.discrete]} columns={zeros.map((z) => z.continuous)} width={600} height={400}>
        {layers}
      </Chart>
    );
    const bounded = withinBudget(data, describeChart(element.props as ChartProps));
    const shown = Math.floor(MARK_BUDGET / zeros.length);
    expect(bounded.rows).toHaveLength(shown);
    expect(bounded.window).toEqual({ by: 'rows', first: 0, shown, total: 20_000 });
    expect(withinBudget(data.slice(0, shown), describeChart(element.props as ChartProps)).window).toBeNull();

    const chart = await render(element);
    expect(chart.window).toEqual(bounded.window);
    expect(host.querySelector('[data-rfm-omission]')?.textContent).toBe(`Draws the first ${shown.toLocaleString('en-US')} of 20,000 rows`);
  }, 300_000);
});
