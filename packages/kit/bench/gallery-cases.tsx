// One example of every construct of the chart grammar and of the other components, on synthetic
// data. The headless-Edge gallery page renders them under a strict content security policy, and
// the kit's tests compile and render the same cases under jsdom.

import type { ReactElement } from 'react';
import {
  Axis,
  Chart,
  ColorLegend,
  Header,
  ImageZone,
  KpiCard,
  Layer,
  ReferenceBand,
  ReferenceLine,
  ShapeLegend,
  SizeLegend,
  TextBlock,
  average,
  colorScale,
  dualAxis,
  field,
  formats,
  maximum,
  measureValues,
  minimum,
  shapeScale,
  sizeScale,
  text,
  withFormat,
  type Row,
} from '../src/index.js';

// ---- synthetic data --------------------------------------------------------------------------------

export const f = {
  region: field('region', 'string', { title: 'Region' }),
  fruit: field('fruit', 'string', { title: 'Fruit' }),
  half: field('half', 'string', { title: 'Half' }),
  month: field('month', 'date', { title: 'Month', format: formats.monthYear }),
  units: field('units', 'number', { title: 'Units', format: formats.integer }),
  revenue: field('revenue', 'number', { title: 'Revenue', format: formats.currency }),
  cost: field('cost', 'number', { title: 'Cost', format: formats.currency }),
  growth: field('growth', 'number', { title: 'Growth', format: formats.percent }),
  share: field('share', 'number', { title: 'Share', format: formats.percent }),
  target: field('target', 'number', { title: 'Target', format: formats.integer }),
  low: field('low', 'number', { title: 'Low', format: formats.integer }),
  high: field('high', 'number', { title: 'High', format: formats.integer }),
};

export const REGIONS = ['North', 'South', 'East', 'West'] as const;
export const FRUITS = ['apple', 'pear', 'plum'] as const;
const PRICES = [1.2, 1.5, 2.1];

/** Six months × four regions × three fruits; values from a fixed formula. */
export const orchard: Row[] = (() => {
  const out: Record<string, unknown>[] = [];
  for (let m = 0; m < 6; m++) {
    REGIONS.forEach((region, r) => {
      FRUITS.forEach((fruit, k) => {
        const units = 40 + ((m * 7 + r * 13 + k * 17) % 50) + r * 5;
        out.push({
          region,
          fruit,
          half: m < 3 ? 'H1' : 'H2',
          month: new Date(Date.UTC(2024, m, 1)),
          units,
          revenue: Math.round(units * (PRICES[k] ?? 1) * 100) / 100,
          cost: Math.round(units * (PRICES[k] ?? 1) * 60) / 100,
          growth: (((m * 5 + r * 3 + k * 11) % 21) - 10) / 50,
          target: 60 + r * 5,
          low: 50 + r * 4,
          high: 75 + r * 4,
        });
      });
    });
  }
  const totals = new Map<string, number>();
  for (const row of out) totals.set(`${String(row['month'])}|${String(row['region'])}`, (totals.get(`${String(row['month'])}|${String(row['region'])}`) ?? 0) + (row['units'] as number));
  for (const row of out) row['share'] = (row['units'] as number) / (totals.get(`${String(row['month'])}|${String(row['region'])}`) ?? 1);
  return out;
})();

/** The orchard rows of one month, one row per region and fruit. */
export const firstMonth: Row[] = orchard.filter((r) => (r['month'] as Date).getUTCMonth() === 0);

/** One row per region (first month, all fruits summed). */
export const byRegion: Row[] = REGIONS.map((region) => {
  const rows = firstMonth.filter((r) => r['region'] === region);
  const sum = (k: string): number => rows.reduce((s, r) => s + (r[k] as number), 0);
  return { region, units: sum('units'), revenue: sum('revenue'), cost: sum('cost'), target: 150, low: 120, high: 170, growth: (rows[0]?.['growth'] as number) ?? 0 };
});

/** One row per month and region (fruits summed). */
export const byMonthRegion: Row[] = (() => {
  const out: Row[] = [];
  for (let m = 0; m < 6; m++) {
    for (const region of REGIONS) {
      const rows = orchard.filter((r) => (r['month'] as Date).getUTCMonth() === m && r['region'] === region);
      const sum = (k: string): number => rows.reduce((s, r) => s + (r[k] as number), 0);
      out.push({ region, month: new Date(Date.UTC(2024, m, 1)), half: m < 3 ? 'H1' : 'H2', units: sum('units'), revenue: Math.round(sum('revenue')), target: (rows[0]?.['target'] as number) * 3 });
    }
  }
  return out;
})();

export const t = {
  task: field('task', 'string', { title: 'Task' }),
  team: field('team', 'string', { title: 'Team' }),
  start: field('start', 'date', { title: 'Start', format: formats.date }),
  days: field('days', 'number', { title: 'Days', format: formats.integer }),
};

export const tasks: Row[] = [
  { task: 'Plan', team: 'Field', start: new Date(Date.UTC(2024, 0, 1)), days: 10 },
  { task: 'Plant', team: 'Field', start: new Date(Date.UTC(2024, 0, 8)), days: 21 },
  { task: 'Prune', team: 'Care', start: new Date(Date.UTC(2024, 1, 1)), days: 14 },
  { task: 'Harvest', team: 'Field', start: new Date(Date.UTC(2024, 1, 10)), days: 18 },
  { task: 'Sell', team: 'Market', start: new Date(Date.UTC(2024, 2, 1)), days: 25 },
];

const fruitColors = colorScale.categorical(f.fruit.discrete, {
  members: [...FRUITS],
  assign: { apple: '#59a14f', pear: '#edc948', plum: '#b07aa1' },
});
const regionColors = colorScale.categorical(f.region.discrete, { members: [...REGIONS] });
const growthColors = colorScale.diverging(f.growth.continuous, { colors: ['#c25b1b', '#f2f2f2', '#2b6aa6'], center: 0, min: -0.2, max: 0.2 });
const revenueRamp = colorScale.sequential(f.revenue.continuous, { colors: ['#dbe9f6', '#08519c'] });
const costSizes = sizeScale.continuous(f.cost.continuous, { range: [30, 300] });
const fruitShapes = shapeScale.categorical(f.fruit.discrete, { members: [...FRUITS], assign: { apple: 'circle', pear: 'triangle-up', plum: 'diamond' } });
const units = measureValues(f.units, f.target);

export const scales = { fruitColors, regionColors, growthColors, revenueRamp, costSizes, fruitShapes };

export interface GalleryCase {
  readonly name: string;
  readonly element: ReactElement;
  /** Size of the zone the case is shown in, `[width, height]`; default {@link DEFAULT_CASE_SIZE}. The element fills it. */
  readonly size?: readonly [number, number];
  /** Warnings the case is expected to produce (approximations the grammar reports), exactly. */
  readonly expectedWarnings?: readonly string[];
}

export const DEFAULT_CASE_SIZE = [420, 280] as const;

export const chartCases: readonly GalleryCase[] = [
  {
    name: 'bar-horizontal',
    element: (
      <Chart id="bar-horizontal" data={byRegion} rows={[f.region.discrete]} columns={[f.revenue.continuous]} title="Revenue by region">
        <Layer mark="bar" color="#4e79a7" label={f.revenue.continuous} tooltip={[f.region.discrete, f.revenue.continuous]} />
        <Axis field={f.revenue} format={formats.currencyCompact} />
        <Header field={f.region} order={['West', 'East', 'South', 'North']} />
      </Chart>
    ),
  },
  {
    name: 'bar-stacked',
    element: (
      <Chart id="bar-stacked" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]}>
        <Layer mark="bar" color={fruitColors} label={f.units.continuous} tooltip={text`${f.fruit} in ${f.region}: ${f.units} units`} />
      </Chart>
    ),
  },
  {
    name: 'bar-percent',
    element: (
      <Chart id="bar-percent" data={firstMonth} rows={[f.region.discrete]} columns={[f.units.continuous]}>
        <Layer mark="bar" color={fruitColors} stack="percent" stackOrder="data" />
        <Axis field={f.units} format={formats.percent} title="Share of units" />
      </Chart>
    ),
  },
  {
    name: 'bar-unstacked',
    element: (
      <Chart id="bar-unstacked" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]}>
        <Layer mark="bar" color={fruitColors} stack="off" opacity={0.6} />
      </Chart>
    ),
  },
  {
    name: 'line-series',
    element: (
      <Chart id="line-series" data={byMonthRegion} columns={[f.month.continuous]} rows={[f.units.continuous]}>
        <Layer mark="line" color={regionColors} size={2} tooltip={text`${f.region}\n${withFormat(f.month, formats.month)}: ${f.units}`} />
        <Layer mark="circle" color={regionColors} size={30} />
        <Axis field={f.month} format={formats.month} title={null} />
        <Axis field={f.units} includeZero={false} />
      </Chart>
    ),
  },
  {
    name: 'line-discrete-dates',
    element: (
      <Chart id="line-discrete-dates" data={byMonthRegion} columns={[f.month.discrete]} rows={[f.revenue.continuous]}>
        <Layer mark="line" color={regionColors} label={f.revenue.continuous} />
        <Header field={f.month} format={formats.month} />
        <Axis field={f.revenue} format={formats.currencyCompact} />
      </Chart>
    ),
  },
  {
    name: 'line-path',
    element: (
      <Chart id="line-path" data={byMonthRegion.filter((r) => r['region'] === 'North')} columns={[f.revenue.continuous]} rows={[f.units.continuous]}>
        <Layer mark="line" path={f.month.discrete} color="#e15759" label={withFormatLabel()} />
        <Axis field={f.revenue} includeZero={false} />
        <Axis field={f.units} includeZero={false} />
      </Chart>
    ),
  },
  {
    name: 'area-stacked',
    element: (
      <Chart id="area-stacked" data={orchard.filter((r) => r['region'] === 'North')} columns={[f.month.continuous]} rows={[f.units.continuous]}>
        <Layer mark="area" color={fruitColors} />
        <Axis field={f.month} format={formats.month} />
      </Chart>
    ),
  },
  {
    name: 'circle-scatter',
    element: (
      <Chart id="circle-scatter" data={firstMonth} columns={[f.revenue.continuous]} rows={[f.units.continuous]}>
        <Layer mark="circle" color={regionColors} size={costSizes} detail={f.fruit.discrete} opacity={0.8} tooltip={[f.region.discrete, f.fruit.discrete, f.cost.continuous]} />
        <Axis field={f.revenue} includeZero={false} format={formats.currencyCompact} />
        <Axis field={f.units} min={0} max={150} />
      </Chart>
    ),
  },
  {
    name: 'square-heatmap',
    element: (
      <Chart id="square-heatmap" data={orchard.filter((r) => r['fruit'] === 'pear')} columns={[f.month.discrete]} rows={[f.region.discrete]}>
        <Layer mark="square" color={growthColors} size={900} label={f.growth.continuous} labelStyle={{ fontSize: 9 }} />
        <Header field={f.month} format={formats.month} />
      </Chart>
    ),
  },
  {
    name: 'text-table',
    element: (
      <Chart id="text-table" data={firstMonth} rows={[f.region.discrete]} columns={[f.fruit.discrete]}>
        <Layer mark="text" label={[f.units.continuous, f.revenue.continuous]} color={revenueRamp} />
      </Chart>
    ),
  },
  {
    name: 'pie',
    element: (
      <Chart id="pie" data={firstMonth.filter((r) => r['region'] === 'North')}>
        <Layer mark="pie" angle={f.units.continuous} color={fruitColors} label={text`${f.fruit}\n${f.share}`} size={0.8} />
      </Chart>
    ),
  },
  {
    name: 'gantt',
    element: (
      <Chart id="gantt" data={tasks} rows={[t.task.discrete]} columns={[t.start.continuous]}>
        <Layer mark="gantt" size={t.days.continuous} color={colorScale.categorical(t.team.discrete)} label={t.days.continuous} />
        <Axis field={t.start} format={formats.monthYear} />
      </Chart>
    ),
  },
  {
    name: 'tile',
    element: (
      <Chart id="tile" data={[
        { fruit: 'Apple', units: 60 },
        { fruit: 'Pear', units: 28 },
        { fruit: 'A very long name for a small patch of plums', units: 18 },
        { fruit: 'Peach', units: 10 },
        { fruit: 'Cherry', units: 0.45 },
      ]}>
        <Layer mark="tile" size={f.units.continuous} label={f.fruit.discrete} tooltip={[f.fruit.discrete, f.units.continuous]}
          border="#ffffff" labelStyle={{ color: '#ffffff' }} />
      </Chart>
    ),
  },
  {
    name: 'shape',
    element: (
      <Chart id="shape" data={firstMonth} columns={[f.revenue.continuous]} rows={[f.units.continuous]}>
        <Layer mark="shape" shape={fruitShapes} color={regionColors} size={80} />
        <Axis field={f.revenue} scale="log" />
        <Axis field={f.units} reversed grid={false} />
      </Chart>
    ),
  },
  {
    name: 'facet-columns',
    size: [630, 280],
    element: (
      <Chart id="facet-columns" data={byMonthRegion} columns={[f.region.discrete, f.month.continuous]} rows={[f.units.continuous]}>
        <Layer mark="line" color="#4e79a7" />
        <Header field={f.region} order={['North', 'South', 'East', 'West', 'Central']} showEmpty />
        <Axis field={f.month} format={formats.month} tickCount={3} />
      </Chart>
    ),
  },
  {
    name: 'facet-rows-independent',
    size: [420, 420],
    element: (
      <Chart id="facet-rows-independent" data={firstMonth} rows={[f.region.discrete, f.fruit.discrete]} columns={[f.revenue.continuous]}>
        <Layer mark="bar" color={fruitColors} />
        <Axis field={f.revenue} independent />
      </Chart>
    ),
  },
  {
    name: 'nested-headers',
    size: [630, 420],
    element: (
      <Chart id="nested-headers" data={orchard.filter((r) => r['fruit'] === 'apple')} rows={[f.half.discrete, f.region.discrete]} columns={[f.month.discrete]}>
        <Layer mark="text" label={f.units.continuous} />
        <Header field={f.month} format={formats.month} />
      </Chart>
    ),
    expectedWarnings: [],
  },
  {
    name: 'nested-headers-rows',
    size: [420, 560],
    element: (
      <Chart id="nested-headers-rows" data={orchard.filter((r) => r['fruit'] !== 'plum')} rows={[f.half.discrete, f.region.discrete, f.fruit.discrete]} columns={[f.units.continuous]}>
        <Layer mark="bar" color={fruitColors} />
      </Chart>
    ),
    expectedWarnings: [],
  },
  {
    name: 'nested-headers-columns',
    size: [720, 320],
    element: (
      <Chart id="nested-headers-columns" data={orchard.filter((r) => r['region'] !== 'West')} columns={[f.half.discrete, f.region.discrete, f.fruit.discrete]} rows={[f.units.continuous]}>
        <Layer mark="bar" color={fruitColors} />
      </Chart>
    ),
    expectedWarnings: [],
  },
  {
    name: 'panes-per-measure',
    size: [420, 420],
    element: (
      <Chart id="panes-per-measure" data={byMonthRegion} columns={[f.month.continuous]} rows={[f.units.continuous, f.revenue.continuous]}>
        <Layer mark="bar" measure={f.units} color={regionColors} />
        <Layer mark="line" measure={f.revenue} color={regionColors} />
        <Axis field={f.month} format={formats.month} />
      </Chart>
    ),
  },
  {
    name: 'panes-across',
    size: [630, 280],
    element: (
      <Chart id="panes-across" data={byRegion} rows={[f.region.discrete]} columns={[f.units.continuous, f.revenue.continuous]}>
        <Layer mark="bar" color="#76b7b2" />
        <Axis field={f.revenue} format={formats.currencyCompact} />
      </Chart>
    ),
  },
  {
    name: 'dual-axis',
    element: (
      <Chart id="dual-axis" data={byMonthRegion.filter((r) => r['region'] === 'East')} columns={[f.month.discrete]} rows={[dualAxis(f.units.continuous, f.revenue.continuous)]}>
        <Layer mark="bar" measure={f.units} color="#a0cbe8" />
        <Layer mark="line" measure={f.revenue} color="#f28e2b" size={3} />
        <Header field={f.month} format={formats.month} />
        <Axis field={f.revenue} format={formats.currencyCompact} />
      </Chart>
    ),
  },
  {
    name: 'dual-axis-synchronized',
    element: (
      <Chart id="dual-axis-synchronized" data={byMonthRegion.filter((r) => r['region'] === 'West')} columns={[f.month.continuous]} rows={[dualAxis(f.units.continuous, f.target.continuous, { synchronized: true })]}>
        <Layer mark="area" measure={f.units} color="#bab0ac" />
        <Layer mark="line" measure={f.target} color="#e15759" />
        <Axis field={f.month} format={formats.month} />
      </Chart>
    ),
  },
  {
    name: 'dual-axis-in-facet',
    size: [520, 480],
    element: (
      <Chart id="dual-axis-in-facet" data={byMonthRegion} rows={[f.region.discrete, dualAxis(f.units.continuous, f.revenue.continuous)]} columns={[f.month.continuous]}>
        <Layer mark="bar" measure={f.units} color="#a0cbe8" />
        <Layer mark="line" measure={f.revenue} color="#f28e2b" />
        <Axis field={f.month} format={formats.month} />
        <Axis field={f.revenue} format={formats.currencyCompact} />
      </Chart>
    ),
  },
  {
    name: 'measure-values',
    element: (
      <Chart id="measure-values" data={byRegion} columns={[f.region.discrete]} rows={[units.values.continuous]}>
        <Layer mark="bar" color={colorScale.categorical(units.names.discrete, { assign: { Units: '#4e79a7', Target: '#bab0ac' } })} stack="off" opacity={0.8} />
      </Chart>
    ),
  },
  {
    name: 'measure-names-columns',
    element: (
      <Chart id="measure-names-columns" data={byRegion} rows={[f.region.discrete]} columns={[units.names.discrete]}>
        <Layer mark="text" label={units.values.continuous} />
      </Chart>
    ),
  },
  {
    name: 'reference-lines',
    element: (
      <Chart id="reference-lines" data={byRegion} columns={[f.region.discrete]} rows={[f.units.continuous]}>
        <Layer mark="bar" color="#9c755f" />
        <ReferenceBand axis={f.units} from={f.low.continuous} to={f.high.continuous} />
        <ReferenceLine axis={f.units} value={f.target.continuous} label="Target {value}" pattern="dashed" />
        <ReferenceLine axis={f.units} value={100} label="{value}" color="#e15759" />
        <Axis field={f.units} zeroLine />
      </Chart>
    ),
  },
  {
    name: 'reference-lines-computed',
    element: (
      <Chart id="reference-lines-computed" data={byMonthRegion} columns={[f.region.discrete, f.month.continuous]} rows={[f.units.continuous]}>
        <Layer mark="line" />
        <ReferenceBand axis={f.units} from={minimum(f.units.continuous)} to={maximum(f.units.continuous)} scope="table" color="#f9f9f9" opacity={1} edges={{ color: '#898989', pattern: 'dashed' }} />
        <ReferenceLine axis={f.units} value={average(f.units.continuous)} color="#555555" pattern="dotted" />
      </Chart>
    ),
  },
  {
    name: 'reference-lines-per-cell',
    element: (
      <Chart id="reference-lines-per-cell" data={byMonthRegion.filter((r) => r['half'] === 'H1')} columns={[f.region.discrete]} rows={[f.units.continuous]}>
        <Layer mark="circle" color={regionColors} size={60} />
        <ReferenceLine axis={f.units} value={f.target.continuous} scope="cell" label="{value}" color="#333333" />
      </Chart>
    ),
  },
  {
    name: 'diverging-bars',
    element: (
      <Chart id="diverging-bars" data={firstMonth.filter((r) => r['fruit'] === 'apple')} rows={[f.region.discrete]} columns={[f.growth.continuous]}>
        <Layer mark="bar" color={growthColors} label={f.growth.continuous} />
        <Axis field={f.growth} format={formats.percent} min={-0.3} max={0.3} zeroLine />
      </Chart>
    ),
  },
];

function withFormatLabel(): ReturnType<typeof text> {
  return text`${withFormat(f.month, formats.month)}`;
}

export const componentCases: readonly GalleryCase[] = [
  { name: 'color-legend', element: <ColorLegend id="legend-fruit" scale={fruitColors} data={firstMonth} /> },
  { name: 'color-ramp', element: <ColorLegend id="legend-growth" scale={growthColors} data={firstMonth} /> },
  { name: 'size-legend', element: <SizeLegend id="legend-cost" scale={costSizes} data={firstMonth} mark="circle" /> },
  { name: 'shape-legend', element: <ShapeLegend id="legend-shapes" scale={fruitShapes} data={firstMonth} /> },
  {
    name: 'text-block',
    element: (
      <TextBlock
        id="title-block"
        paragraphs={[
          { align: 'left', runs: [{ text: 'Orchard overview', fontSize: 18, bold: true, color: '#1f3a5f' }] },
          { runs: [{ text: 'Region: ' }, { value: 'region', bold: true }, { text: ' · updated ', italic: true }, { value: 'asOf', format: formats.date }] },
        ]}
        values={{ region: 'North', asOf: new Date(Date.UTC(2024, 5, 30)) }}
      />
    ),
  },
  {
    name: 'image',
    element: (
      <ImageZone
        id="logo"
        src="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='48' height='48'%3E%3Ccircle cx='24' cy='24' r='24' fill='%2359a14f'/%3E%3C/svg%3E"
        alt="Orchard logo"
        fit="none"
        center
      />
    ),
  },
  {
    name: 'kpi',
    element: <KpiCard id="kpi-revenue" label="Total revenue" value={123456.7} format={formats.currency} secondary={{ label: 'Units', value: 9876, format: formats.integer }} />,
  },
];
