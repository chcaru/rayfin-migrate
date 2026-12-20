// Synthetic data and Vega-Lite specs for the CSP-safe visual spike. Every field name and value here
// is made up; nothing comes from a workbook.

/** A row of synthetic data. */
export type Row = Record<string, string | number | null>;

/** A spec under test, with the size the kit would give its container. */
export interface BenchSpec {
  readonly id: string;
  /** What the spec is meant to exercise. */
  readonly note: string;
  readonly spec: Record<string, unknown>;
}

/** Deterministic PRNG (mulberry32) so every run sees the same data. */
export function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const CATEGORIES = ['Alder', 'Birch', 'Cedar', 'Dogwood', 'Elm', 'Fir', 'Ginkgo', 'Hazel', 'Ironwood', 'Juniper'];
const GROUPS = ['North', 'South', 'East', 'West'];

function isoDay(index: number): string {
  const d = new Date(Date.UTC(2024, 0, 1 + index));
  return d.toISOString().slice(0, 10);
}

/** Category x group rows with two measures. */
export function categoryRows(seed: number, categories = 6, groups = 3): Row[] {
  const r = rng(seed);
  const rows: Row[] = [];
  for (const cat of CATEGORIES.slice(0, categories)) {
    for (const group of GROUPS.slice(0, groups)) {
      rows.push({ cat, group, amount: Math.round(r() * 900 + 100), share: Math.round(r() * 1000) / 10 });
    }
  }
  return rows;
}

/** Daily series rows: `days` x `groups`. */
export function seriesRows(seed: number, days: number, groups = 1): Row[] {
  const r = rng(seed);
  const rows: Row[] = [];
  for (const group of GROUPS.slice(0, groups)) {
    let level = 200 + r() * 200;
    for (let i = 0; i < days; i++) {
      level = Math.max(10, level + (r() - 0.5) * 40);
      rows.push({ day: isoDay(i), group, amount: Math.round(level * 10) / 10 });
    }
  }
  return rows;
}

/** Scatter rows. */
export function scatterRows(seed: number, n: number): Row[] {
  const r = rng(seed);
  const rows: Row[] = [];
  for (let i = 0; i < n; i++) {
    const group = GROUPS[i % GROUPS.length] ?? 'North';
    rows.push({ id: i, group, x: Math.round(r() * 1000) / 10, y: Math.round(r() * 1000) / 10, weight: Math.round(r() * 50) + 1 });
  }
  return rows;
}

/** Wraps rows as a named dataset so the wrapper's data normalization does not touch them. */
function withData(rows: Row[], spec: Record<string, unknown>): Record<string, unknown> {
  return { datasets: { d: rows }, data: { name: 'd' }, ...spec };
}

/** The fidelity set: at least one spec per chart family the kit has to reproduce. */
export function fidelitySpecs(): BenchSpec[] {
  const cats = categoryRows(1);
  const series = seriesRows(2, 60, 3);
  const scatter = scatterRows(3, 120);
  return [
    {
      id: 'bar',
      note: 'simple vertical bar',
      spec: withData(cats.filter((r) => r['group'] === 'North'), {
        width: 360,
        height: 220,
        mark: 'bar',
        encoding: {
          x: { field: 'cat', type: 'nominal' },
          y: { field: 'amount', type: 'quantitative' },
        },
      }),
    },
    {
      id: 'bar-grouped',
      note: 'grouped bar via xOffset',
      spec: withData(cats, {
        width: 420,
        height: 220,
        mark: 'bar',
        encoding: {
          x: { field: 'cat', type: 'nominal' },
          xOffset: { field: 'group', type: 'nominal' },
          y: { field: 'amount', type: 'quantitative' },
          color: { field: 'group', type: 'nominal' },
        },
      }),
    },
    {
      id: 'bar-stacked',
      note: 'stacked horizontal bar with legend',
      spec: withData(cats, {
        width: 360,
        height: 240,
        mark: 'bar',
        encoding: {
          y: { field: 'cat', type: 'nominal' },
          x: { field: 'amount', type: 'quantitative', aggregate: 'sum' },
          color: { field: 'group', type: 'nominal' },
        },
      }),
    },
    {
      id: 'line',
      note: 'single line over time',
      spec: withData(series.filter((r) => r['group'] === 'North'), {
        width: 420,
        height: 200,
        mark: 'line',
        encoding: {
          x: { field: 'day', type: 'temporal' },
          y: { field: 'amount', type: 'quantitative' },
        },
      }),
    },
    {
      id: 'line-multi',
      note: 'multi-series line with points',
      spec: withData(series, {
        width: 420,
        height: 220,
        mark: { type: 'line', point: true },
        encoding: {
          x: { field: 'day', type: 'temporal' },
          y: { field: 'amount', type: 'quantitative' },
          color: { field: 'group', type: 'nominal' },
        },
      }),
    },
    {
      id: 'area',
      note: 'stacked area',
      spec: withData(series, {
        width: 420,
        height: 200,
        mark: 'area',
        encoding: {
          x: { field: 'day', type: 'temporal' },
          y: { field: 'amount', type: 'quantitative', stack: 'zero' },
          color: { field: 'group', type: 'nominal' },
        },
      }),
    },
    {
      id: 'point',
      note: 'scatter with color and size',
      spec: withData(scatter, {
        width: 320,
        height: 260,
        mark: 'point',
        encoding: {
          x: { field: 'x', type: 'quantitative' },
          y: { field: 'y', type: 'quantitative' },
          color: { field: 'group', type: 'nominal' },
          size: { field: 'weight', type: 'quantitative' },
        },
      }),
    },
    {
      id: 'text',
      note: 'text marks with a format',
      spec: withData(cats.filter((r) => r['group'] === 'South'), {
        width: 300,
        height: 180,
        mark: { type: 'text', fontSize: 12 },
        encoding: {
          x: { field: 'cat', type: 'nominal' },
          y: { field: 'share', type: 'quantitative' },
          text: { field: 'amount', type: 'quantitative', format: ',.0f' },
        },
      }),
    },
    {
      id: 'arc',
      note: 'pie',
      spec: withData(cats.filter((r) => r['group'] === 'East'), {
        width: 220,
        height: 220,
        mark: 'arc',
        encoding: {
          theta: { field: 'amount', type: 'quantitative' },
          color: { field: 'cat', type: 'nominal' },
        },
      }),
    },
    {
      id: 'layer-bar-line',
      note: 'bar + line with independent y scales',
      spec: withData(cats.filter((r) => r['group'] === 'South'), {
        width: 380,
        height: 220,
        encoding: { x: { field: 'cat', type: 'nominal' } },
        layer: [
          { mark: 'bar', encoding: { y: { field: 'amount', type: 'quantitative' } } },
          { mark: { type: 'line', color: '#c03' }, encoding: { y: { field: 'share', type: 'quantitative' } } },
        ],
        resolve: { scale: { y: 'independent' } },
      }),
    },
    {
      id: 'facet',
      note: 'faceted bar (column)',
      spec: withData(cats, {
        mark: 'bar',
        width: 140,
        height: 160,
        encoding: {
          column: { field: 'group', type: 'nominal' },
          x: { field: 'cat', type: 'nominal' },
          y: { field: 'amount', type: 'quantitative' },
        },
      }),
    },
    {
      id: 'hconcat',
      note: 'horizontal concatenation of a bar and a line',
      spec: withData(series.filter((r) => r['group'] === 'North'), {
        hconcat: [
          {
            width: 200,
            height: 160,
            mark: 'bar',
            encoding: { x: { field: 'day', type: 'ordinal', timeUnit: 'month' }, y: { field: 'amount', type: 'quantitative', aggregate: 'sum' } },
          },
          {
            width: 200,
            height: 160,
            mark: 'line',
            encoding: { x: { field: 'day', type: 'temporal' }, y: { field: 'amount', type: 'quantitative' } },
          },
        ],
      }),
    },
    {
      id: 'explicit-guides',
      note: 'explicit axis and legend settings',
      spec: withData(cats, {
        width: 380,
        height: 240,
        mark: 'bar',
        encoding: {
          x: {
            field: 'cat',
            type: 'nominal',
            title: 'Species',
            axis: { labelAngle: -45, labelFontSize: 11, titleFontWeight: 'bold', ticks: true, domain: true },
          },
          y: {
            field: 'amount',
            type: 'quantitative',
            aggregate: 'sum',
            title: 'Total amount',
            axis: { grid: false, format: '~s', tickCount: 4 },
          },
          color: {
            field: 'group',
            type: 'nominal',
            legend: { orient: 'bottom', title: 'Region', direction: 'horizontal', symbolType: 'square' },
          },
        },
      }),
    },
    {
      id: 'hidden-axis',
      note: 'y axis hidden, x axis without ticks',
      spec: withData(cats.filter((r) => r['group'] === 'North'), {
        width: 300,
        height: 180,
        mark: 'bar',
        encoding: {
          x: { field: 'cat', type: 'nominal', axis: { ticks: false } },
          y: { field: 'amount', type: 'quantitative', axis: null },
        },
      }),
    },
    {
      id: 'tick-list',
      note: 'explicit tick values and domain',
      spec: withData(cats.filter((r) => r['group'] === 'South'), {
        width: 300,
        height: 200,
        mark: 'bar',
        encoding: {
          x: { field: 'cat', type: 'nominal' },
          y: {
            field: 'amount',
            type: 'quantitative',
            scale: { domain: [0, 1200] },
            axis: { values: [0, 250, 500, 1000, 1200] },
          },
        },
      }),
    },
    {
      id: 'bar-stroke',
      note: 'many thin stroked bars (always-on stroke cutoff)',
      spec: withData(seriesRows(5, 200), {
        width: 400,
        height: 160,
        mark: { type: 'bar', stroke: 'black', strokeWidth: 1 },
        encoding: {
          x: { field: 'day', type: 'ordinal' },
          y: { field: 'amount', type: 'quantitative' },
        },
      }),
    },
    {
      id: 'size-legend',
      note: 'horizontal size legend (always-on title alignment)',
      spec: withData(scatter.slice(0, 40), {
        width: 300,
        height: 220,
        mark: 'circle',
        encoding: {
          x: { field: 'x', type: 'quantitative' },
          y: { field: 'y', type: 'quantitative' },
          size: { field: 'weight', type: 'quantitative', legend: { orient: 'bottom', direction: 'horizontal' } },
        },
      }),
    },
    {
      id: 'step-width',
      note: 'bar without explicit width (step-based sizing)',
      spec: withData(cats.filter((r) => r['group'] === 'North'), {
        height: 160,
        mark: 'bar',
        encoding: {
          x: { field: 'cat', type: 'nominal' },
          y: { field: 'amount', type: 'quantitative' },
        },
      }),
    },
    {
      id: 'spec-config',
      note: 'spec carries its own config (must win over the wrapper config)',
      spec: withData(cats.filter((r) => r['group'] === 'North'), {
        width: 300,
        height: 180,
        mark: 'bar',
        encoding: {
          x: { field: 'cat', type: 'nominal' },
          y: { field: 'amount', type: 'quantitative' },
        },
        config: {
          bar: { color: '#335577', cornerRadiusEnd: 3 },
          axis: { labelFontSize: 13, labelColor: '#444', grid: false },
          scale: { barBandPaddingInner: 0.4 },
          padding: 12,
        },
      }),
    },
    {
      id: 'inline-nulls',
      note: 'inline data.values with a null category and date strings',
      spec: {
        width: 300,
        height: 180,
        data: {
          values: [
            { cat: 'Alder', day: '2024-03-01', amount: 4 },
            { cat: null, day: '2024-03-02', amount: 7 },
            { cat: 'Birch', day: '2024-03-03', amount: 5 },
          ],
        },
        mark: 'bar',
        encoding: {
          x: { field: 'cat', type: 'nominal' },
          y: { field: 'amount', type: 'quantitative' },
          tooltip: { field: 'day', type: 'temporal' },
        },
      },
    },
  ];
}

const KINDS = ['bar', 'bar-grouped', 'bar-stacked', 'line', 'line-multi', 'area', 'point', 'arc', 'text', 'layer'] as const;

/**
 * The speed set: 35 charts of mixed kinds sized like a report page, 10 to 2,000 rows each. The row
 * counts are spread so the total is realistic for a dense dashboard page.
 */
export function speedSpecs(): BenchSpec[] {
  const out: BenchSpec[] = [];
  const sizes = [10, 24, 40, 60, 90, 120, 180, 250, 365, 500, 730, 1000, 1500, 2000];
  for (let i = 0; i < 35; i++) {
    const kind = KINDS[i % KINDS.length] ?? 'bar';
    const n = sizes[(i * 5) % sizes.length] ?? 10;
    const seed = 100 + i;
    const width = 280 + (i % 4) * 60;
    const height = 180 + (i % 3) * 40;
    out.push({ id: `c${String(i).padStart(2, '0')}-${kind}-${n}`, note: `${kind}, ${n} rows`, spec: speedSpec(kind, n, seed, width, height) });
  }
  return out;
}

function speedSpec(kind: (typeof KINDS)[number], n: number, seed: number, width: number, height: number): Record<string, unknown> {
  const size = { width, height };
  switch (kind) {
    case 'bar':
    case 'bar-grouped':
    case 'bar-stacked': {
      const groups = kind === 'bar' ? 1 : 4;
      const days = Math.max(1, Math.round(n / groups));
      const rows = seriesRows(seed, days, groups);
      const x = { field: 'day', type: 'ordinal', timeUnit: 'yearmonth' };
      const encoding: Record<string, unknown> =
        kind === 'bar'
          ? { x, y: { field: 'amount', type: 'quantitative', aggregate: 'sum' } }
          : {
              x,
              y: { field: 'amount', type: 'quantitative', aggregate: 'sum' },
              color: { field: 'group', type: 'nominal' },
              ...(kind === 'bar-grouped' ? { xOffset: { field: 'group', type: 'nominal' } } : {}),
            };
      return withData(rows, { ...size, mark: 'bar', encoding });
    }
    case 'line':
      return withData(seriesRows(seed, n), {
        ...size,
        mark: 'line',
        encoding: { x: { field: 'day', type: 'temporal' }, y: { field: 'amount', type: 'quantitative' } },
      });
    case 'line-multi':
      return withData(seriesRows(seed, Math.max(1, Math.round(n / 4)), 4), {
        ...size,
        mark: 'line',
        encoding: {
          x: { field: 'day', type: 'temporal' },
          y: { field: 'amount', type: 'quantitative' },
          color: { field: 'group', type: 'nominal' },
        },
      });
    case 'area':
      return withData(seriesRows(seed, Math.max(1, Math.round(n / 3)), 3), {
        ...size,
        mark: 'area',
        encoding: {
          x: { field: 'day', type: 'temporal' },
          y: { field: 'amount', type: 'quantitative', stack: 'zero' },
          color: { field: 'group', type: 'nominal' },
        },
      });
    case 'point':
      return withData(scatterRows(seed, n), {
        ...size,
        mark: 'point',
        encoding: {
          x: { field: 'x', type: 'quantitative' },
          y: { field: 'y', type: 'quantitative' },
          color: { field: 'group', type: 'nominal' },
        },
      });
    case 'arc':
      return withData(categoryRows(seed, Math.min(10, Math.max(2, n)), 1), {
        ...size,
        mark: 'arc',
        encoding: { theta: { field: 'amount', type: 'quantitative' }, color: { field: 'cat', type: 'nominal' } },
      });
    case 'text':
      return withData(categoryRows(seed, 10, 4).slice(0, Math.min(n, 40)), {
        ...size,
        mark: 'text',
        encoding: {
          x: { field: 'cat', type: 'nominal' },
          y: { field: 'group', type: 'nominal' },
          text: { field: 'amount', type: 'quantitative', format: ',.0f' },
        },
      });
    case 'layer':
      return withData(seriesRows(seed, n), {
        ...size,
        encoding: { x: { field: 'day', type: 'temporal' } },
        layer: [
          { mark: 'area', encoding: { y: { field: 'amount', type: 'quantitative' } } },
          { mark: { type: 'line', color: 'black' }, encoding: { y: { field: 'amount', type: 'quantitative' } } },
        ],
      });
  }
}
