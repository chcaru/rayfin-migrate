import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import type { TopLevelSpec } from 'vega-lite';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { VegaChart } from './VegaChart.js';
import { field } from './fields.js';
import { compileGrammar, ROW_FIELD } from './grammar/compile.js';
import { baseStyle, text, textStyle } from './grammar/template.js';
import type { LayerDescription } from './grammar/types.js';
import { PROBE_VERSION, disableProbe, enableProbe, registerChart, snapshot, type ProbeChart } from './probe.js';
import { CollectingLogger, createChartView, type ChartData, type ChartView, type Row } from './render.js';
import { surfaceOrigin } from './surface.js';

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean | undefined;
}
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const rows = [
  { fruit: 'kiwi', amount: 12 },
  { fruit: 'plum', amount: 30 },
  { fruit: 'fig', amount: 7 },
];

const barSpec: TopLevelSpec = {
  title: 'Synthetic fruit',
  data: { name: 'table' },
  mark: 'bar',
  encoding: {
    x: { field: 'fruit', type: 'nominal', sort: null },
    y: { field: 'amount', type: 'quantitative', scale: { domain: [0, 40] } },
  },
};

const lineSpec: TopLevelSpec = {
  data: { name: 'series' },
  mark: 'line',
  encoding: {
    x: { field: 'step', type: 'quantitative' },
    y: { field: 'value', type: 'quantitative' },
    color: { field: 'series', type: 'nominal' },
  },
};

const lineData: ChartData = {
  series: [
    { step: 2, value: 5, series: 'b' },
    { step: 1, value: 3, series: 'a' },
    { step: 2, value: 4, series: 'a' },
    { step: 1, value: 6, series: 'b' },
  ],
};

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
  disableProbe();
});

async function renderChart(element: React.ReactElement): Promise<ProbeChart[]> {
  await act(async () => {
    root.render(element);
    await Promise.resolve();
  });
  await vi.waitFor(() => {
    const charts = globalThis.__rfmProbe?.snapshot().charts ?? [];
    expect(charts.length).toBeGreaterThan(0);
    expect(charts.every((c) => c.status !== 'pending')).toBe(true);
  });
  return globalThis.__rfmProbe?.snapshot().charts ?? [];
}

describe('VegaChart with the probe', () => {
  it('renders a bar chart and reports marks, domains, guides and text', async () => {
    enableProbe();
    const [chart] = await renderChart(
      <VegaChart id="fruit" spec={barSpec} data={{ table: rows }} width={240} height={160} />,
    );

    expect(chart).toMatchObject({ id: 'fruit', status: 'rendered', error: null, warnings: [] });
    expect(host.querySelector('[data-rfm-chart="fruit"] svg')).not.toBeNull();

    expect(chart?.layers).toHaveLength(1);
    const layer = chart?.layers[0];
    expect(layer?.markType).toBe('rect');
    // The datum is the row after the spec's transforms: Vega-Lite stacks bars, adding start/end fields.
    expect(layer?.items.map((i) => i.datum)).toEqual(rows.map((r) => ({ ...r, amount_start: 0, amount_end: r.amount })));
    // Band scale over 240px, three bands with default padding; bars sit left to right.
    const xs = layer?.items.map((i) => i.bounds.x) ?? [];
    expect(xs).toEqual([...xs].sort((a, b) => a - b));
    expect(layer?.items.every((i) => i.bounds.width > 0 && i.bounds.height > 0)).toBe(true);
    const plum = layer?.items[1]?.bounds;
    const kiwi = layer?.items[0]?.bounds;
    expect((plum?.height ?? 0) / (kiwi?.height ?? 1)).toBeCloseTo(30 / 12, 1);

    expect(chart?.scales).toEqual([
      { name: 'x', type: 'band', domain: ['kiwi', 'plum', 'fig'] },
      { name: 'y', type: 'linear', domain: [0, 40] },
    ]);
    // Vega-Lite draws the y grid as a separate, label-less axis behind the marks.
    expect(chart?.axes).toEqual([
      { scale: 'y', title: null, labels: [] },
      { scale: 'x', title: 'fruit', labels: ['kiwi', 'plum', 'fig'] },
      { scale: 'y', title: 'amount', labels: ['0', '10', '20', '30', '40'] },
    ]);
    expect(chart?.legends).toEqual([]);
    expect(chart?.texts).toContain('Synthetic fruit');
  });

  it('reports line items in drawing order and legend entries', async () => {
    enableProbe();
    const [chart] = await renderChart(<VegaChart id="lines" spec={lineSpec} data={lineData} width={200} height={120} />);

    expect(chart?.status).toBe('rendered');
    // One line per series, series in order of first appearance in the data, points sorted by x.
    expect(chart?.layers.map((l) => l.markType)).toEqual(['line', 'line']);
    expect(chart?.layers.map((l) => l.items.map((i) => i.datum))).toEqual([
      [
        { step: 1, value: 6, series: 'b' },
        { step: 2, value: 5, series: 'b' },
      ],
      [
        { step: 1, value: 3, series: 'a' },
        { step: 2, value: 4, series: 'a' },
      ],
    ]);
    expect(chart?.scales.find((s) => s.name === 'color')).toEqual({ name: 'color', type: 'ordinal', domain: ['a', 'b'] });
    expect(chart?.legends).toEqual([{ scales: { stroke: 'color' }, type: 'symbol', title: 'series', labels: ['a', 'b'] }]);
  });

  it('reports render errors instead of throwing, and does not drop missing data silently', async () => {
    enableProbe();
    const charts = await renderChart(
      <>
        <VegaChart id="no-data" spec={barSpec} />
        <VegaChart id="facet-size" spec={{ ...barSpec, encoding: { ...barSpec.encoding, column: { field: 'fruit' } } }} data={{ table: rows }} width={100} />
      </>,
    );
    expect(charts.map((c) => [c.id, c.status])).toEqual([
      ['no-data', 'error'],
      ['facet-size', 'error'],
    ]);
    expect(charts[0]?.error).toBe('no rows supplied for data source(s): table');
    expect(charts[1]?.error).toMatch(/single and layered views only/);
    expect(charts.every((c) => c.layers.length === 0)).toBe(true);
  });

  it('is off by default: no global and no registration', async () => {
    await act(async () => {
      root.render(<VegaChart id="quiet" spec={barSpec} data={{ table: rows }} />);
      await Promise.resolve();
    });
    await vi.waitFor(() => expect(host.querySelector('svg')).not.toBeNull());
    expect(globalThis.__rfmProbe).toBeUndefined();
    enableProbe();
    expect(globalThis.__rfmProbe?.snapshot()).toEqual({ version: PROBE_VERSION, charts: [], components: [] });
  });

  it('unregisters a chart on unmount', async () => {
    enableProbe();
    await renderChart(<VegaChart id="gone" spec={barSpec} data={{ table: rows }} />);
    act(() => root.render(<></>));
    expect(globalThis.__rfmProbe?.snapshot().charts).toEqual([]);
    expect(host.querySelector('svg')).toBeNull();
  });
});

describe('styled label rows in the probe', () => {
  const amount = field('amount', 'number');
  const caption = field('caption', 'string');
  const big = textStyle({ fontSize: 22, bold: true });
  const small = textStyle({ fontSize: 8, color: '#757575' });

  type View = ChartView['view'];
  type DrawnRun = {
    datum: Row;
    text: string;
    bounds: { x1: number; y1: number; x2: number; y2: number };
    _svg: SVGTextElement;
  };

  function drawnLabel(view: View, name: string) {
    const { root } = view.scenegraph() as unknown as {
      root: { items: { x?: number; y?: number; items: { name?: string; items: DrawnRun[] }[] }[] };
    };
    const pane = root.items[0]!;
    const mark = pane.items.find((m) => m.name === name);
    if (!mark) throw new Error(`no drawn label mark ${name}`);
    const [ox, oy] = surfaceOrigin(view);
    return { runs: mark.items, dx: ox + (pane.x ?? 0), dy: oy + (pane.y ?? 0) };
  }

  async function inspect(layers: LayerDescription[], data: Row[], check: (view: View) => void): Promise<void> {
    enableProbe();
    const c = compileGrammar({ id: 'labels', layers }, data, { width: 240, height: 160 });
    const { view, compiled, log } = await createChartView({ spec: c.spec, data: c.data }, { container: host });
    const registration = registerChart('labels', () => host);
    try {
      expect(log.errors).toEqual([]);
      expect(log.warnings).toEqual([]);
      registration.rendered(view, compiled.scaleNames, log);
      check(view);
    } finally {
      registration.dispose();
      view.finalize();
    }
  }

  it('reports whole multiline labels with one datum and bounds union per row', async () => {
    const mark = 'rfm_layer_0_0_marks';
    const data = [{ amount: 42, caption: 'Crates' }, { amount: 17, caption: 'Tins' }];
    const labelText = text`${big}${amount}\n${small}${caption}${baseStyle} packed`;
    await inspect([{ mark: 'text', labelText }], data, (view) => {
      const { runs, dx, dy } = drawnLabel(view, mark);
      const byRow = data.map((_, i) => runs.filter((run) => run.datum[ROW_FIELD] === i));
      expect(byRow.map((group) => group.length)).toEqual([3, 3]);
      const chart = snapshot().charts[0]!;
      const items = chart.layers.find((l) => l.name === mark)!.items;
      expect({ count: items.length, texts: chart.texts }).toEqual({ count: 2, texts: ['42\nCrates packed', '17\nTins packed'] });
      expect(items.map((item) => item.datum)).toMatchObject(data.map((row, i) => ({ ...row, [ROW_FIELD]: i })));
      for (const [i, { datum, bounds }] of items.entries()) {
        expect(Object.keys(datum as Row).filter((key) => key.startsWith('__rfm_run'))).toEqual([]);
        const boxes = byRow[i]!.map((run) => run.bounds);
        expect(bounds.x).toBeCloseTo(dx + Math.min(...boxes.map((b) => b.x1)), 10);
        expect(bounds.y).toBeCloseTo(dy + Math.min(...boxes.map((b) => b.y1)), 10);
        expect(bounds.x + bounds.width).toBeCloseTo(dx + Math.max(...boxes.map((b) => b.x2)), 10);
        expect(bounds.y + bounds.height).toBeCloseTo(dy + Math.max(...boxes.map((b) => b.y2)), 10);
        expect(items[i]).not.toHaveProperty('hidden');
      }

      byRow[0]![0]!._svg.style.opacity = '0';
      for (const run of byRow[1]!) run._svg.style.opacity = '0';
      const seen = snapshot({ seen: true }).charts[0]!.layers.find((l) => l.name === mark)!.items;
      expect(seen.map((item) => item.hidden)).toEqual([null, 'transparent']);
    });
  });

  it('reports a row with an empty label but no text for it', async () => {
    const mark = 'rfm_layer_0_0_marks';
    const suffix = field('suffix', 'string');
    const labelText = text`${big}${caption}${small}${suffix}`;
    const data = [{ caption: 'Loaded', suffix: ' crates' }, { caption: '', suffix: '' }];
    await inspect([{ mark: 'text', labelText }], data, (view) => {
      const { runs } = drawnLabel(view, mark);
      expect(runs.filter((run) => run.datum[ROW_FIELD] === 1).map((run) => run.text)).toEqual(['']);
      const chart = snapshot().charts[0]!;
      const items = chart.layers.find((l) => l.name === mark)!.items;
      expect({ count: items.length, texts: chart.texts }).toEqual({ count: 2, texts: ['Loaded crates'] });
    });
  });

  it('reports one styled label item per row over a non-text mark', async () => {
    const labelText = text`${big}${amount}${small}${caption}`;
    const data = [{ amount: 42, caption: ' crates' }, { amount: 17, caption: ' tins' }];
    const layers: LayerDescription[] = [{ mark: 'square', labelText }, { mark: 'text', labelText: text`Ready` }];
    await inspect(layers, data, (view) => {
      const mark = 'rfm_layer_0_1_label_marks';
      expect(drawnLabel(view, mark).runs).toHaveLength(4);
      const chart = snapshot().charts[0]!;
      const items = chart.layers.find((l) => l.name === mark)!.items;
      expect({ count: items.length, texts: chart.texts }).toEqual({ count: 2, texts: ['42 crates', '17 tins', 'Ready', 'Ready'] });
      expect(items.map((item) => item.datum)).toMatchObject(data);
    });
  });
});

describe('createChartView', () => {
  it('renders headlessly to SVG without mutating the caller rows', async () => {
    const input = rows.map((r) => ({ ...r }));
    const { view } = await createChartView({ spec: barSpec, data: { table: input }, width: 240, height: 160 });
    try {
      const svg = await view.toSVG();
      expect(svg.match(/<path/g)?.length).toBeGreaterThan(3);
      expect(svg).toContain('Synthetic fruit');
      expect(input).toEqual(rows);
      expect(Object.getOwnPropertySymbols(input[0])).toEqual([]);
    } finally {
      view.finalize();
    }
  });

  it('collects warnings Vega logs while running the dataflow, as for a chart with no rows', async () => {
    const log = new CollectingLogger();
    const empty: TopLevelSpec = {
      data: { name: 'series' },
      mark: 'line',
      encoding: { x: { field: 'step', type: 'quantitative', scale: { zero: false } }, y: { field: 'value', type: 'quantitative', scale: { zero: false } } },
    };
    const { view } = await createChartView({ spec: empty, data: { series: [] }, width: 240, height: 160 }, { logger: log });
    view.finalize();
    expect(log.errors).toEqual([]);
    expect(log.warnings.some((w) => w.includes('Infinite extent'))).toBe(true);
  });

  it('logs through methods that do not depend on `this`, since Vega calls them with the view as `this`', () => {
    const log = new CollectingLogger();
    const view = {};
    log.warn.call(view, 'a warning');
    log.error.call(view, 'an error');
    expect((log.level as () => number).call(view)).toBe(2);
    expect([log.warnings, log.errors]).toEqual([['a warning'], ['an error']]);
  });
});
