import { act, type ReactElement } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { dualAxis, field, unpivotedMeasures, type Field } from './fields.js';
import { formats } from './format.js';
import { Chart, Header, Layer, describeChart, type ChartProps } from './grammar/Chart.js';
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

function nestedRows(twoColumns = false, fixedShape = false): ChartProps {
  const region = field('region', 'string');
  const group = field('group', 'string');
  const section = field('section', 'string');
  const metric = field('metric', 'string');
  const amount = field('amount', 'number');
  const columns = twoColumns ? [['A', 'Count'], ['A', 'Weight'], ['B', 'Count']] : [['A', 'Count'], ['A', 'Weight']];
  return {
    id: 'nested-rows', width: 480,
    data: tableRows(12).flatMap((row, i) => columns.map(([section, metric]) => ({
      ...row, region: `r${Math.floor(i / 4)}`, group: `g${Math.floor(i / 2)}`, section, metric, amount: i,
    }))),
    rows: [region.discrete, group.discrete, name.discrete],
    columns: twoColumns ? [section.discrete, metric.discrete] : [metric.discrete],
    children: <>{fixedShape && <Layer mark="shape" size={324} />}<Layer mark="text" label={amount.continuous} /></>,
  };
}

type TestMark = ProbeChart['layers'][number]['items'][number];
const datum = (p: TestMark, k: string) => p.datum !== null && typeof p.datum === 'object' && !Array.isArray(p.datum)
  ? p.datum[k] : undefined;
const centre = (p: TestMark) => p.bounds.y + p.bounds.height / 2;
const textValues = (chart: ProbeChart) => chart.layers.filter((l) => l.markType === 'text' && l.name?.startsWith('rfm_layer_'))
  .flatMap((l) => l.items);
const rowCentre = (chart: ProbeChart, row: string) => {
  const value = textValues(chart).find((p) => datum(p, 'name') === row);
  if (!value) throw new Error(`no value for ${row}`);
  return centre(value);
};

async function scrollNestedTo(first: number): Promise<ProbeChart> {
  const scroller = host.querySelector<HTMLDivElement>('[data-rfm-scroll="nested-rows"]');
  if (!scroller) throw new Error('test data did not scroll');
  scroller.scrollTop = first * DEFAULT_ROW_HEIGHT;
  act(() => {
    scroller.dispatchEvent(new Event('scroll', { bubbles: true }));
  });
  return vi.waitFor(() => {
    const chart = snap().charts[0];
    if (chart?.status !== 'rendered' || chart.window?.first !== first) throw new Error('window not drawn');
    rowCentre(chart, `n${first + 1}`);
    return chart;
  });
}

describe('ScrollingTable', () => {
  it('keeps automatic number text over the filtered view while scrolling', async () => {
    const props = nestedRows(true);
    const amount = field('amount', 'number', { real: true });
    const fixed = field('fixed', 'number', { format: formats.integer });
    const data = props.data.map((r) => {
      const n = r['name'];
      const value = n === 'n1' ? 404 : n === 'n2' || n === 'n10' ? 6 : n === 'n12' ? 8 : 0;
      return { ...r, amount: value, fixed: value };
    });
    const layer = <Layer mark="text" label={amount.continuous} tooltip={fixed.continuous} />;
    const strings = (chart: ProbeChart, row: string) => {
      const value = textValues(chart).find((p) => datum(p, 'name') === row);
      if (!value) throw new Error(`no value for ${row}`);
      return [datum(value, '__rfm_label_0'), datum(value, '__rfm_tooltip_0')];
    };
    const first = await render(<ScrollingTable {...props} data={data} height={124}>{layer}</ScrollingTable>);
    const last = await scrollNestedTo(8);
    expect([strings(first, 'n2'), strings(last, 'n10')]).toEqual([['6.0', 'fixed:\t6'], ['6.0', 'fixed:\t6']]);
    const filtered = await render(<ScrollingTable {...props} data={data.filter((r) => r.amount < 404)} height={124}>{layer}</ScrollingTable>);
    expect(strings(filtered, 'n10')[0]).toBe('6.000');
    const fits = await render(<ScrollingTable {...props} data={data.slice(-4)} height={124}>{layer}</ScrollingTable>);
    expect(fits.window).toBeNull();
    expect(strings(fits, 'n12')[0]).toBe('8.000');
  });

  it.each([undefined, 'Fruit'])('shows the same rows when the chart says that it leaves something out, title %s', async (title) => {
    const props = { ...nestedRows(), title };
    const gutter = vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(12);
    const plain = await render(<ScrollingTable {...props} height={124} />).finally(() => gutter.mockRestore());
    const marked = await render(<ScrollingTable {...props} height={124} omission="A line is missing" />);
    expect(marked.window).toEqual(plain.window);
    expect(host.querySelector('[data-rfm-scroll] [data-rfm-omission] > button')?.getAttribute('aria-label')).toBe('A line is missing');
    expect(host.querySelector('[data-rfm-scroll] [data-rfm-chart]')).toHaveProperty('style.width', '468px');
    const fits = title ? 280 : 260;
    expect((await render(<ScrollingTable {...props} height={fits} omission="A line is missing" />)).window).toBeNull();
    expect((await render(<ScrollingTable {...props} height={fits - 1} omission="A line is missing" />)).window).not.toBeNull();
  });

  it('fits the last window the same when the chart says that it leaves something out', async () => {
    const pitch = async (height: number, omission?: string): Promise<number> => {
      await render(<ScrollingTable {...nestedRows()} height={height} omission={omission} />);
      const chart = await scrollNestedTo(4);
      return rowCentre(chart, 'n12') - rowCentre(chart, 'n11');
    };
    const plain = await pitch(184);
    expect(plain).toBeLessThan(20);
    expect(await pitch(184, 'A line is missing')).toBeCloseTo(plain);
  });

  it('gives a whole-number window decimals when the filtered view has fractional values', async () => {
    const props = nestedRows(true);
    const amount = field('amount', 'number');
    const data = props.data.map((r) => ({ ...r, amount: r.name === 'n12' ? 2.5 : 2 }));
    const chart = await render(
      <ScrollingTable {...props} data={data} height={124}>
        <Layer mark="text" label={amount.continuous} />
      </ScrollingTable>,
    );
    expect(chart.window).toMatchObject({ first: 0 });
    const labels = textValues(chart);
    expect(new Set(labels.map((mark) => datum(mark, 'amount')))).toEqual(new Set([2]));
    expect(new Set(labels.map((mark) => datum(mark, '__rfm_label_0')))).toEqual(new Set(['2.0000']));
  });

  it.each([
    { shelf: 'rows', namesInWindow: ['Ratio'], decimals: '0.1250' },
    { shelf: 'columns', namesInWindow: ['Ratio', 'Amount'], decimals: '0' },
  ])('uses the right automatic precision with Measure Names outermost on $shelf', async ({ shelf, namesInWindow, decimals }) => {
    const mv = unpivotedMeasures(field('metric', 'string'), field('value', 'number'), [
      { key: 'ratio', title: 'Ratio' },
      { key: 'amount', title: 'Amount' },
    ]);
    const data = tableRows(12).flatMap((r) => [
      { ...r, metric: 'ratio', value: 0.125 },
      { ...r, metric: 'amount', value: r.name === 'n12' ? 10_000 : 0.5 },
    ]);
    const onRows = shelf === 'rows';
    const chart = await render(
      <ScrollingTable id="measure-precision" data={data} width={480} height={100}
        rows={onRows ? [mv.names.discrete, name.discrete] : [name.discrete]} columns={onRows ? [] : [mv.names.discrete]}>
        <Layer mark="text" label={mv.values.continuous} tooltip={mv.values.continuous} />
      </ScrollingTable>,
    );
    expect(chart.window).toMatchObject({ first: 0 });
    const labels = textValues(chart);
    expect(new Set(labels.map((mark) => datum(mark, mv.names.name)))).toEqual(new Set(namesInWindow));
    expect(labels.some((mark) => datum(mark, mv.values.name) === 10_000)).toBe(false);
    const ratio = labels.find((mark) => datum(mark, mv.names.name) === 'Ratio');
    expect(ratio && [datum(ratio, '__rfm_label_0'), datum(ratio, '__rfm_tooltip_0')])
      .toEqual([decimals, `Measure Values:\t${decimals}`]);
  });

  it('keeps an authored colour endpoint while taking the other from outside the window', async () => {
    const props = nestedRows(true);
    const amount = field('amount', 'number');
    const data = props.data.map((r) => ({ ...r, amount: r.name === 'n12' ? 80 : 10 }));
    const chart = await render(
      <ScrollingTable {...props} data={data} height={124}>
        <Layer mark="circle" color={colorScale.sequential(amount.continuous, { min: 5 })} />
      </ScrollingTable>,
    );
    expect(chart.window).toMatchObject({ first: 0 });
    expect(chart.scales.find((s) => /(?:^|_)(?:color|fill)$/.test(s.name))?.domain).toEqual([5, 80]);
  });

  it('keeps continuous colour and size scales over the filtered view while scrolling', async () => {
    const props = nestedRows(true);
    const amount = field('amount', 'number');
    const data = props.data.map((r) => {
      const n = r['name'];
      return { ...r, amount: n === 'n1' ? 404 : n === 'n2' || n === 'n10' ? 6 : n === 'n12' ? 8 : 0 };
    });
    const layers = <>
      <Layer mark="circle" color={amount.continuous} size={amount.continuous} />
      <Layer mark="text" label={name.discrete} />
    </>;
    const domains = (chart: ProbeChart) => [
      chart.scales.find((s) => /(?:^|_)(?:color|fill)$/.test(s.name))?.domain,
      chart.scales.find((s) => /(?:^|_)size$/.test(s.name))?.domain,
    ];
    const widthOfSix = (chart: ProbeChart, row: string) => {
      const mark = chart.layers.filter((l) => l.markType === 'symbol').flatMap((l) => l.items)
        .find((p) => datum(p, 'name') === row);
      if (!mark) throw new Error(`no symbol for ${row}`);
      expect(datum(mark, 'amount')).toBe(6);
      return mark.bounds.width;
    };
    const first = await render(<ScrollingTable {...props} data={data} height={124}>{layers}</ScrollingTable>);
    const last = await scrollNestedTo(8);
    expect(domains(first)).toEqual([[0, 404], [0, 404]]);
    expect(domains(last)).toEqual(domains(first));
    expect(widthOfSix(first, 'n2')).toBeCloseTo(widthOfSix(last, 'n10'));
    const filtered = await render(<ScrollingTable {...props} data={data.filter((r) => r.amount < 404)} height={124}>{layers}</ScrollingTable>);
    expect(domains(filtered)).toEqual([[0, 8], [0, 8]]);
    const fits = await render(<ScrollingTable {...props} data={data.slice(-4)} height={124}>{layers}</ScrollingTable>);
    expect(fits.window).toBeNull();
    expect(domains(fits)).toEqual([[0, 8], [0, 8]]);
  });

  it('keeps distinct row labels level enough at a 124 px two-column scroll limit', async () => {
    await render(<ScrollingTable {...nestedRows(true)} height={124} />);
    const chart = await scrollNestedTo(8);
    const labels = new Map((chart.layers.find((l) => l.name === 'rfm_header_rows_name_marks')?.items ?? [])
      .map((p) => [datum(p, 'label'), centre(p)]));
    const values = textValues(chart);
    expect(labels.size).toBe(4);
    expect(values).toHaveLength(12);
    for (const value of values) {
      const row = datum(value, 'name');
      if (typeof row !== 'string') throw new Error('value has no string row name');
      const label = labels.get(row);
      if (label === undefined) throw new Error(`no row label for ${row}`);
      expect(Math.abs(label - centre(value)), row).toBeLessThanOrEqual(5);
    }
  });

  it('does not tighten a terminal window containing fixed-size shapes', async () => {
    await render(<ScrollingTable {...nestedRows(false, true)} height={184} />);
    const chart = await scrollNestedTo(4);
    expect(chart.layers.some((l) => l.markType === 'symbol' && l.items.length > 0)).toBe(true);
    expect(rowCentre(chart, 'n12') - rowCentre(chart, 'n11')).toBeCloseTo(20);
  });

  it('keeps normal row spacing in an earlier scrolling window', async () => {
    await render(<ScrollingTable {...nestedRows()} height={184} />);
    const chart = await scrollNestedTo(3);
    expect(rowCentre(chart, 'n5') - rowCentre(chart, 'n4')).toBeCloseTo(20);
  });

  it('uses the ordinary layout when the terminal window cannot be tightened', async () => {
    const props = nestedRows();
    await render(<ScrollingTable {...props} height={64} />);
    const tail = await scrollNestedTo(10);
    const ordinary = await render(<Chart {...props} data={props.data.slice(-4)} height={60} />);
    expect(['n11', 'n12'].map((row) => rowCentre(tail, row)))
      .toEqual(['n11', 'n12'].map((row) => rowCentre(ordinary, row)));
  });

  it.each([false, true])('keeps the last nested row in the clip (two column levels: %s)', async (twoColumns) => {
    const region = field('region', 'string');
    const group = field('group', 'string');
    const section = field('section', 'string');
    const metric = field('metric', 'string');
    const amount = field('amount', 'number');
    const columns = twoColumns ? [['A', 'Count'], ['A', 'Weight'], ['B', 'Count']] : [['A', 'Count'], ['A', 'Weight']];
    const data = tableRows(12).flatMap((row, i) => columns.map(([section, metric]) => ({
      ...row, region: `r${Math.floor(i / 4)}`, group: `g${Math.floor(i / 2)}`, section, metric, amount: i,
    })));
    const clip = 184;
    await render(
      <ScrollingTable id="clipped-tail" data={data} width={480} height={clip} rows={[region.discrete, group.discrete, name.discrete]}
        columns={twoColumns ? [section.discrete, metric.discrete] : [metric.discrete]}>
        <Header field={metric} visible={twoColumns} />
        <Layer mark="text" label={amount.continuous} />
      </ScrollingTable>,
    );
    const scroller = host.querySelector<HTMLDivElement>('[data-rfm-scroll="clipped-tail"]');
    if (!scroller) throw new Error('test data did not scroll');
    scroller.scrollTop = (twoColumns ? 5 : 3) * DEFAULT_ROW_HEIGHT;
    act(() => {
      scroller.dispatchEvent(new Event('scroll', { bubbles: true }));
    });
    await vi.waitFor(() => {
      const chart = snap().charts[0];
      expect(chart?.status).toBe('rendered');
      expect(chart?.window?.first).toBe(twoColumns ? 5 : 3);
      const text = chart?.layers.filter((l) => l.markType === 'text').flatMap((l) => l.items) ?? [];
      const last = text.filter(({ datum }) => datum !== null && typeof datum === 'object' && !Array.isArray(datum) &&
        (datum['label'] === 'n12' || datum['name'] === 'n12'));
      expect(last).toHaveLength(1 + columns.length);
      expect(Math.max(...last.map(({ bounds }) => bounds.y + bounds.height))).toBeLessThanOrEqual(clip);
    }, { timeout: 1000 });
  });

  it('keeps the last nested label and its values whole and level at the scroll limit', async () => {
    const region = field('region', 'string');
    const group = field('group', 'string');
    const metric = field('metric', 'string');
    const amount = field('amount', 'number');
    const data = tableRows(12).flatMap((row, i) => ['Count', 'Weight'].map((m) => ({
      ...row, region: `r${Math.floor(i / 4)}`, group: `g${Math.floor(i / 2)}`, metric: m, amount: i,
    })));
    const clip = 184;
    await render(
      <ScrollingTable id="aligned-tail" data={data} width={480} height={clip}
        rows={[region.discrete, group.discrete, name.discrete]} columns={[metric.discrete]}>
        <Layer mark="text" label={amount.continuous} />
      </ScrollingTable>,
    );
    const scroller = host.querySelector<HTMLDivElement>('[data-rfm-scroll="aligned-tail"]');
    if (!scroller) throw new Error('test data did not scroll');
    scroller.scrollTop = 4 * DEFAULT_ROW_HEIGHT;
    act(() => {
      scroller.dispatchEvent(new Event('scroll', { bubbles: true }));
    });
    await vi.waitFor(() => {
      const chart = snap().charts[0];
      expect(chart?.status).toBe('rendered');
      expect(chart?.window?.first).toBe(4);
      const text = chart?.layers.filter((l) => l.markType === 'text').flatMap((l) => l.items) ?? [];
      const last = text.filter(({ datum }) => datum !== null && typeof datum === 'object' && !Array.isArray(datum) &&
        (datum['label'] === 'n12' || datum['name'] === 'n12'));
      expect(last).toHaveLength(3);
      expect(last.every(({ bounds }) => bounds.y >= 0 && bounds.y + bounds.height <= clip)).toBe(true);
      const centres = last.map(({ bounds }) => bounds.y + bounds.height / 2);
      expect(Math.max(...centres) - Math.min(...centres)).toBeLessThanOrEqual(2);
    }, { timeout: 1000 });
  });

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
