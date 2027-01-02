import { createHash } from 'node:crypto';
import { act, useEffect, useState, type ReactElement } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { View } from 'vega';
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from 'vitest';
import { byRegion, chartCases, componentCases, f, firstMonth, scales } from '../bench/gallery-cases.js';
import type { ScalarType } from './dax/contract.js';
import { dualAxis, field, measureValues, unpivotedMeasures, type Field } from './fields.js';
import { FONT_WAIT_MS, fontWarning } from './fonts.js';
import { formats } from './format.js';
import { Dashboard, Zone } from './layout.js';
import { daxLiteral, defineQuery, type TabularResult } from './query.js';
import { GUIDE_TEXT, readEvidence, richText, type ProbeEvidence } from './evidence.js';
import { PROBE_VERSION, disableProbe, enableProbe, type ProbeChart, type ProbeComponent, type ProbeItem, type ProbeSnapshot } from './probe.js';
import { Axis, Chart, Header, Layer, ReferenceLine, describeChart, descriptionKey, highlightRows, type ChartProps, type SelectedMark, type Selection } from './grammar/Chart.js';
import { compileGrammar, PLACEHOLDER_FIELD, SELECTED_SIGNAL } from './grammar/compile.js';
import { average } from './grammar/reference.js';
import { baseStyle, text, textStyle } from './grammar/template.js';
import { ColorLegend, ShapeLegend, SizeLegend } from './grammar/legends.js';
import { colorScale } from './grammar/scales.js';
import { MARK_BUDGET } from './grammar/window.js';
import { HighlightStore, defineHighlightAction, useHighlight } from './state/highlights.js';
import { compileChart, createChartView } from './render.js';
import { InputStore } from './state/inputs.js';
import { defineParameterAction } from './state/parameterActions.js';
import { enableStateProbe, type RfmStateProbe } from './state/probe.js';
import { defineFilterAction, SelectionScope, selectOn, selectOnce, useSelectOn } from './state/selection.js';
import { ImageZone, KpiCard, StyledLines, TextBlock } from './text.js';
import { QueryProvider, useQuery, type QueryExecutor } from './useQuery.js';
import { ValueCard } from './ValueCard.js';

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

async function render(element: ReactElement): Promise<ProbeSnapshot> {
  await act(async () => {
    root.render(element);
    await Promise.resolve();
  });
  await vi.waitFor(() => {
    expect(snap().charts.every((c) => c.status !== 'pending')).toBe(true);
  });
  return snap();
}

async function renderChart(element: ReactElement): Promise<ProbeChart> {
  const s = await render(element);
  const chart = s.charts[0];
  if (!chart) throw new Error('no chart');
  return chart;
}

function chartCase(name: string): ReactElement<ChartProps> {
  const c = chartCases.find((x) => x.name === name);
  if (!c) throw new Error(`no gallery case ${name}`);
  return c.element as ReactElement<ChartProps>;
}

const component = (s: ProbeSnapshot, id: string): ProbeComponent => {
  const c = s.components.find((x) => x.id === id);
  if (!c) throw new Error(`no component ${id}`);
  return c;
};

/** Marks of the layer drawing the chart's bars (Vega-Lite names them `marks` or `layer_<n>_marks`). */
/** A field of a drawn item's datum. */
const datumOf = (item: ProbeItem, key: string): unknown => (item.datum !== null && typeof item.datum === 'object' && !Array.isArray(item.datum) ? item.datum[key] : undefined);

const markLayer = (chart: ProbeChart, type: string) => chart.layers.find((l) => l.markType === type && !(l.name ?? '').includes('ref'));

describe('Chart rendered through the probe', () => {
  it('reports the declared structure, the drawn marks, domains in header order, and formatted text', async () => {
    const chart = await renderChart(chartCase('bar-horizontal'));
    expect(chart).toMatchObject({ id: 'bar-horizontal', status: 'rendered', error: null, warnings: [] });
    expect(chart.grammar?.rows).toEqual([{ field: 'region', kind: 'discrete', role: 'dimension', dualAxis: null }]);
    expect(chart.grammar?.panes[0]?.marks[0]?.mark).toBe('bar');
    const bars = markLayer(chart, 'rect');
    expect(bars?.items).toHaveLength(4);
    // The gates attribute drawn items to the declared layer by mark name.
    expect(bars?.name).toMatch(/^rfm_layer_0_\d+_marks$/);
    expect(chart.scales.find((s) => s.name === 'y')?.domain).toEqual(['West', 'East', 'South', 'North']);
    // Axis ticks and mark labels go through the formatter function inside Vega.
    expect(chart.axes.find((a) => a.title === 'Revenue')?.labels).toContain('$100');
    expect(chart.texts).toEqual(expect.arrayContaining(['$289']));
    // The title is drawn above the plot, not by Vega.
    expect(chart.texts).not.toContain('Revenue by region');
    expect(chart.title).toEqual({
      text: 'Revenue by region',
      runs: [{ text: 'Revenue by region', bold: false, italic: false, underline: false, fontFamily: 'Tableau Book', fontSize: 15, color: '#333333' }],
    });
  });

  it('labels the ticks of an unformatted number axis as Tableau does: thousands as K, closer steps as plain digits', async () => {
    const amount = field('amount', 'number', { title: 'Amount' });
    const rows = [
      { region: 'North', half: 'H1', amount: 12500, small: 450 },
      { region: 'South', half: 'H2', amount: 18900, small: 1200 },
    ];
    const small = field('small', 'number', { title: 'Small' });
    const chart = await renderChart(
      <Chart id="ticks" data={rows} width={600} height={400} rows={[f.half.discrete, amount.continuous]} columns={[f.region.discrete, small.continuous]}>
        <Layer mark="bar" />
      </Chart>,
    );
    const labels = (title: string): readonly string[] => chart.axes.find((a) => a.title === title)?.labels ?? [];
    expect(labels('Amount')).toEqual(expect.arrayContaining(['0K', '10K']));
    expect(labels('Small')).toContain('1000');
  });

  it("labels the ticks of an automatic percent field's axis as percentages, reversed too; a log axis or the axis's own format keeps its labels", async () => {
    const share = field('share', 'number', { title: 'Share', format: formats.automaticPercent });
    const growth = field('growth', 'number', { title: 'Growth', format: formats.automaticPercent });
    const rows = [
      { region: 'North', share: 0.12, growth: 2.5 },
      { region: 'South', share: 0.97, growth: 0.4 },
    ];
    const axes = async (...axis: ReactElement[]): Promise<ProbeChart['axes']> =>
      (
        await renderChart(
          <Chart id="percent" data={rows} width={600} height={400} rows={[share.continuous]} columns={[f.region.discrete, growth.continuous]}>
            <Layer mark="bar" />
            {axis}
          </Chart>,
        )
      ).axes;
    const labels = (all: ProbeChart['axes'], title: string): readonly string[] => all.find((a) => a.title === title)?.labels ?? [];
    let all = await axes();
    expect(labels(all, 'Share')).toEqual(['0%', '20%', '40%', '60%', '80%', '100%']);
    expect(labels(all, 'Growth')).toEqual(expect.arrayContaining(['0%', '100%', '200%']));
    all = await axes(<Axis key="s" field={share} reversed />);
    expect(labels(all, 'Share')).toEqual(['0%', '20%', '40%', '60%', '80%', '100%']);
    all = await axes(<Axis key="s" field={share} format={formats.number} />, <Axis key="g" field={growth} scale="log" />);
    expect(labels(all, 'Share').length).toBeGreaterThan(0);
    expect(labels(all, 'Share').some((l) => l.endsWith('%'))).toBe(false);
    expect(labels(all, 'Growth').length).toBeGreaterThan(0);
    expect(labels(all, 'Growth').some((l) => l.endsWith('%'))).toBe(false);
  });

  it('draws a title of styled paragraphs above the plot and reports its runs', async () => {
    const s = await render(
      <Chart
        id="titled"
        data={firstMonth}
        columns={[f.region.discrete]}
        rows={[f.units.continuous]}
        title={[{ align: 'center', runs: [{ text: 'Units ', bold: true, fontSize: 12 }, { text: 'by region', color: '#cc0000' }] }, { runs: [] }]}
      >
        <Layer mark="bar" />
      </Chart>,
    );
    const chart = s.charts[0];
    expect(chart?.title).toEqual({
      text: 'Units by region\n',
      runs: [
        { text: 'Units ', bold: true, italic: false, underline: false, fontFamily: 'Tableau Book', fontSize: 12, color: '#333333' },
        { text: 'by region', bold: false, italic: false, underline: false, fontFamily: 'Tableau Book', fontSize: 15, color: '#cc0000' },
      ],
    });
    const title = document.querySelector('[data-rfm-chart="titled"] [data-rfm-chart-title]');
    expect(title?.children).toHaveLength(2);
    expect((title?.children[0] as HTMLElement).style.textAlign).toBe('center');
    expect((title?.querySelector('span') as HTMLElement).style.fontWeight).toBe('bold');
    expect(document.querySelector('[data-rfm-chart="titled"]')?.getAttribute('aria-label')).toBe('Units by region');
  });

  it('names the marks of a lone layer for the gates without renaming its scales', async () => {
    const chart = await renderChart(
      <Chart id="lone" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]}>
        <Layer mark="bar" color={scales.fruitColors} />
      </Chart>,
    );
    expect(markLayer(chart, 'rect')?.name).toMatch(/^rfm_layer_0_\d+_marks$/);
    expect(chart.scales.map((s) => s.name)).toEqual(expect.arrayContaining(['x', 'y', 'color']));
  });

  it('draws a grand total as marks of their own, after the rows, under its header', async () => {
    const rows = [
      { region: 'North', fruit: 'Apples', units: 3 },
      { region: 'South', fruit: 'Apples', units: 5 },
      { region: 'South', fruit: 'Pears', units: 4 },
    ];
    const chart = await renderChart(
      <Chart id="totals" data={rows} rows={[f.region.discrete]} columns={[f.fruit.discrete]} totals={[{ rows: [{ fruit: 'Apples', units: 8 }, { fruit: 'Pears', units: 4 }], across: [f.region] }]}>
        <Layer mark="text" label={f.units.continuous} />
      </Chart>,
    );
    expect(chart.warnings).toEqual([]);
    const count = (name: string): number | undefined => chart.layers.find((l) => l.name === name)?.items.length;
    expect([count('rfm_layer_0_0_marks'), count('rfm_layer_0_0_total_marks')]).toEqual([3, 2]);
    expect(chart.axes.flatMap((a) => a.labels).filter((l) => ['North', 'South', 'Grand Total'].includes(l))).toEqual(['North', 'South', 'Grand Total']);
  });

  it('reports stacked segments by color in the color scale order', async () => {
    const chart = await renderChart(chartCase('bar-stacked'));
    expect(markLayer(chart, 'rect')?.items).toHaveLength(12);
    expect(chart.scales.find((s) => s.name === 'color')?.domain).toEqual(['apple', 'pear', 'plum']);
    expect(chart.scales.find((s) => s.name === 'x')?.domain).toEqual(['North', 'South', 'East', 'West']);
  });

  it('reports only the Measure Names members the chart control keeps', async () => {
    const mv = unpivotedMeasures(field('measureNames', 'string'), field('measureValues', 'number'), [
      { key: 'z', title: 'Zulu' },
      { key: 'a', title: 'Amber' },
    ]);
    const color = colorScale.categorical(mv.names.discrete, { members: ['Zulu', 'Amber'] });
    const chart = await renderChart(
      <Chart id="kept-measures" data={[{ region: 'North', measureNames: 'a', measureValues: 1 }]} columns={[f.region.discrete]} rows={[mv.values.continuous]} keptMeasureNames={['Amber']}>
        <Layer mark="bar" color={color} />
      </Chart>,
    );
    expect(chart.scales.find((s) => s.name === 'color')?.domain).toEqual(['Amber']);
  });

  it('draws a mark whose value on a continuous color or size scale is null, as Tableau does', async () => {
    // A member that differs from another only by a trailing space is a member of its own.
    const rows = [...byRegion, { ...byRegion[0], region: `${String(byRegion[0]?.['region'])} `, growth: null }];
    const bars = await renderChart(
      <Chart id="null-color" data={rows} columns={[f.region.discrete]} rows={[f.units.continuous]}>
        <Layer mark="bar" color={f.growth.continuous} />
      </Chart>,
    );
    expect(bars.warnings).toEqual([]);
    expect(markLayer(bars, 'rect')?.items).toHaveLength(rows.length);
    const circles = await renderChart(
      <Chart id="null-size" data={rows} columns={[f.region.discrete]} rows={[f.units.continuous]}>
        <Layer mark="circle" size={f.growth.continuous} />
      </Chart>,
    );
    expect(markLayer(circles, 'symbol')?.items).toHaveLength(rows.length);
  });

  it('widens the automatic range of a circle chart by the radius, evaluated at the plot width Vega lays out', async () => {
    const rows = [
      { region: 'North', units: 3 },
      { region: 'South', units: 60 },
      { region: 'East', units: 41 },
    ];
    const chart = await renderChart(
      <Chart id="circle-range" data={rows} width={600} height={300} rows={[f.region.discrete]} columns={[f.units.continuous]}>
        <Layer mark="circle" size={16 * Math.PI} />
      </Chart>,
    );
    expect(chart.warnings).toEqual([]);
    // 3 to 60, whole numbers: the zero end stays at 0, the other passes 63 by the 4 px radius and rounds out.
    expect(chart.scales.find((s) => s.name === 'x')?.domain).toEqual([0, 64]);
  });

  it('draws nested headers as bands whose boxes span the cells of their members', async () => {
    const chart = await renderChart(chartCase('nested-headers-columns'));
    expect(chart.warnings).toEqual([]);
    expect(chart.grammar?.headers.columns.map((l) => l.field)).toEqual(['half', 'region']);
    const boxes = chart.layers.find((l) => l.name === 'rfm_header_columns_half_box_marks');
    const labels = chart.layers.find((l) => l.name === 'rfm_header_columns_region_marks');
    expect(boxes?.items.map((i) => datumOf(i, 'label'))).toEqual(['H1', 'H2']);
    expect(labels?.items.map((i) => datumOf(i, 'label'))).toEqual(['North', 'South', 'East', 'North', 'South', 'East']);
    const bars = chart.layers.filter((l) => /^rfm_layer_0_\d+_marks$/.test(l.name ?? '')).flatMap((l) => l.items);
    expect(bars).toHaveLength(54);
    // Every bar lies under the box of its own half and outside the other one.
    for (const box of boxes?.items ?? []) {
      const { x, width } = box.bounds;
      for (const bar of bars) {
        const inside = bar.bounds.x >= x - 0.5 && bar.bounds.x + bar.bounds.width <= x + width + 0.5;
        expect(inside).toBe(datumOf(bar, 'half') === datumOf(box, 'label'));
      }
    }
    // The band sits above the cells.
    const top = Math.min(...bars.map((b) => b.bounds.y));
    for (const box of boxes?.items ?? []) expect(box.bounds.y + box.bounds.height).toBeLessThanOrEqual(top + 0.5);
  });

  it('draws an empty header with showEmpty', async () => {
    const chart = await renderChart(chartCase('facet-columns'));
    expect(chart.status).toBe('rendered');
    expect(chart.texts).toEqual(expect.arrayContaining(['North', 'West', 'Central']));
    expect(chart.layers.some((l) => (l.name ?? '').startsWith('rfm_keep'))).toBe(false);
  });

  it('fills its zone and reports the zone id', async () => {
    const s = await render(
      <Dashboard id="d" width={600} height={400}>
        <Zone id="z" rect={[10, 10, 320, 240]}>
          {chartCase('bar-stacked')}
        </Zone>
      </Dashboard>,
    );
    expect(s.charts[0]?.zone).toBe('z');
    const svg = host.querySelector('[data-rfm-zone="z"] svg');
    expect([svg?.getAttribute('width'), svg?.getAttribute('height')]).toEqual(['320', '240']);
  });

  it('keeps its rect as the outer rectangle and sizes content inside the margin', async () => {
    await render(
      <Dashboard id="d" width={600} height={400}>
        <Zone id="z" rect={[10, 10, 320, 240]} margin={[10, 20, 5, 5]} border={{ width: 1, color: '#595959' }} background="#fff">
          {chartCase('bar-stacked')}
        </Zone>
      </Dashboard>,
    );
    const zone = host.querySelector<HTMLElement>('[data-rfm-zone="z"]');
    expect([zone?.style.left, zone?.style.width, zone?.style.height]).toEqual(['10px', '320px', '240px']);
    expect(zone?.style.border).toBe('');
    const svg = host.querySelector('[data-rfm-zone="z"] svg');
    expect([svg?.getAttribute('width'), svg?.getAttribute('height')]).toEqual(['293', '223']);
  });

  it('reports an invalid description as an error without throwing', async () => {
    const chart = await renderChart(
      <Chart id="broken" data={byRegion} rows={[f.region.discrete]}>
        <Layer mark="text" />
      </Chart>,
    );
    expect(chart.status).toBe('error');
    expect(chart.error).toMatch(/needs a label/);
    expect(host.querySelector('[data-rfm-error]')).not.toBeNull();
  });
});

describe('selection', () => {
  type OnSelect = (s: Selection, marks: readonly SelectedMark[]) => void;
  function Selectable(props: { onSelect: OnSelect; selected?: Selection | undefined; highlight?: Selection }): ReactElement {
    return (
      <Chart id="sel" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]} width={300} height={200} onSelect={props.onSelect} selected={props.selected} highlight={props.highlight}>
        <Layer mark="bar" color={scales.fruitColors} />
      </Chart>
    );
  }

  const barPaths = (): SVGElement[] => [...host.querySelectorAll<SVGElement>('.mark-rect path')];
  // The last selection reported, and the layers of the marks it came from.
  const last = (onSelect: Mock<OnSelect>): [Selection, (number | null)[]] => {
    const [selection, marks] = onSelect.mock.lastCall ?? [[], []];
    return [selection, marks.map((m) => m.layer)];
  };

  function clickBar(index: number, shiftKey = false): void {
    const mark = barPaths()[index];
    if (!mark) throw new Error(`no bar ${index}`);
    act(() => {
      mark.dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey }));
    });
  }

  it('reports the clicked mark and its layer, and adds marks with a modifier key', async () => {
    const onSelect = vi.fn<OnSelect>();
    await renderChart(<Selectable onSelect={onSelect} />);
    const [first, second] = barPaths();
    act(() => {
      first?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    });
    expect(last(onSelect)).toEqual([[{ region: 'North', fruit: 'apple' }], [0]]);
    act(() => {
      second?.dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true }));
    });
    expect(last(onSelect)).toEqual([
      [
        { region: 'North', fruit: 'apple' },
        { region: 'North', fruit: 'pear' },
      ],
      [0, 0],
    ]);
  });

  it('replaces, adds, removes and clears discrete marks', async () => {
    const onSelect = vi.fn<OnSelect>();
    await renderChart(<Selectable onSelect={onSelect} />);
    const apple = { region: 'North', fruit: 'apple' };
    const pear = { region: 'North', fruit: 'pear' };
    clickBar(0);
    clickBar(1);
    expect(last(onSelect)).toEqual([[pear], [0]]);
    clickBar(0, true);
    expect(last(onSelect)).toEqual([[pear, apple], [0, 0]]);
    clickBar(1, true);
    expect(last(onSelect)).toEqual([[apple], [0]]);
    clickBar(0);
    expect(last(onSelect)).toEqual([[], []]);
  });

  it('selects the focused mark from the keyboard and announces it', async () => {
    const onSelect = vi.fn<OnSelect>();
    await renderChart(<Selectable onSelect={onSelect} />);
    const chart = host.querySelector<HTMLElement>('[data-rfm-chart="sel"]');
    const key = (k: string): void =>
      act(() => {
        chart?.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true }));
      });
    key('ArrowRight');
    key('ArrowRight');
    expect(host.querySelector('[aria-live]')?.textContent).toBe('region: North, fruit: pear');
    key('Enter');
    expect(last(onSelect)).toEqual([[{ region: 'North', fruit: 'pear' }], [0]]);
    key('Escape');
    expect(last(onSelect)).toEqual([[], []]);
  });

  it('updates a parameter when another number is picked on a continuous row axis', async () => {
    const store = new InputStore();
    const parameter = store.define('position', {
      id: 'parameter:position', caption: 'Position', type: 'integer', domain: { kind: 'any' }, default: 0,
    });
    const position = field('position', 'number', { role: 'dimension' });
    const data = [1, 2].map((position) => ({ position, units: 10 }));
    const action = defineParameterAction({
      id: 'position', caption: 'Set position', sources: { positions: 'position' }, parameter, combine: 'attr',
      clearing: { kind: 'keep' },
    });
    const source = selectOn('positions', [0], [action], store);
    function Positions(): ReactElement {
      const { selected, onSelect } = useSelectOn(source);
      return (
        <Chart id="positions" data={data} columns={[f.units.continuous]} rows={[position.continuous]} width={300} height={200}
          selected={selected} onSelect={onSelect}>
          <Layer mark="bar" />
        </Chart>
      );
    }
    await renderChart(<Positions />);
    clickBar(0);
    expect(parameter.get()).toBe(1);
    clickBar(1);
    expect(parameter.get()).toBe(2);
    clickBar(0, true);
    expect(parameter.get()).toBe(2);
    expect(host.querySelector('[data-rfm-refusal]')?.textContent ?? '').toContain('2 distinct values');
  });

  it('shows no mark as selected after a click that an action filters away, and answers the same mark again', async () => {
    enableStateProbe();
    const store = new InputStore();
    const parameter = store.define('series', {
      id: 'parameter:series', caption: 'Series', type: 'string', domain: { kind: 'list', values: ['None', 'Trend', 'Season'] }, default: 'None',
    });
    const own = store.defineFilter('own', {
      id: 'action:own', caption: 'Series', shape: 'members', valueTypes: ['string'], source: { kind: 'action' }, default: { kind: 'all' },
    });
    // A held mark on a continuous field alone would not prove whether selection dims a mark.
    const series = field('series', 'string');
    const data = ['Trend', 'Season'].map((series) => ({ series, units: 10 }));
    const source = selectOnce('buttons', [0], [
      defineFilterAction({ id: 'self', caption: 'Self', sources: { buttons: { 0: ['series'] } }, targets: [{ filter: own, clearing: 'showAll' }] }),
      defineParameterAction({
        id: 'set', caption: 'Set series', sources: { buttons: 'series' }, parameter, combine: 'attr', clearing: { kind: 'keep' },
      }),
    ], store);
    function Buttons(): ReactElement {
      const { selected, onSelect } = useSelectOn(source);
      return (
        <Chart id="buttons" data={data} columns={[f.units.continuous]} rows={[series.discrete]} width={300} height={200}
          selected={selected} onSelect={onSelect}>
          <Layer mark="bar" />
        </Chart>
      );
    }
    const lit = () => (globalThis as { __rfmState?: RfmStateProbe }).__rfmState?.highlights();
    await renderChart(<Buttons />);
    clickBar(0);
    expect(parameter.get()).toBe('Trend');
    expect(lit()).toEqual([{ chart: 'buttons', dimmed: false, rows: [] }]);
    act(() => { store.set(parameter.id, 'Season'); });
    clickBar(0);
    expect(parameter.get()).toBe('Trend');
    expect(own.get()).toEqual({ kind: 'all' });
  });

  it('answers every press when two charts set one parameter in turn', async () => {
    const store = new InputStore();
    const hatch = store.define('hatch', {
      id: 'parameter:hatch', caption: 'Hatch', type: 'string', domain: { kind: 'list', values: ['Shut', 'Open'] }, default: 'Shut',
    });
    const command = field('command', 'string');
    const buttons = ([['lift', 'Open'], ['lower', 'Shut']] as const).map(([id, value]) => ({
      data: [{ command: value, units: 1 }],
      source: selectOn(id, [0], [defineParameterAction({
        id: `set-${id}`, caption: value, sources: { [id]: 'command' }, parameter: hatch, combine: 'attr', clearing: { kind: 'keep' },
      })], store),
    }));
    function Button({ data, source }: (typeof buttons)[number]): ReactElement {
      const { selected, onSelect } = useSelectOn(source);
      return (
        <Chart id={source.chart} data={data} columns={[command.discrete]} rows={[f.units.continuous]} width={120} height={90}
          selected={selected} onSelect={onSelect}>
          <Layer mark="bar" />
        </Chart>
      );
    }
    await render(
      <SelectionScope sheets={['lift', 'lower']}>
        {buttons.map((button) => <Button key={button.source.chart} {...button} />)}
      </SelectionScope>,
    );
    const seen = [0, 1, 0, 1].map((button) => {
      clickBar(button);
      return hatch.get();
    });
    expect(seen).toEqual(['Open', 'Shut', 'Open', 'Shut']);
  });

  it('takes a mark for the same one while only its measure changes, and for another when its dimension does', async () => {
    const store = new InputStore();
    const step = store.define('step', {
      id: 'parameter:step', caption: 'Step', type: 'integer', domain: { kind: 'any' }, default: 1,
    });
    const button = field('button', 'string');
    const next = field('next', 'number');
    const source = selectOn('steps', [0], [defineParameterAction({
      id: 'set-step', caption: 'Step', sources: { steps: 'next' }, parameter: step, combine: 'attr', clearing: { kind: 'keep' },
    })], store);
    function Steps({ data }: Pick<ChartProps, 'data'>): ReactElement {
      const { selected, onSelect } = useSelectOn(source);
      return (
        <Chart id="steps" data={data} columns={[button.discrete]} rows={[next.continuous]} width={120} height={90}
          selected={selected} onSelect={onSelect}>
          <Layer mark="bar" />
        </Chart>
      );
    }
    const press = async (data: ChartProps['data']): Promise<number | bigint> => {
      await renderChart(<Steps data={data} />);
      clickBar(0);
      return step.get();
    };
    expect(await press([{ button: 'on', next: 2 }])).toBe(2);
    expect(await press([{ button: 'on', next: 1 }])).toBe(2);
    expect(await press([{ button: 'on', next: 1 }])).toBe(1);
    expect(await press([{ button: 'off', next: 2 }])).toBe(2);
  });

  describe('continuous dates', () => {
    const days = ['2024-02-02', '2024-02-04', '2024-02-06'] as const;
    const dateField = field('testDay', 'date');
    const seriesField = field('series', 'string');
    const dateRows = days.map((date) => ({ testDay: new Date(date), units: 10 }));
    const seriesRows = dateRows.flatMap((row) => ['A', 'B'].map((series) => ({ ...row, series })));
    const dayFilter = (...values: string[]) => ({ kind: 'in', values: values.map((value) => ({ kind: 'date', value })) });
    const query = defineQuery({
      name: 'dates', text: 'EVALUATE ROW ( "Revision", {{revision}} )',
      slots: ({ revision }: { revision: number }) => ({ revision: daxLiteral.number(revision) }),
      fields: { testDay: { column: '[Day]', type: 'date' }, units: { column: '[Units]', type: 'number' } },
    });

    function dateFilterChart(seriesOnly = false) {
      const store = new InputStore();
      const filter = store.defineFilter('dates', {
        id: 'action:dates', caption: 'Picked marks', shape: 'members', valueTypes: [seriesOnly ? 'string' : 'date'],
        source: { kind: 'action' }, default: { kind: 'all' },
      });
      const action = defineFilterAction({
        id: 'dates', caption: 'By day', sources: { dates: { 0: [seriesOnly ? 'series' : 'testDay'] } },
        targets: [{ filter, clearing: 'showAll' }],
      });
      const source = selectOn('dates', [0], [action], store);
      const onPick = vi.fn<OnSelect>();
      function DateBars({ data = seriesOnly ? seriesRows : dateRows }: { data?: ChartProps['data'] }): ReactElement {
        const { selected, onSelect } = useSelectOn(source);
        return (
          <Chart id="dates" data={data} columns={[dateField.continuous]} rows={[f.units.continuous]} width={300} height={200}
            selected={selected} onSelect={(selection, marks) => {
              onPick(selection, marks);
              return onSelect(selection, marks);
            }}>
            <Layer mark="bar" {...(seriesOnly ? { color: seriesField.discrete } : {})} />
          </Chart>
        );
      }

      const pending: ((result: TabularResult) => void)[] = [];
      const executor: QueryExecutor = () => new Promise((resolve) => pending.push(resolve));
      function Sheet({ revision }: { revision: number }): ReactElement | null {
        const state = useQuery(query, { revision });
        return state.status === 'success' ? <DateBars data={state.rows} /> : null;
      }
      async function load(revision: number): Promise<void> {
        act(() => root.render(<QueryProvider executor={executor}><Sheet revision={revision} /></QueryProvider>));
        expect(barPaths()).toHaveLength(0);
        const respond = pending.shift();
        if (!respond) throw new Error('no pending query');
        await act(() => {
          respond({ columns: [{ name: '[Day]' }, { name: '[Units]' }], rows: days.map((day) => [`${day}T00:00:00`, 10 + revision]) });
          return Promise.resolve();
        });
        await vi.waitFor(() => expect(barPaths()).toHaveLength(days.length));
      }
      return { DateBars, filter, load, onPick };
    }

    function key(k: string): void {
      const chart = host.querySelector<HTMLElement>('[data-rfm-chart="dates"]');
      if (!chart) throw new Error('no dates chart');
      act(() => {
        chart.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true }));
      });
    }

    it('distinguishes continuous dates picked with the keyboard', async () => {
      const { DateBars, filter, onPick } = dateFilterChart();
      await renderChart(<DateBars />);
      key('ArrowRight');
      key('Enter');
      expect(filter.get()).toEqual(dayFilter(days[0]));
      key('ArrowRight');
      key('Enter');
      expect(filter.get()).toEqual(dayFilter(days[1]));
      expect(onPick).toHaveBeenLastCalledWith([{}], [{ layer: 0, values: dateRows[1] }]);
      key('Enter');
      expect(filter.get()).toEqual({ kind: 'all' });
    });

    it('replaces, adds and removes continuous dates picked on bars without clearing the other dates', async () => {
      const { DateBars, filter, onPick } = dateFilterChart();
      await renderChart(<DateBars />);
      clickBar(0);
      expect(filter.get()).toEqual(dayFilter(days[0]));
      clickBar(1);
      expect(filter.get()).toEqual(dayFilter(days[1]));
      clickBar(2, true);
      expect(filter.get()).toEqual(dayFilter(days[1], days[2]));
      clickBar(1, true);
      expect(filter.get()).toEqual(dayFilter(days[2]));
      expect(onPick).toHaveBeenLastCalledWith([{}], [{ layer: 0, values: dateRows[2] }]);
      clickBar(2);
      expect(filter.get()).toEqual({ kind: 'all' });
    });

    it('replaces a selected date with another date after the sheet reloads its data', async () => {
      const { filter, load } = dateFilterChart();
      await load(0);
      clickBar(0);
      expect(filter.get()).toEqual(dayFilter(days[0]));
      await load(1);
      clickBar(1);
      expect(filter.get()).toEqual(dayFilter(days[1]));
    });

    it('clears the same date after the sheet reloads its data', async () => {
      const { filter, load } = dateFilterChart();
      await load(0);
      clickBar(0);
      expect(filter.get()).toEqual(dayFilter(days[0]));
      await load(1);
      clickBar(0);
      expect(filter.get()).toEqual({ kind: 'all' });
    });

    it('adds and removes dates with Shift after the sheet reloads its data', async () => {
      const { filter, load } = dateFilterChart();
      await load(0);
      clickBar(0);
      await load(1);
      clickBar(1, true);
      expect(filter.get()).toEqual(dayFilter(days[0], days[1]));
      expect(host.querySelector('[data-rfm-refusal]')).toBeNull();
      await load(2);
      clickBar(0, true);
      expect(filter.get()).toEqual(dayFilter(days[1]));
      expect(host.querySelector('[data-rfm-refusal]')).toBeNull();
      clickBar(1, true);
      expect(filter.get()).toEqual({ kind: 'all' });
    });

    it('keeps a series-only filter when another date of the same series is picked', async () => {
      const { DateBars, filter, onPick } = dateFilterChart(true);
      await renderChart(<DateBars />);
      key('ArrowRight');
      key('Enter');
      const series = { kind: 'in', values: [{ kind: 'string', value: 'A' }] };
      expect(filter.get()).toEqual(series);
      key('ArrowRight');
      key('ArrowRight');
      key('Enter');
      expect(filter.get()).toEqual(series);
      expect(onPick).toHaveBeenLastCalledWith([{ series: 'A' }], [{ layer: 0, values: seriesRows[2] }]);
      key('Enter');
      expect(filter.get()).toEqual({ kind: 'all' });
    });
  });

  it.each(['an empty-space click', 'Escape'] as const)('only reports a clearing on %s when there is a selection', async (trigger) => {
    const onSelect = vi.fn<OnSelect>();
    const clear = (): void => {
      const chart = host.querySelector('[data-rfm-chart="sel"]');
      act(() => {
        if (trigger === 'Escape') chart?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
        else chart?.querySelector('svg')?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
      });
    };

    await renderChart(<Selectable onSelect={onSelect} selected={[]} />);
    clear();
    expect(onSelect).not.toHaveBeenCalled();

    await renderChart(<Selectable onSelect={onSelect} selected={[{ region: 'North', fruit: 'apple' }]} />);
    clear();
    expect(onSelect.mock.calls).toEqual([[[], []]]);
  });

  it('dims the marks outside a given selection', async () => {
    await renderChart(<Selectable onSelect={() => undefined} selected={[{ fruit: 'plum' }]} />);
    await vi.waitFor(() => {
      const opacities = barPaths().map((p) => p.getAttribute('opacity') ?? '1');
      expect(opacities.filter((o) => o === '1')).toHaveLength(4);
      expect(opacities.filter((o) => o === '0.2')).toHaveLength(8);
    });
  });

  it.each([
    ['a missing field', [{ other: 'apple' }], []],
    ['a present field without a match', [{ fruit: 'peach' }], [-1]],
    ['a match, skipping the placeholder', [{ fruit: 'apple' }], [0, 3]],
  ] as const)('finds highlight rows for %s', (_case, highlight, expected) => {
    const rows = [{ fruit: 'apple' }, { fruit: 'apple', [PLACEHOLDER_FIELD]: true }, { fruit: 'pear' }, { fruit: 'apple' }];
    expect(highlightRows(rows, highlight)).toEqual(expected);
  });

  it.each([
    ['dims non-matching rows', [{ fruit: 'apple' }], undefined, 4],
    ['does not dim a chart without the highlighted field', [{ other: 'apple' }], undefined, 12],
    ['dims every row when the field is present but no row matches', [{ fruit: 'peach' }], undefined, 0],
    ['leaves the union of highlights and the chart’s own selection undimmed', [{ fruit: 'apple' }], [{ fruit: 'plum' }], 8],
  ] as const)('%s', async (_case, highlight, selected, undimmed) => {
    await renderChart(<Selectable onSelect={() => undefined} selected={selected} highlight={highlight} />);
    await vi.waitFor(() => {
      const opacities = barPaths().map((p) => p.getAttribute('opacity') ?? '1');
      expect(opacities.filter((o) => o === '1')).toHaveLength(undimmed);
      expect(opacities.filter((o) => o === '0.2')).toHaveLength(12 - undimmed);
    });
  });

  it('does not push the selected signal again for an equal highlight', async () => {
    const signal = vi.spyOn(View.prototype, 'signal');
    const pushes = (): number => signal.mock.calls.filter(([name]) => name === SELECTED_SIGNAL).length;
    const onSelect = () => undefined;
    try {
      await renderChart(<Selectable onSelect={onSelect} highlight={[{ fruit: 'apple' }]} />);
      await vi.waitFor(() => {
        expect(barPaths().filter((p) => p.getAttribute('opacity') === '0.2')).toHaveLength(8);
      });
      const before = pushes();
      expect(before).toBeGreaterThan(0);
      await renderChart(<Selectable onSelect={onSelect} highlight={[{ fruit: 'apple' }]} />);
      expect(pushes()).toBe(before);
    } finally {
      signal.mockRestore();
    }
  });

  describe('state probe highlights', () => {
    beforeEach(enableStateProbe);

    function stateProbe(): RfmStateProbe {
      const probe = (globalThis as { __rfmState?: RfmStateProbe }).__rfmState;
      if (!probe) throw new Error('no state probe');
      return probe;
    }

    /** A row as the probe reports it: dates as ISO text. */
    const reported = (row: Record<string, unknown>) =>
      Object.fromEntries(Object.entries(row).map(([k, v]) => [k, v instanceof Date ? v.toISOString() : v]));

    function pair(fruit: string) {
      const store = new HighlightStore();
      const inputs = new InputStore();
      const action = defineHighlightAction({
        id: 'fruit', caption: 'Highlight fruit', sources: { source: { 0: ['fruit'] }, sel: { 0: ['fruit'] } },
        targets: { sel: ['fruit'] },
      }, store);
      const sourceRows = [{ region: 'Source', fruit, units: 1 }];
      const source = selectOn('source', [0], [action], inputs, store);
      const target = selectOn('sel', [0], [action], inputs, store);
      function Charts(): ReactElement {
        const highlight = useHighlight('sel', store) ?? [];
        const sourceSelection = useSelectOn(source);
        const targetSelection = useSelectOn(target);
        return (
          <>
            <Chart id="source" data={sourceRows} columns={[f.region.discrete]} rows={[f.units.continuous]} {...sourceSelection}>
              <Layer mark="bar" />
            </Chart>
            <Selectable {...targetSelection} highlight={highlight} />
          </>
        );
      }
      return { charts: <Charts />, sourceRows };
    }

    function clickMark(id: string): void {
      const mark = host.querySelector<SVGElement>(`[data-rfm-chart="${id}"] .mark-rect path`);
      if (!mark) throw new Error(`no mark on ${id}`);
      act(() => {
        mark.dispatchEvent(new MouseEvent('click', { bubbles: true }));
      });
    }

    it('a target highlighted by a selection reports exactly the matching rows', async () => {
      const { charts, sourceRows } = pair('apple');
      await render(charts);
      clickMark('source');
      const probe = stateProbe();
      probe.clear();
      expect(probe.highlights()).toEqual([
        { chart: 'sel', dimmed: true, rows: firstMonth.filter((r) => r['fruit'] === 'apple').map(reported) },
        { chart: 'source', dimmed: true, rows: sourceRows },
      ]);
    });

    it('a chart with no highlight and no selection reports dimmed: false and no rows', async () => {
      await renderChart(<Selectable onSelect={() => undefined} />);
      expect(stateProbe().highlights()).toEqual([{ chart: 'sel', dimmed: false, rows: [] }]);
    });

    it('a highlight that matches nothing reports dimmed: true and no rows', async () => {
      await render(pair('peach').charts);
      clickMark('source');
      expect(stateProbe().highlights().find((entry) => entry.chart === 'sel')).toEqual({ chart: 'sel', dimmed: true, rows: [] });
    });

    it('an unmount drops the chart’s probe entry', async () => {
      await renderChart(<Selectable onSelect={() => undefined} />);
      expect(stateProbe().highlights()).toEqual([{ chart: 'sel', dimmed: false, rows: [] }]);
      act(() => root.render(null));
      expect(stateProbe().highlights()).toEqual([]);
    });

    it('a chart with its own selection and a non-matching highlight from another source reports its selected rows', async () => {
      await render(pair('peach').charts);
      clickMark('sel');
      clickMark('source');
      expect(stateProbe().highlights().find((entry) => entry.chart === 'sel')).toEqual({
        chart: 'sel', dimmed: true, rows: firstMonth.slice(0, 1).map(reported),
      });
    });
  });
});

describe('path selection', () => {
  const day = field('pickedDay', 'date', { format: formats.text });
  const instant = field('pickedDay', 'date');
  const index = field('pickedDay', 'number', { role: 'dimension' });
  const category = field('pickedDay', 'string');
  const pane = field('pickedPane', 'string');
  const series = field('pickedSeries', 'string');
  const calendar = ['2024-01-01', '2024-01-02', '2024-01-03', '2024-01-04', '2024-01-05'] as const;
  const dateRows = calendar.map((date, i) => ({ pickedDay: new Date(date), units: [4, 9, 2, 8, 3][i] }));
  const dailyRows = (days: number) => Array.from({ length: days }, (_, i) => ({
    pickedDay: new Date(Date.UTC(2023, 0, i + 1)), pickedSeries: 'A', units: 5,
  }));
  const members = (kind: ScalarType, ...values: (string | number)[]) =>
    ({ kind: 'in', values: values.map((value) => ({ kind, value })) });
  const all = { kind: 'all' } as const;

  async function pathChart(options: Partial<ChartProps> = {}, types: ScalarType[] = ['date'], fields = ['pickedDay']) {
    const store = new InputStore();
    const filter = store.defineFilter('path', {
      id: 'action:path', caption: 'Point', shape: types.length === 1 ? 'members' : 'tuples',
      valueTypes: types, source: { kind: 'action' }, default: all,
    });
    const onPick = vi.fn<(s: Selection, marks: readonly SelectedMark[]) => void>();
    const onChange = vi.fn();
    filter.subscribe(onChange);
    const action = defineFilterAction({
      id: 'point', caption: 'By point', sources: { path: { 0: fields } }, targets: [{ filter, clearing: 'showAll' }],
    });
    const source = selectOn('path', [0, 0], [action], store);
    function Plot(): ReactElement {
      const { selected, onSelect } = useSelectOn(source);
      return (
        <Chart id="path" data={dateRows} columns={[day.continuous]} rows={[f.units.continuous]} width={420} height={200}
          selected={selected} onSelect={(next, marks) => {
            onPick(next, marks);
            return onSelect(next, marks);
          }} {...options}>
          {options.children ?? <Layer mark="line" tooltipText={text`Date: ${day}`} />}
        </Chart>
      );
    }
    const chart = await renderChart(<Plot />);
    expect(chart.status, chart.error ?? '').toBe('rendered');
    return { filter, onPick, onChange };
  }

  type Pixel = [x: number, y: number];
  function pathMark(mark = 'line', index = 0): SVGPathElement {
    const path = host.querySelectorAll<SVGPathElement>(`svg .mark-${mark}.role-mark > path`)[index];
    if (!path) throw new Error(`no ${mark} path ${index}`);
    return path;
  }

  // Read rendered path vertices and SVG translations, not the library's click resolver.
  function vertices(path: SVGPathElement): Pixel[] {
    let dx = 0;
    let dy = 0;
    for (let group = path.parentElement; group; group = group.parentElement) {
      const translation = /translate\(([-.\d]+)[, ]+([-.\d]+)\)/.exec(group.getAttribute('transform') ?? '');
      if (translation) { dx += Number(translation[1]); dy += Number(translation[2]); }
      if (group.tagName === 'svg') break;
    }
    return [...(path.getAttribute('d') ?? '').matchAll(/[ML]([-.\d]+),([-.\d]+)/g)]
      .map(([, x, y]) => [dx + Number(x), dy + Number(y)]);
  }

  function at(path: SVGPathElement, index: number): Pixel {
    const pixel = vertices(path)[index];
    if (!pixel) throw new Error(`no vertex ${index} in ${path.getAttribute('d')}`);
    return pixel;
  }

  function pointEvent(path: SVGPathElement, [clientX, clientY]: Pixel, shiftKey = false, type = 'click'): void {
    act(() => { path.dispatchEvent(new MouseEvent(type, { bubbles: true, clientX, clientY, shiftKey })); });
  }

  it('uses the nonfirst drawn date for both tooltip and filter, then replaces and clears', async () => {
    const { filter, onPick } = await pathChart();
    const path = pathMark();
    const [x, y] = at(path, 2);
    const next = at(path, 3);
    const nearThird: Pixel = [Math.round(x + (next[0] - x) / 4), Math.round(y + (next[1] - y) / 4)];
    pointEvent(path, nearThird, false, 'pointermove');
    const tip = document.querySelector('[data-rfm-tooltip]')?.textContent;
    pointEvent(path, nearThird);
    expect(filter.get()).toEqual(members('date', calendar[2]));
    expect(tip).toBe(`Date: ${calendar[2]}`);
    expect(onPick).toHaveBeenLastCalledWith([{}], [{ layer: 0, values: dateRows[2] }]);
    pointEvent(path, at(path, 1));
    expect(filter.get()).toEqual(members('date', calendar[1]));
    pointEvent(path, at(path, 4), true);
    expect(filter.get()).toEqual(members('date', calendar[1], calendar[4]));
    pointEvent(path, at(path, 1), true);
    expect(filter.get()).toEqual(members('date', calendar[4]));
    pointEvent(path, at(path, 4));
    expect(filter.get()).toEqual(all);
    const chart = host.querySelector('[data-rfm-chart="path"]');
    for (const key of ['ArrowRight', 'ArrowRight', 'ArrowRight', 'Enter']) {
      act(() => { chart?.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, key })); });
    }
    expect(filter.get()).toEqual(members('date', calendar[2]));
  });

  it.each([
    { title: 'area date-time', use: instant.continuous, type: 'dateTime', value: '2024-01-03T08:30:00', mark: 'area', y: false,
      source: [1, 2, 3, 4, 5].map((d) => new Date(Date.UTC(2024, 0, d, 8, 30))) },
    { title: 'area integer', use: index.continuous, type: 'integer', value: 30, mark: 'area', y: false, source: [10, 20, 30, 40, 50] },
    { title: 'column band', use: category.discrete, type: 'string', value: 'C', mark: 'area', y: false, source: ['A', 'B', 'C', 'D', 'E'] },
    { title: 'row band', use: category.discrete, type: 'string', value: 'C', mark: 'line', y: true, source: ['A', 'B', 'C', 'D', 'E'] },
    { title: 'vertical date', use: day.continuous, type: 'date', value: '2024-01-03', mark: 'line', y: true, source: calendar.map((d) => new Date(d)) },
  ] as const)('uses the drawn $title member', async ({ use, type, value, mark, y, source }) => {
    const { filter } = await pathChart({
      data: source.map((pickedDay, i) => ({ pickedDay, units: i + 1 })),
      columns: y ? [f.units.continuous] : [use], rows: y ? [use] : [f.units.continuous],
      children: <Layer mark={mark} />,
    }, [type]);
    const path = pathMark(mark);
    pointEvent(path, at(path, 2));
    expect(filter.get()).toEqual(members(type, value));
  });

  it.each(['side by side', 'stacked'] as const)('uses the coordinates of the second pane when panes are %s', async (layout) => {
    const { filter } = await pathChart({
      data: ['A', 'B'].flatMap((pickedPane) => dateRows.map((row) => ({ ...row, pickedPane }))),
      columns: layout === 'side by side' ? [pane.discrete, day.continuous] : [day.continuous],
      rows: layout === 'stacked' ? [pane.discrete, f.units.continuous] : [f.units.continuous],
    }, ['string', 'date'], ['pickedPane', 'pickedDay']);
    const second = pathMark('line', 1);
    pointEvent(second, at(second, 2));
    expect(filter.get()).toEqual({ kind: 'tuples', rows: [[{ kind: 'string', value: 'B' }, { kind: 'date', value: calendar[2] }]] });
  });

  it('uses the vertical date in the second stacked pane', async () => {
    const { filter } = await pathChart({
      data: ['A', 'B'].flatMap((pickedPane) => dateRows.map((row) => ({ ...row, pickedPane }))),
      columns: [f.units.continuous], rows: [pane.discrete, day.continuous], height: 400,
    }, ['string', 'date'], ['pickedPane', 'pickedDay']);
    const second = pathMark('line', 1);
    pointEvent(second, at(second, 2));
    expect(filter.get()).toEqual({ kind: 'tuples', rows: [[{ kind: 'string', value: 'B' }, { kind: 'date', value: calendar[2] }]] });
  });

  it('does not send an undrawn gap row', async () => {
    const { filter } = await pathChart({
      data: dateRows.map((row, i) => ({ ...row, pickedGrain: 1, units: i === 2 ? null : row.units })),
      grain: field('pickedGrain', 'number', { role: 'dimension' }),
      children: <Layer mark="line" grain={1} />,
    });
    const path = pathMark();
    const [x, y] = at(path, 1);
    const [previous] = at(path, 0);
    pointEvent(path, [Math.round(x + (x - previous) * 2 / 3), y]);
    expect(filter.get()).toEqual(members('date', calendar[1]));
  });

  it('does not send an undrawn gap row of a stacked line', async () => {
    const { filter } = await pathChart({
      data: ['A', 'B'].flatMap((pickedSeries) => dateRows.map((row, i) => ({
        ...row, pickedSeries, pickedGrain: 1, units: pickedSeries === 'A' && i === 2 ? null : row.units,
      }))),
      grain: field('pickedGrain', 'number', { role: 'dimension' }),
      children: <Layer mark="line" grain={1} stack="on" color={series.discrete} />,
    });
    const path = pathMark();
    const [x, y] = at(path, 1);
    const [previous] = at(path, 0);
    pointEvent(path, [Math.round(x + (x - previous) * 2 / 3), y]);
    expect(filter.get()).toEqual(members('date', calendar[1]));
  });

  it('picks a drawn date at every whole-pixel position between a year of days', async () => {
    const { filter } = await pathChart({ data: dailyRows(365), width: 640 });
    const path = pathMark();
    const points = vertices(path);
    expect(points).toHaveLength(365);
    const [left, clientY] = at(path, 0);
    const [right] = at(path, points.length - 1);
    act(() => {
      for (const offset of [0, 1]) {
        // Two pixels apart avoids clicking the same date twice and clearing it.
        for (let clientX = Math.ceil(left) + offset; clientX < right; clientX += 2) {
          filter.set(all);
          path.dispatchEvent(new MouseEvent('click', { bubbles: true, clientX, clientY }));
          expect(filter.get(), `x = ${clientX}`).toMatchObject({ kind: 'in', values: [{ kind: 'date' }] });
        }
      }
    });
  });

  it('keeps dates tied on a 2,000-day line in 420 pixels', async () => {
    const { filter, onPick } = await pathChart({ data: dailyRows(2000), width: 420 });
    const path = pathMark();
    pointEvent(path, at(path, 1000));
    expect(filter.get()).toEqual(all);
    expect(onPick.mock.lastCall?.[1][0]?.values).not.toHaveProperty('pickedDay');
    expect(host.querySelector('[data-rfm-refusal]')?.textContent).toContain('By point: a selected mark has no field pickedDay');
  });

  it('clears and toggles a series-only selection at the same dense tie', async () => {
    const { filter, onPick } = await pathChart({
      data: dailyRows(2000), width: 420, children: <Layer mark="line" color={series.discrete} />,
    }, ['string'], ['pickedSeries']);
    const path = pathMark();
    const tie = at(path, 1000);
    pointEvent(path, tie);
    expect(filter.get()).toEqual(members('string', 'A'));
    expect(onPick.mock.lastCall?.[1][0]?.values).not.toHaveProperty('pickedDay');
    pointEvent(path, tie);
    expect(filter.get()).toEqual(all);
    pointEvent(path, tie, true);
    expect(filter.get()).toEqual(members('string', 'A'));
    expect(onPick.mock.lastCall?.[0]).toHaveLength(1);
    pointEvent(path, tie, true);
    expect(filter.get()).toEqual(all);
    expect(onPick).toHaveBeenLastCalledWith([], []);
  });

  it('refuses a dense conflicting tie without overwriting the filter or clearing selection', async () => {
    const data = [
      ...[0, 1, 2].map((second) => ({ pickedDay: new Date(Date.UTC(2024, 0, 1, 8, 30, second)), units: second + 3 })),
      { pickedDay: new Date('2024-01-05T08:30:00Z'), units: 7 },
    ];
    const { filter, onPick, onChange } = await pathChart({
      data, columns: [instant.continuous], width: 640, children: <Layer mark="line" tooltipText={text`${instant}`} />,
    }, ['dateTime']);
    const path = pathMark();
    pointEvent(path, at(path, 3));
    const kept = members('dateTime', '2024-01-05T08:30:00');
    expect(filter.get()).toEqual(kept);
    onChange.mockClear();
    const [x, y] = at(path, 1);
    pointEvent(path, [Math.round(x), Math.round(y)]);
    expect(filter.get()).toEqual(kept);
    expect(onChange).not.toHaveBeenCalled();
    expect(onPick.mock.lastCall?.[1][0]?.values).not.toHaveProperty('pickedDay');
    expect(host.querySelector('[data-rfm-refusal]')?.textContent).toContain('By point: a selected mark has no field pickedDay');
    pointEvent(path, at(path, 3));
    expect(filter.get()).toEqual(all);
  });

  it('keeps only the common action member when two rows on one date tie', async () => {
    const { filter, onPick } = await pathChart({
      data: dateRows.flatMap((row, i) => i === 2 ? [row, { ...row, units: 7 }] : [row]),
    });
    const path = pathMark();
    pointEvent(path, at(path, 2));
    expect(filter.get()).toEqual(members('date', calendar[2]));
    expect(onPick.mock.lastCall?.[1][0]?.values).toEqual({ pickedDay: new Date(calendar[2]) });
    pointEvent(path, at(path, 3));
    expect(filter.get()).toEqual(all);
  });

  it('does not treat an empty string and a null as an agreed tied field', async () => {
    const data = dateRows.flatMap((row, i) => i === 2
      ? [{ ...row, pickedKey: '' }, { ...row, pickedKey: null, units: 7 }]
      : [{ ...row, pickedKey: 'kept' }]);
    const { filter, onChange, onPick } = await pathChart({ data }, ['string'], ['pickedKey']);
    const path = pathMark();
    pointEvent(path, at(path, 5));
    const kept = members('string', 'kept');
    expect(filter.get()).toEqual(kept);
    onChange.mockClear();
    pointEvent(path, at(path, 2));
    expect(filter.get()).toEqual(kept);
    expect(onChange).not.toHaveBeenCalled();
    expect(onPick.mock.lastCall?.[1][0]?.values).not.toHaveProperty('pickedKey');
  });

  it('keeps a series-only filter when another point on the same line is clicked', async () => {
    const data = dateRows.map((row) => ({ ...row, pickedSeries: 'A' }));
    const { filter, onPick } = await pathChart({
      data, children: <Layer mark="line" color={series.discrete} />,
    }, ['string'], ['pickedSeries']);
    const path = pathMark();
    pointEvent(path, at(path, 1));
    expect(filter.get()).toEqual(members('string', 'A'));
    pointEvent(path, at(path, 3));
    expect(filter.get()).toEqual(members('string', 'A'));
    expect(onPick).toHaveBeenLastCalledWith([{ pickedSeries: 'A' }], [{ layer: 0, values: data[3] }]);
    pointEvent(path, at(path, 3));
    expect(filter.get()).toEqual(all);
  });

  it('keeps coincident series and a line over an area separately selectable', async () => {
    const { filter } = await pathChart({
      data: dateRows.flatMap((row) => ['A', 'B'].map((pickedSeries) => ({ ...row, pickedSeries }))),
      children: [<Layer key="area" mark="area" color={series.discrete} />, <Layer key="line" mark="line" color={series.discrete} />],
    });
    for (const path of [pathMark('line', 0), pathMark('line', 1), pathMark('area', 0)]) {
      pointEvent(path, at(path, 2));
      expect(filter.get()).toEqual(members('date', calendar[2]));
      pointEvent(path, at(path, 2));
      expect(filter.get()).toEqual(all);
    }
  });

  const tipText = (): string | null => document.querySelector('[data-rfm-tooltip]')?.textContent ?? null;
  const between = (p: Pixel, q: Pixel, t: number): Pixel => [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];

  it('sends and shows the first drawn date at the exact midpoint', async () => {
    const { filter } = await pathChart({
      data: dateRows.slice(0, 2), width: 420,
      children: <><Axis field={day} visible={false} /><Axis field={f.units} visible={false} />
        <Layer mark="line" tooltipText={text`${day}`} /></>,
    });
    const path = pathMark();
    const [x, y] = between(at(path, 0), at(path, 1), 0.5);
    const svg = path.ownerSVGElement!;
    const box = svg.getBoundingClientRect();
    const rect = vi.spyOn(svg, 'getBoundingClientRect').mockReturnValue({ ...box, left: Math.floor(x) - x });
    try {
      const midpoint: Pixel = [Math.floor(x), y];
      pointEvent(path, [midpoint[0] + 0.75, midpoint[1] + 0.75], false, 'pointermove');
      const tip = tipText();
      pointEvent(path, midpoint);
      expect(filter.get()).toEqual(members('date', calendar[0]));
      expect(tip).toBe(calendar[0]);
    } finally {
      rect.mockRestore();
    }
  });

  it('does not overwrite a date with the first row when a measure is zero on a log axis', async () => {
    const other = field('pickedOther', 'number');
    const { filter } = await pathChart({
      data: dateRows.map((row, i) => ({ ...row, units: i === 2 ? 0 : row.units, pickedOther: [10, 50, 12, 90, 30][i] })),
      columns: [other.continuous], rows: [f.units.continuous],
      children: <><Axis field={f.units} scale="log" /><Layer mark="line" path={day.discrete} /></>,
    });
    const path = pathMark();
    const kept = { kind: 'in', values: [{ kind: 'date', value: calendar[4] }] } as const;
    filter.set(kept);
    pointEvent(path, at(path, vertices(path).length - 1));
    expect(filter.get()).toEqual(kept);
  });

  it('picks along the dates when a measure is zero on a log axis', async () => {
    const { filter, onPick } = await pathChart({
      data: dateRows.map((row, i) => ({ ...row, pickedSeries: 'A', units: i === 2 ? 0 : row.units })),
      children: <><Axis field={f.units} scale="log" /><Layer mark="line" color={series.discrete} /></>,
    }, ['string'], ['pickedSeries']);
    const path = pathMark();
    pointEvent(path, at(path, 3));
    expect(filter.get()).toEqual(members('string', 'A'));
    expect(onPick.mock.lastCall?.[1][0]?.values).toMatchObject({ pickedDay: new Date(calendar[3]) });
  });

  it('sends nothing when a path has no finite distance', async () => {
    const { filter, onPick } = await pathChart({ columns: [index.continuous], rows: [f.units.continuous],
      data: dateRows.map((row, i) => ({ ...row, pickedDay: i })),
    }, ['integer']);
    const path = pathMark();
    pointEvent(path, [Number.MAX_VALUE, Number.MAX_VALUE]);
    expect(filter.get()).toEqual(all);
    expect(onPick).not.toHaveBeenCalled();
  });

  it('keeps the series but refuses a corner field on a filled polygon', async () => {
    const other = field('pickedOther', 'number');
    const { filter, onPick } = await pathChart({
      data: [
        { pickedOther: 2, units: 2, pickedDay: 1, pickedSeries: 'A' },
        { pickedOther: 8, units: 2, pickedDay: 2, pickedSeries: 'A' },
        { pickedOther: 2, units: 8, pickedDay: 3, pickedSeries: 'A' },
      ],
      columns: [other.continuous], rows: [f.units.continuous],
      children: <Layer mark="polygon" path={index.discrete} color={series.discrete} />,
    }, ['string', 'integer'], ['pickedSeries', 'pickedDay']);
    const path = pathMark();
    const inside = between(at(path, 1), between(at(path, 0), at(path, 2), 0.5), 0.2);
    pointEvent(path, inside);
    expect(filter.get()).toEqual(all);
    expect(onPick).toHaveBeenLastCalledWith([{ pickedSeries: 'A' }], [{ layer: 0, values: { pickedSeries: 'A' } }]);
    expect(host.querySelector('[data-rfm-refusal]')?.textContent).toContain('By point: a selected mark has no field pickedDay');
  });

  it('takes the nearest point in the plane where both axes are measures', async () => {
    const other = field('pickedOther', 'number');
    const { filter } = await pathChart({
      data: dateRows.map((r, i) => ({ ...r, pickedOther: [10, 50, 12, 90, 30][i] })), columns: [other.continuous], rows: [f.units.continuous],
      children: <Layer mark="line" path={day.discrete} tooltipText={text`${day}`} />,
    });
    const path = pathMark();
    for (const [i, date] of calendar.entries()) {
      const here = between(at(path, i), at(path, i === 4 ? 3 : i + 1), 0.1);
      pointEvent(path, here, false, 'pointermove');
      const tip = tipText();
      pointEvent(path, here);
      expect(filter.get()).toEqual(members('date', date));
      expect(tip).toBe(date);
    }
  });

  it.each(['rows', 'columns'] as const)('tells the ends of a line across one category on %s apart', async (band) => {
    const value = band === 'rows' ? 'columns' : 'rows';
    const { filter } = await pathChart({
      data: ['A', 'B'].flatMap((pickedPane, i) => dateRows.slice(0, 2).map((row, k) => ({ ...row, units: 2 + i * 3 + k * 4, pickedPane }))),
      [band]: [pane.discrete], [value]: [f.units.continuous],
      children: <Layer mark="line" path={day.discrete} detail={pane.discrete} tooltipText={text`${pane} ${day} ${f.units}`} />,
    });
    const path = pathMark();
    for (const [t, date, tip] of [[0, calendar[0], 'A 2024-01-01 2'], [0.8, calendar[1], 'A 2024-01-02 6']] as const) {
      const here = between(at(path, 0), at(path, 1), t);
      pointEvent(path, here, false, 'pointermove');
      const hovered = tipText();
      pointEvent(path, here);
      expect(filter.get()).toEqual(members('date', date));
      expect(hovered).toBe(tip);
    }
  });

  it('leaves the line of a grand total as it was: its tooltip, and no selection', async () => {
    const { filter } = await pathChart({
      data: ['A', 'B'].flatMap((pickedPane) => dateRows.map((row) => ({ ...row, pickedPane }))),
      columns: [day.continuous], rows: [pane.discrete, f.units.continuous], height: 400,
      totals: [{ rows: dateRows.map((r) => ({ ...r })), across: [pane] }],
    });
    const total = [...host.querySelectorAll<SVGPathElement>('svg .mark-line.role-mark > path')].at(-1)!;
    pointEvent(total, at(total, 2), false, 'pointermove');
    expect(tipText()).toContain(calendar[2]);
    pointEvent(total, at(total, 2));
    expect(filter.get()).toEqual(all);
    expect(host.querySelector('[data-rfm-refusal]')).toBeNull();
  });

  it('shows the date before the click where two points of one date are drawn, and nothing on a label', async () => {
    const { filter } = await pathChart({
      data: dateRows.flatMap((row, i) => i === 2 ? [row, { ...row, units: 2.01 }] : [row]),
      children: <Layer mark="line" label={f.units.continuous} tooltipText={text`Date: ${day} Units: ${f.units}`} />,
    });
    pointEvent(host.querySelector<SVGElement>('svg .mark-text.role-mark > text') as SVGPathElement, [100, 100], false, 'pointermove');
    expect(tipText()).toBeNull();
    const path = pathMark();
    pointEvent(path, at(path, 2), false, 'pointermove');
    expect(tipText()).toContain(calendar[2]);
    pointEvent(path, at(path, 2));
    expect(filter.get()).toEqual(members('date', calendar[2]));
  });
});

describe('tooltips', () => {
  const bold = textStyle({ bold: true, color: '#1f77b4' });
  function Tipped(): ReactElement {
    return (
      <Chart id="tips" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]} width={300} height={200}>
        <Layer mark="bar" color={scales.fruitColors} tooltipText={text`Fruit: ${bold}${f.fruit}${baseStyle}\nUnits: ${f.units}`} />
      </Chart>
    );
  }

  const tooltip = (): HTMLElement | null => document.querySelector<HTMLElement>('[data-rfm-tooltip]');
  const runs = (box: HTMLElement): [string, string, string][] =>
    [...box.querySelectorAll<HTMLElement>('span')].filter((s) => s.children.length === 0).map((s) => [s.textContent ?? '', s.style.fontWeight, s.style.color]);

  it('reports each tooltip part with the style its template sets', async () => {
    const chart = await renderChart(<Tipped />);
    const layer = chart.grammar?.layers[0];
    expect(layer?.tooltip).toEqual(['Fruit: ', { field: 'fruit' }, '\nUnits: ', { field: 'units' }]);
    expect(layer?.tooltipStyles).toEqual([null, { bold: true, italic: null, underline: null, fontFamily: null, fontSize: null, color: '#1f77b4', align: null }, null, null]);
  });

  it('shows the hovered mark its tooltip in the template styles', async () => {
    await renderChart(<Tipped />);
    const [first] = [...host.querySelectorAll<SVGElement>('.mark-rect path')];
    act(() => {
      first?.dispatchEvent(new MouseEvent('pointermove', { bubbles: true, clientX: 40, clientY: 50 }));
    });
    const box = tooltip();
    expect(box?.getAttribute('role')).toBe('tooltip');
    expect(box?.textContent).toBe('Fruit: appleUnits: 40');
    expect(runs(box!)).toEqual([
      ['Fruit: ', '', ''],
      ['apple', 'bold', 'rgb(31, 119, 180)'],
      ['Units: ', '', ''],
      ['40', '', ''],
    ]);
    act(() => {
      first?.dispatchEvent(new MouseEvent('mouseout', { bubbles: true }));
    });
    expect(tooltip()).toBeNull();
  });

  it('shows the focused mark its tooltip, and Escape hides it', async () => {
    await renderChart(<Tipped />);
    const chart = host.querySelector<HTMLElement>('[data-rfm-chart="tips"]');
    const key = (k: string): void =>
      act(() => {
        chart?.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true }));
      });
    key('ArrowRight');
    await vi.waitFor(() => expect(tooltip()?.textContent).toContain('Fruit: apple'));
    key('Escape');
    expect(tooltip()).toBeNull();
  });
});

describe('legends', () => {
  it('masks explicit Measure Names entries by the control, not by whether rows exist', async () => {
    const mv = unpivotedMeasures(field('measureNames', 'string'), field('measureValues', 'number'), [
      { key: 'z', title: 'Zulu' },
      { key: 'a', title: 'Amber' },
    ]);
    const scale = colorScale.categorical(mv.names.discrete, { members: ['Zulu', 'Amber'], assign: { Zulu: '#123456' } });
    const rows = [{ measureNames: 'z', measureValues: 1 }];
    const entries = async (data: typeof rows, keptMeasureNames?: readonly string[]): Promise<unknown> => {
      const state = await render(<ColorLegend id="names" data={data} scale={scale} keptMeasureNames={keptMeasureNames} />);
      return (component(state, 'names').content as { entries: { label: string; color: string }[] }).entries.map(({ label, color }) => [label, color]);
    };
    expect(await entries([])).toEqual([['Zulu', '#123456'], ['Amber', '#4e79a7']]);
    expect(await entries([], ['Amber'])).toEqual([['Amber', '#4e79a7']]);
    expect(await entries(rows, [])).toEqual([]);
  });

  it("draws the kept Measure Names entries' swatches at the marks' opacity", async () => {
    const mv = unpivotedMeasures(field('measureNames', 'string'), field('measureValues', 'number'), [
      { key: 'z', title: 'Zulu' },
      { key: 'a', title: 'Amber' },
    ]);
    const scale = colorScale.categorical(mv.names.discrete, { members: ['Zulu', 'Amber'], assign: { Zulu: '#123456' } });
    const fills = async (keptMeasureNames?: readonly string[]): Promise<(string | null)[]> => {
      await render(<ColorLegend id="faded-names" data={[]} scale={scale} keptMeasureNames={keptMeasureNames} opacity={0.6} />);
      return [...host.querySelectorAll('[data-rfm-legend="faded-names"] li rect')].map((r) => r.getAttribute('fill'));
    };
    expect(await fills()).toEqual(['#71859a', '#95afca']);
    expect(await fills(['Amber'])).toEqual(['#95afca']);
  });

  it('lists a categorical scale in order with its colors, and reports clicks as a selection', async () => {
    const onSelect = vi.fn<(s: Selection) => void>();
    const s = await render(<ColorLegend id="lf" scale={scales.fruitColors} data={firstMonth} onSelect={onSelect} selected={[{ fruit: 'pear' }]} />);
    const content = component(s, 'lf');
    expect(content.kind).toBe('color-legend');
    expect(content.content).toMatchObject({
      field: 'fruit',
      title: 'Fruit',
      type: 'discrete',
      entries: [
        { value: 'apple', label: 'apple', color: '#59a14f' },
        { value: 'pear', label: 'pear', color: '#edc948' },
        { value: 'plum', label: 'plum', color: '#b07aa1' },
      ],
      ramp: null,
      selected: ['pear'],
    });
    const options = host.querySelectorAll<HTMLElement>('[role="option"]');
    act(() => options[0]?.click());
    expect(onSelect).toHaveBeenLastCalledWith([{ fruit: 'apple' }]);
    act(() => {
      options[2]?.dispatchEvent(new MouseEvent('click', { bubbles: true, ctrlKey: true }));
    });
    expect(onSelect).toHaveBeenLastCalledWith([{ fruit: 'pear' }, { fruit: 'plum' }]);
    act(() => options[1]?.click());
    expect(onSelect).toHaveBeenLastCalledWith([]);
  });

  it("draws each swatch opaque, its color over white at the marks' opacity, and reports the scale's colors", async () => {
    const s = await render(<ColorLegend id="lo" scale={scales.fruitColors} data={firstMonth} opacity={0.7} />);
    const entries = (component(s, 'lo').content as { entries: { color: string | null }[] }).entries;
    expect(entries.map((e) => e.color)).toEqual(['#59a14f', '#edc948', '#b07aa1']);
    const fills = [...host.querySelectorAll('[data-rfm-legend="lo"] li rect')].map((r) => r.getAttribute('fill'));
    // #edc948 at 0.7: Tableau's swatch reads #f2d97f.
    expect(fills).toEqual(['#8bbd84', '#f2d97f', '#c8a2bd']);
  });

  it('draws a continuous color scale as a ramp with formatted ends', async () => {
    const s = await render(<ColorLegend id="lg" scale={scales.growthColors} data={firstMonth} />);
    expect(component(s, 'lg').content).toMatchObject({
      type: 'continuous',
      entries: [],
      ramp: { min: -0.2, max: 0.2, minLabel: '-20%', maxLabel: '20%', stops: [{ value: -0.2 }, { value: 0 }, { value: 0.2 }] },
    });
  });

  it('samples a continuous size scale and lists shapes', async () => {
    const s = await render(
      <>
        <SizeLegend id="ls" scale={scales.costSizes} data={firstMonth} mark="circle" />
        <ShapeLegend id="lsh" scale={scales.fruitShapes} data={firstMonth} />
      </>,
    );
    // From the least to the greatest cost drawn ($28.80 to $115.92), with the multiples of $20 between them, sized
    // on the scale's range from zero.
    const sizes = component(s, 'ls').content as { entries: { label: string; size: number | null }[] };
    expect(sizes.entries.map((e) => e.label)).toEqual(['$29', '$40', '$60', '$80', '$100', '$116']);
    expect(sizes.entries.map((e) => Math.round(e.size ?? 0))).toEqual([97, 123, 170, 216, 263, 300]);
    const shapes = component(s, 'lsh').content as { entries: { value: unknown; shape: string | null }[] };
    expect(shapes.entries.map((e) => [e.value, e.shape])).toEqual([
      ['apple', 'circle'],
      ['pear', 'triangle-up'],
      ['plum', 'diamond'],
    ]);
  });

  it('given the field, draws the scale its chart takes for it', async () => {
    const s = await render(
      <>
        <SizeLegend id="lsf" scale={f.fruit.discrete} data={firstMonth} mark="bar" />
        <ShapeLegend id="lshf" scale={f.fruit.discrete} data={firstMonth} />
      </>,
    );
    const sizes = component(s, 'lsf').content as { entries: { value: unknown; size: number | null }[] };
    expect(sizes.entries.map((e) => [e.value, e.size])).toEqual([
      ['apple', 4],
      ['pear', 14],
      ['plum', 24],
    ]);
    const shapes = component(s, 'lshf').content as { entries: { shape: string | null }[] };
    expect(shapes.entries.map((e) => e.shape)).toEqual(['circle', 'square', 'cross']);
  });

  it('serves several charts: the members come from the scale, not from one chart', async () => {
    const s = await render(
      <ColorLegend id="lr" scale={scales.regionColors} data={[...firstMonth.slice(0, 3), ...firstMonth.slice(9)]} title={null} />,
    );
    const content = component(s, 'lr').content as { title: string; entries: { value: unknown }[] };
    expect(content.entries.map((e) => e.value)).toEqual(['North', 'South', 'East', 'West']);
    expect(content.title).toBe('');
  });

  it('agrees with its chart on the members of drawn marks when another layer\'s rows have no member', async () => {
    // Bars by fruit on one measure; a line on another measure whose rows carry no fruit.
    const rows = [
      ...byRegion.map((r) => ({ region: r['region'], fruit: 'pear', units: r['units'], revenue: null })),
      ...byRegion.map((r) => ({ region: r['region'], fruit: null, units: null, revenue: r['revenue'] })),
    ];
    const s = await render(
      <>
        <Chart id="mixed" data={rows} columns={[f.region.discrete]} rows={[dualAxis(f.units.continuous, f.revenue.continuous)]}>
          <Layer mark="bar" measure={f.units} color={scales.fruitColors} />
          <Layer mark="line" measure={f.revenue} />
        </Chart>
        <ColorLegend id="lm" scale={scales.fruitColors} data={rows} measures={[f.units]} />
      </>,
    );
    const chart = s.charts[0] as ProbeChart;
    expect(chart.warnings).toEqual([]);
    const line = chart.layers.find((l) => (l.name ?? '').startsWith('rfm_layer_1_') && l.markType === 'line');
    expect(line?.items).toHaveLength(byRegion.length);
    const legend = component(s, 'lm').content as { entries: { value: unknown }[] };
    expect(legend.entries.map((e) => e.value)).toEqual(['apple', 'pear', 'plum']);
    expect(chart.scales.find((sc) => sc.name === 'color')?.domain).toEqual(['apple', 'pear', 'plum']);
  });
});

describe('text, image and KPI components', () => {
  it('renders a text block with styled runs and values', async () => {
    const block = componentCases.find((c) => c.name === 'text-block')?.element as ReactElement;
    const s = await render(
      <Dashboard id="d" width={400} height={200}>
        <Zone id="title" rect={[0, 0, 400, 80]}>
          {block}
        </Zone>
      </Dashboard>,
    );
    const c = component(s, 'title-block');
    expect(c).toMatchObject({ kind: 'text', zone: 'title' });
    const content = c.content as { text: string; runs: { text: string; bold: boolean; italic: boolean; fontSize: number | null }[] };
    expect(content.text).toBe('Orchard overview\nRegion: North · updated 2024-06-30');
    expect(content.runs.find((r) => r.text === 'Orchard overview')).toMatchObject({ bold: true, fontSize: 18 });
    expect(content.runs.find((r) => r.text === 'North')).toMatchObject({ bold: true });
    expect(content.runs.find((r) => r.text === ' · updated ')).toMatchObject({ italic: true });
    expect(host.querySelector('[data-rfm-text="title-block"]')?.textContent).toBe('Orchard overviewRegion: North · updated 2024-06-30');
  });

  it('renders text with line breaks inside a run', async () => {
    const s = await render(<TextBlock id="tb" paragraphs={[{ runs: [{ text: 'one\ntwo' }] }]} />);
    expect((component(s, 'tb').content as { text: string }).text).toBe('one\ntwo');
    expect(host.querySelectorAll('[data-rfm-text="tb"] br')).toHaveLength(1);
  });

  it('fits, stretches or centres an image', async () => {
    const s = await render(
      <>
        <ImageZone id="i1" src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" alt="dot" fit="fit" center />
        <ImageZone id="i2" src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" alt="dot" fit="stretch" />
        <ImageZone id="i3" src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" alt="dot" fit="none" />
      </>,
    );
    expect(component(s, 'i1').content).toEqual({ src: 'data:image/gif;base64,R0lGODlhAQABAAAAACw=', alt: 'dot', fit: 'fit', center: true });
    const fits = [...host.querySelectorAll('img')].map((img) => [img.style.objectFit, img.style.width]);
    expect(fits).toEqual([
      ['contain', '100%'],
      ['fill', '100%'],
      ['', ''],
    ]);
  });

  it('renders a KPI with its formatted value and secondary value', async () => {
    const s = await render(<KpiCard id="k" label="Total revenue" value={123456.7} format={formats.currency} secondary={{ label: 'Units', value: 9876, format: formats.integer }} />);
    expect(component(s, 'k')).toMatchObject({
      kind: 'kpi',
      content: { label: 'Total revenue', value: '$123,457', secondary: { label: 'Units', value: '9,876' } },
    });
    expect(host.querySelector('[data-rfm-kpi="k"]')?.textContent).toContain('$123,457');
  });
});

describe('rendered-view evidence', () => {
  const bold = textStyle({ bold: true, color: '#1f77b4' });
  const evidence = (): ProbeEvidence => {
    const probe = globalThis.__rfmProbe;
    if (!probe) throw new Error('no probe');
    return probe.evidence('[data-rfm-dashboard]');
  };

  it('reads titles, text and legends with their computed styles, by zone', async () => {
    await render(
      <Dashboard id="d" width={600} height={400}>
        <Zone id="z-text" rect={[0, 0, 600, 40]}>
          <TextBlock id="tb" paragraphs={[{ align: 'center', runs: [{ text: 'Units ', bold: true, fontSize: 12 }, { text: 'by region', color: '#cc0000' }] }]} />
        </Zone>
        <Zone id="z-chart" rect={[0, 40, 400, 360]}>
          <Chart id="c" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]} title={[{ runs: [{ text: 'Titled' }] }]}>
            <Layer mark="bar" color={scales.fruitColors} />
          </Chart>
        </Zone>
        <Zone id="z-untitled" rect={[400, 40, 200, 160]}>
          <Chart id="u" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]}>
            <Layer mark="bar" />
          </Chart>
        </Zone>
        <Zone id="z-legend" rect={[400, 200, 200, 200]}>
          <ColorLegend id="l" scale={scales.fruitColors} data={firstMonth} />
        </Zone>
      </Dashboard>,
    );
    const e = evidence();
    const text = e.texts.find((t) => t.zone === 'z-text');
    expect(text?.lines).toHaveLength(1);
    expect(text?.lines[0]?.align).toBe('center');
    // Unset properties take Tableau's defaults for a text object: Tableau Book, 9 pt, #666666.
    expect(text?.lines[0]?.runs.map((r) => [r.text, r.fontFamily, r.fontWeight, r.fontSizePx, r.color])).toEqual([
      ['Units ', 'Tableau Book', 700, 16, '#666666'],
      ['by region', 'Tableau Book', 400, 12, '#cc0000'],
    ]);
    expect(e.texts.filter((t) => t.role === 'worksheetTitle').map((t) => [t.zone, t.shown, t.lines.flatMap((l) => l.runs.map((r) => r.text))])).toEqual([
      ['z-chart', true, ['Titled']],
      ['z-untitled', false, []],
    ]);
    expect(e.texts.find((t) => t.role === 'legendTitle')?.lines[0]?.runs[0]?.text).toBe('Fruit');
    expect(e.legends).toEqual([
      {
        zone: 'z-legend',
        kind: 'color',
        title: 'Fruit',
        content: {
          type: 'categorical',
          entries: [
            { label: 'apple', color: '#59a14f', image: false, selected: false },
            { label: 'pear', color: '#edc948', image: false, selected: false },
            { label: 'plum', color: '#b07aa1', image: false, selected: false },
          ],
          scrollable: false,
        },
      },
    ]);
  });

  it('draws a legend title given as paragraphs in their style, over the legend title defaults', async () => {
    await render(
      <Dashboard id="d" width={200} height={200}>
        <Zone id="z-legend" rect={[0, 0, 200, 200]}>
          <ColorLegend id="l" scale={scales.fruitColors} data={firstMonth} title={[{ align: 'center', runs: [{ text: 'Fruit (kind)', bold: true, fontFamily: 'Arial', fontSize: 8 }] }]} />
        </Zone>
      </Dashboard>,
    );
    const e = evidence();
    const line = e.texts.find((t) => t.role === 'legendTitle')?.lines[0];
    expect(line?.align).toBe('center');
    expect(line?.runs.map((r) => [r.text, r.fontFamily, r.fontWeight, r.color])).toEqual([['Fruit (kind)', 'Arial', 700, '#333333']]);
    expect(e.legends[0]?.title).toBe('Fruit (kind)');
  });

  it('reads the controls the app\'s control components report, and skips a content of another shape', () => {
    const element = document.createElement('div');
    host.append(element);
    const content = { kind: 'filter', title: 'Region', mode: 'list', multiple: true, shownValue: null,
      members: [{ label: '(All)', selected: true }, { label: 'North', selected: true }], readouts: [] };
    const e = readEvidence([], [
      { kind: 'control', zone: 'z-filter', element, content },
      { kind: 'control', zone: 'z-other', element, content: { kind: 'filter', mode: 'wheel' } },
      { kind: 'control', zone: 'z-gone', element: document.createElement('div'), content },
    ], host);
    expect(e.controls).toEqual([
      { zone: 'z-filter', ...content, membersComplete: true, search: null, classes: [] },
    ]);
  });

  it('reads axes and nested headers outer level first, and hides their text for the mark colours', async () => {
    await render(
      <Dashboard id="d" width={600} height={400}>
        <Zone id="z" rect={[0, 0, 600, 400]}>
          {chartCase('nested-headers-columns')}
        </Zone>
      </Dashboard>,
    );
    const [axes] = evidence().axes;
    expect(axes?.zone).toBe('z');
    // The discrete innermost field's axis is a header row along the bottom with its field label.
    const fruits = ['apple', 'pear', 'plum'];
    expect(axes?.headers).toEqual([
      { position: 'top', labels: ['H1', 'H2', 'North', 'South', 'East', 'North', 'South', 'East'] },
      { position: 'bottom', labels: Array.from({ length: 6 }, () => fruits).flat() },
    ]);
    expect(axes?.fieldLabels).toEqual([{ position: 'bottom', labels: ['Fruit'] }]);
    expect(axes?.axes.map((a) => [a.position, a.ticks])).toEqual([['left', ['250', '200', '150', '100', '50', '0']]]);
    expect(axes?.axes[0]?.rect?.height).toBeGreaterThan(0);
    // Its length is the pane's: the scale's range, never longer than its bounds (which can
    // also hold the labels' overhang).
    const length = axes?.axes[0]?.length ?? 0;
    expect(length).toBeGreaterThan(0);
    expect(length).toBeLessThanOrEqual(axes?.axes[0]?.rect?.height ?? 0);
    expect(axes?.titles).toEqual([{ position: 'left', text: 'Units' }]);
    // Every label read above is one the mark-colour view hides.
    const guide = [...host.querySelectorAll<SVGElement>('text')].filter((t) => t.matches(GUIDE_TEXT)).map((t) => t.textContent);
    expect(guide).toEqual(expect.arrayContaining(['H1', 'North', 'apple', 'Fruit', '250', 'Units']));
    globalThis.__rfmProbe?.isolateMarks(true);
    expect(document.querySelectorAll('#rfm-isolate-marks')).toHaveLength(1);
    // Tick marks are hidden; rulers stay, drawn in the panes as Tableau draws them.
    expect(document.querySelector('#rfm-isolate-marks')?.textContent).toContain(' .role-axis-tick,');
    expect(document.querySelector('#rfm-isolate-marks')?.textContent).not.toContain('.role-axis-domain');
    globalThis.__rfmProbe?.isolateMarks(false);
    expect(document.querySelector('#rfm-isolate-marks')).toBeNull();
  });

  describe('promoted column header sides', () => {
    const section = field('section', 'string');
    const token = field('token', 'string');
    const lane = field('lane', 'string');
    const amount = field('amount', 'number');
    const count = field('count', 'number');
    const ragged = [
      { section: 'Birch', token: 'Kite', lane: 'One', amount: 1, count: 3 },
      { section: 'Cedar', token: 'Moth', lane: 'One', amount: 1, count: 7 },
    ];
    const inLanes = [...ragged, ...ragged.map((row) => ({ ...row, lane: 'Two' }))];
    const chart = (children: ChartProps['children'], rows: ChartProps['rows'] = [amount.continuous], data = ragged): ReactElement<ChartProps> => (
      <Chart id="sides" data={data} columns={[section.discrete, token.discrete]} rows={rows}>{children}</Chart>
    );
    const draw = async (child: ReactElement<ChartProps>): Promise<ProbeChart> => {
      const result = await renderChart(
        <Dashboard id="d" width={480} height={320}>
          <Zone id="z" rect={[0, 0, 480, 320]}>{child}</Zone>
        </Dashboard>,
      );
      expect(result.status).toBe('rendered');
      return result;
    };
    const top = { position: 'top', labels: ['Birch', 'Cedar'] };
    const bottom = { position: 'bottom', labels: ['Kite', 'Moth'] };
    const centre = (item: ProbeItem, axis: 'x' | 'y'): number => item.bounds[axis] + item.bounds[axis === 'x' ? 'width' : 'height'] / 2;
    const items = (result: ProbeChart, name: string): ProbeItem[] => result.layers.filter((layer) => layer.name?.startsWith(name)).flatMap((layer) => layer.items);

    it('reports exact top and bottom lists and centres each lower label over its own cell', async () => {
      const result = await draw(chart(<Layer mark="bar" />));
      expect(evidence().axes[0]?.headers).toEqual([top, bottom]);
      const labels = items(result, 'rfm_header_columns_token_marks');
      const bars = items(result, 'rfm_layer_0_');
      expect(labels).toHaveLength(2);
      expect(bars).toHaveLength(2);
      for (const label of labels) {
        const bar = bars.find((b) => datumOf(b, 'token') === datumOf(label, 'label'));
        if (!bar) throw new Error('lower label has no matching pane');
        expect(Math.abs(centre(label, 'x') - centre(bar, 'x'))).toBeLessThanOrEqual(0.5);
      }
    });

    it('draws the lower band on a dual axis with both grids', async () => {
      const result = await draw(chart(
        <>
          <Axis field={amount} grid />
          <Axis field={count} grid />
          <Layer mark="bar" measure={amount} />
          <Layer mark="circle" measure={count} />
        </>,
        [dualAxis(amount.continuous, count.continuous)],
      ));
      expect(evidence().axes[0]?.headers).toEqual([top, bottom]);
      expect(items(result, 'rfm_layer_0_')).toHaveLength(2);
      expect(items(result, 'rfm_layer_1_')).toHaveLength(2);
    });

    it('reserves a strip for the row field label when only the lower column band is visible', async () => {
      const result = await draw(chart(
        <>
          <Header field={section} visible={false} />
          <Header field={token} title={null} />
          <Header field={lane} title="Work lane" />
          <Layer mark="bar" />
        </>,
        [lane.discrete, amount.continuous],
        inLanes,
      ));
      const [axes] = evidence().axes;
      expect(axes?.headers.filter((header) => header.position !== 'left')).toEqual([bottom]);
      expect(axes?.fieldLabels).toEqual([{ position: 'left', labels: ['Work lane'] }]);
      const [fieldLabel] = items(result, 'rfm_header_label_rows_lane_marks');
      const labels = items(result, 'rfm_header_rows_lane_marks');
      const bars = items(result, 'rfm_layer_0_');
      if (!fieldLabel) throw new Error('no row field label');
      expect(labels).toHaveLength(2);
      expect(bars).toHaveLength(4);
      for (const label of labels) {
        const bar = bars.find((b) => datumOf(b, 'lane') === datumOf(label, 'label'));
        if (!bar) throw new Error('row label has no matching pane');
        expect(fieldLabel.bounds.y + fieldLabel.bounds.height).toBeLessThanOrEqual(bar.bounds.y + 0.5);
        expect(Math.abs(centre(label, 'y') - centre(bar, 'y'))).toBeLessThanOrEqual(2);
      }
    });

    describe('three column levels of different heights', () => {
      const region = field('region', 'string');
      const heights = { region: 22, section: 80, token: 56 };
      const data = [
        { region: 'Isle', section: 'Birch', token: 'Kite', lane: 'One', amount: 1 },
        { region: 'Isle', section: 'Cedar', token: 'Moth', lane: 'One', amount: 1 },
        { region: 'Main', section: 'Birch', token: 'Moth', lane: 'One', amount: 1 },
      ].flatMap((row) => [row, { ...row, lane: 'Two' }]);
      const wide = async (labels: { column: string | null; row: string | null }): Promise<ProbeChart> => draw(
        <Chart id="sides" data={data} columns={[region.discrete, section.discrete, token.discrete]} rows={[lane.discrete, amount.continuous]}>
          <Header field={region} height={heights.region} title={labels.column} />
          <Header field={section} height={heights.section} title={null} />
          <Header field={token} height={heights.token} title={null} />
          <Header field={lane} title={labels.row} />
          <Layer mark="bar" />
        </Chart>,
      );
      const one = (result: ProbeChart, name: string): ProbeItem => {
        const [item] = items(result, name);
        if (!item) throw new Error(`nothing drawn as ${name}`);
        return item;
      };

      it('draws only the innermost level below, and every band at its own height against the panes', async () => {
        const result = await wide({ column: null, row: null });
        expect(evidence().axes[0]?.headers.filter((header) => header.position !== 'left')).toEqual([
          { position: 'top', labels: ['Isle', 'Main', 'Birch', 'Cedar', 'Birch'] },
          { position: 'bottom', labels: ['Kite', 'Moth', 'Moth'] },
        ]);
        const box = (name: string): ProbeItem['bounds'] => one(result, `rfm_header_columns_${name}_box`).bounds;
        for (const [name, height] of Object.entries(heights)) expect(Math.abs(box(name).height - height)).toBeLessThanOrEqual(2);
        const [outer, inner, lower] = [box('region'), box('section'), box('token')];
        const bars = items(result, 'rfm_layer_0_').map((item) => item.bounds);
        expect(bars).toHaveLength(6);
        const [start, end] = [Math.min(...bars.map((b) => b.y)), Math.max(...bars.map((b) => b.y + b.height))];
        expect(Math.abs(inner.y - outer.y - outer.height)).toBeLessThanOrEqual(2);
        expect(start).toBeGreaterThanOrEqual(inner.y + inner.height - 2);
        expect(lower.y).toBeGreaterThanOrEqual(end - 2);
        expect(lower.y - end).toBeLessThan(15);
        expect(lower.y + lower.height).toBeLessThanOrEqual(321);
      });

      it('draws a row field label in the row of the innermost band above', async () => {
        const result = await wide({ column: null, row: 'Work lane' });
        const label = centre(one(result, 'rfm_header_label_rows_lane_marks'), 'y');
        expect(Math.abs(label - centre(one(result, 'rfm_header_columns_section_marks'), 'y'))).toBeLessThanOrEqual(3);
      });

      it('keeps no second strip for a row field label beside a column field label', async () => {
        const result = await wide({ column: 'Region', row: 'Work lane' });
        expect(items(result, 'rfm_header_label_columns_')).toHaveLength(1);
        expect(evidence().axes[0]?.fieldLabels).toEqual([
          { position: 'left', labels: ['Work lane'] },
          { position: 'top', labels: ['Region'] },
        ]);
        const rows = items(result, 'rfm_header_rows_lane_box').map((item) => item.bounds.y);
        const bars = items(result, 'rfm_layer_0_').map((item) => item.bounds.y);
        expect(Math.min(...bars) - Math.min(...rows)).toBeLessThan(20);
      });
    });

    it('puts only the innermost band below, with a hidden value axis, rows of panes, or three levels', async () => {
      const result = await draw(chart(
        <>
          <Header field={section} title={null} height={40} />
          <Header field={token} title={null} height={16} />
          <Header field={lane} title="Work lane" />
          <Axis field={amount} visible={false} />
          <Layer mark="bar" />
        </>,
        [lane.discrete, amount.continuous],
        inLanes,
      ));
      expect(evidence().axes[0]?.headers.filter((header) => header.position !== 'left')).toEqual([top, bottom]);
      const [rowLabel] = items(result, 'rfm_header_label_rows_lane_marks');
      const [outer] = items(result, 'rfm_header_columns_section_marks');
      if (!rowLabel || !outer) throw new Error('no row field label or outer band');
      expect(Math.abs(centre(rowLabel, 'y') - centre(outer, 'y'))).toBeLessThanOrEqual(1);

      await draw(
        <Chart id="sides" data={ragged} columns={[section.discrete, lane.discrete, token.discrete]} rows={[amount.continuous]}>
          <Layer mark="bar" />
        </Chart>,
      );
      expect(evidence().axes[0]?.headers).toEqual([{ position: 'top', labels: [...top.labels, 'One', 'One'] }, bottom]);

      await draw(chart(<><Header field={section} visible={false} /><Header field={token} title="Token" /><Layer mark="bar" /></>));
      expect(evidence().axes[0]?.headers).toEqual([bottom]);
      expect(evidence().axes[0]?.fieldLabels).toEqual([{ position: 'top', labels: ['Token'] }]);
    });

    it('does not move the outer band when the innermost level is hidden', async () => {
      await draw(chart(<><Header field={token} visible={false} /><Layer mark="bar" /></>));
      expect(evidence().axes[0]?.headers).toEqual([top]);
    });

    const table = (): ReactElement<ChartProps> => chart(
      <>
        <Header field={section} title="Section" />
        <Header field={token} title="Token" />
        <Layer mark="text" label={amount.continuous} />
      </>,
      [lane.discrete],
      inLanes,
    );

    it('keeps both bands above without a row value axis, with the same compiled bytes', async () => {
      const input = table();
      const grammar = compileGrammar(describeChart(input.props), inLanes, { width: 480, height: 320 });
      const bytes = JSON.stringify(compileChart({ spec: grammar.spec }));
      expect(createHash('sha256').update(bytes).digest('hex')).toMatchInlineSnapshot(`"49a996c883bbbcc5dd37ed976ed6a03666bf8aaf69a6632b9db5bb6456630896"`);
      await draw(input);
      expect(evidence().axes[0]?.headers.filter((header) => header.position !== 'left')).toEqual([
        { position: 'top', labels: [...top.labels, ...bottom.labels] },
      ]);
    });

    it('keeps the column field label above the outer band without treating its strip as a pane', async () => {
      await draw(chart(
        <>
          <Header field={section} title="Section" />
          <Header field={token} title="Token" />
          <Layer mark="bar" />
        </>,
      ));
      const [axes] = evidence().axes;
      expect(axes?.headers).toEqual([top, bottom]);
      expect(axes?.fieldLabels).toEqual([{ position: 'top', labels: ['Section / Token'] }]);
    });

    it('reports a column label over a data pane as unknown even when its name still matches the band', async () => {
      interface Scene {
        marktype?: string;
        name?: string;
        items?: Scene[];
        y?: number;
        height?: number;
      }
      const input = chart(<Layer mark="bar" />);
      const grammar = compileGrammar(describeChart(input.props), ragged, { width: 480, height: 320 });
      const { view } = await createChartView({ spec: grammar.spec, data: grammar.data });
      try {
        const panes: number[] = [];
        const bands: { items: Scene[]; offset: number }[] = [];
        const walk = (mark: Scene, dy: number): void => {
          if (mark.name === 'rfm_header_columns_token_marks' && mark.items?.length) bands.push({ items: mark.items, offset: dy });
          if (mark.marktype !== 'group') return;
          for (const group of mark.items ?? []) {
            const y = dy + (group.y ?? 0);
            if ((group.height ?? 0) > 0 && group.items?.some((child) => child.name?.startsWith('rfm_layer_'))) {
              panes.push(y + (group.height ?? 0) / 2);
            }
            for (const child of group.items ?? []) walk(child, y);
          }
        };
        walk((view.scenegraph() as unknown as { root: Scene }).root, 0);
        const [{ items: [label], offset } = { items: [], offset: 0 }] = bands;
        if (!label || panes[0] == null) throw new Error('expected a settled header and a pane');
        label.y = panes[0] - offset;
        const reading = readEvidence([{ id: 'sides', zone: 'z', view, element: host, tooltips: null }], [], host);
        expect(reading.axes[0]?.headers.find(({ position }) => position === 'unknown')?.labels).toEqual(['Kite']);
      } finally {
        view.finalize();
      }
    });

    it('leaves the existing plot rectangle unchanged with top bands', async () => {
      await draw(table());
      expect(evidence().plots).toMatchInlineSnapshot(`
        [
          {
            "chart": "sides",
            "rect": {
              "height": 319,
              "width": 438,
              "x": 41,
              "y": 0,
            },
            "zone": "z",
          },
        ]
      `);
    });
  });

  it('reads nested row headers field labels, each above its own band and clear of the cells', async () => {
    await render(
      <Dashboard id="d" width={600} height={400}>
        <Zone id="z" rect={[0, 0, 600, 400]}>
          {chartCase('nested-headers-rows')}
        </Zone>
      </Dashboard>,
    );
    const [axes] = evidence().axes;
    // The bands' field labels, outer first, then the innermost field's, which is the cells' own axis title.
    expect(axes?.fieldLabels).toEqual([{ position: 'left', labels: ['Half', 'Region', 'Fruit'] }]);
    const chart = snap().charts[0];
    const box = (name: string): { x: number; y: number; width: number; height: number } | undefined =>
      chart?.layers.find((l) => l.name === name)?.items[0]?.bounds;
    for (const field of ['half', 'region']) {
      const label = box(`rfm_header_label_rows_${field}_marks`);
      const band = box(`rfm_header_rows_${field}_box_marks`);
      expect(label && band).toBeTruthy();
      if (!label || !band) continue;
      expect(label.x).toBeGreaterThanOrEqual(band.x - 0.5);
      expect(label.x + label.width).toBeLessThanOrEqual(band.x + band.width + 0.5);
      expect(label.y + label.height).toBeLessThanOrEqual(band.y + 0.5);
    }
    const labels = [...host.querySelectorAll<SVGElement>('[class*="rfm_header_label_rows_"] text')];
    expect(labels).toHaveLength(2);
    expect(labels.every((t) => t.matches(GUIDE_TEXT))).toBe(true);
  });

  it.each(['titled', 'untitled', 'hidden'])('aligns nested row labels with their values under a %s column heading', async (heading) => {
    const group = field('group', 'string');
    const item = field('item', 'string');
    const column = field('column', 'string');
    const amount = field('amount', 'number');
    const data = [['A', 'Pear'], ['A', 'Plum'], ['B', 'Pear'], ['B', 'Lime']].flatMap(([group, item], i) =>
      ['Count', 'Weight'].map((column, j) => ({ group, item, column, amount: 10 * i + j })),
    );
    const chart = await renderChart(
      <Chart id="row-label-alignment" data={data} width={480} height={200} rows={[group.discrete, item.discrete]} columns={[column.discrete]}>
        <Header field={column} title={heading === 'titled' ? 'Measures' : null} visible={heading !== 'hidden'} />
        <Layer mark="text" label={amount.continuous} />
      </Chart>,
    );
    expect(chart.status).toBe('rendered');
    const outer = chart.layers.find((l) => l.name === 'rfm_header_rows_group_marks')?.items ?? [];
    const inner = chart.layers.find((l) => l.name === 'rfm_header_rows_item_marks')?.items ?? [];
    expect(inner).toHaveLength(4);
    const centre = (p: ProbeItem): number => p.bounds.y + p.bounds.height / 2;
    const labels = new Map(inner.map((p) => {
      const cell = Number(datumOf(p, 'start'));
      const parent = outer.find((g) => Number(datumOf(g, 'start')) <= cell && cell <= Number(datumOf(g, 'end')));
      if (!parent) throw new Error('row label has no outer header');
      return [JSON.stringify([datumOf(parent, 'label'), datumOf(p, 'label')]), centre(p)];
    }));
    const marks = chart.layers.filter((l) => l.markType === 'text' && l.name?.startsWith('rfm_layer_0_')).flatMap((l) => l.items);
    expect(marks).toHaveLength(data.length);
    for (const mark of marks) {
      const tuple = JSON.stringify([datumOf(mark, 'group'), datumOf(mark, 'item')]);
      const label = labels.get(tuple);
      if (label === undefined) throw new Error(`no row label for ${tuple}`);
      expect(Math.abs(centre(mark) - label), tuple).toBeLessThanOrEqual(2);
    }
  });

  it('draws a pane\'s reference line under nested headers as pieces end to end, one per cell, at the pane\'s value', async () => {
    const group = field('group', 'string');
    const item = field('item', 'string');
    const value = field('value', 'number');
    const rows = [
      { group: 'A', item: 'a1', value: 5 },
      { group: 'B', item: 'b1', value: 3 },
      { group: 'B', item: 'b2', value: 4 },
      { group: 'B', item: 'b3', value: 2 },
    ];
    const chart = await renderChart(
      <Chart id="nested-ref" data={rows} width={400} height={300} rows={[group.discrete, item.discrete]} columns={[value.continuous]}>
        <Layer mark="bar" />
        <ReferenceLine axis={value} value={average(value.continuous)} />
      </Chart>,
    );
    const pieces = chart.layers.filter((l) => /^rfm_ref_line_0_\d+_marks$/.test(l.name ?? '')).flatMap((l) => l.items);
    expect(pieces.map((p) => [datumOf(p, 'group'), datumOf(p, '__rfm_ref_line_0_0')])).toEqual([
      ['A', 5],
      ['B', 3],
      ['B', 3],
      ['B', 3],
    ]);
    // Pane B's three pieces share one x and continue one another down its cells.
    const b = pieces.filter((p) => datumOf(p, 'group') === 'B').map((p) => p.bounds);
    for (const [prev, next] of b.slice(0, -1).map((p, i) => [p, b[i + 1]] as const)) {
      if (!next) continue;
      expect(Math.abs(next.x - prev.x)).toBeLessThanOrEqual(1);
      const gap = next.y - (prev.y + prev.height);
      expect(gap).toBeLessThanOrEqual(1);
      expect(-gap).toBeLessThanOrEqual(prev.width + 1);
    }
  });

  it('reads a map\'s background, scale, extent and projection from its markers, and hides the background in the marks render', async () => {
    await render(
      <Dashboard id="d" width={600} height={400}>
        <Zone id="z" rect={[0, 0, 600, 400]}>
          <div data-rfm-map="symbol" data-rfm-metres-per-pixel="1234.5" data-rfm-map-extent="-10.5,35,20,55.25" data-rfm-map-projection="mercator">
            <div data-rfm-map-background="" />
            {chartCase('nested-headers-columns')}
            <div data-rfm-unknown="3">3 unknown</div>
            <div data-rfm-map-note="">Streets not shown</div>
          </div>
        </Zone>
        <Zone id="y" rect={[0, 0, 600, 400]}>
          {chartCase('nested-headers-columns')}
        </Zone>
      </Dashboard>,
    );
    const read = evidence();
    const [map, chart] = read.axes;
    expect(map?.map).toEqual({
      basemap: true,
      metresPerPixel: 1234.5,
      extent: { west: -10.5, south: 35, east: 20, north: 55.25 },
      projection: 'mercator',
    });
    expect(chart).not.toHaveProperty('map');
    // The app's note is its own statement of an omission, listed by zone; the indicator is not one.
    expect(read.omissions).toEqual([{ zone: 'z', text: 'Streets not shown' }]);
    globalThis.__rfmProbe?.isolateMarks(true);
    const hidden = document.querySelector('#rfm-isolate-marks')?.textContent ?? '';
    for (const marker of ['[data-rfm-map-background]', '[data-rfm-unknown]', '[data-rfm-map-note]', '[data-rfm-omission]']) {
      expect(hidden).toContain(marker);
    }
    globalThis.__rfmProbe?.isolateMarks(false);
  });

  it("keeps a table's own fill in the marks render and clears the default white", async () => {
    const bars = chartCase('nested-headers-columns');
    await render(
      <Dashboard id="d" width={600} height={400}>
        <Zone id="filled" rect={[0, 0, 600, 200]}>
          <Chart {...bars.props} id="filled" background="#e5f1e4" />
        </Zone>
        <Zone id="plain" rect={[0, 200, 600, 200]}>
          <Chart {...bars.props} id="plain" />
        </Zone>
      </Dashboard>,
    );
    const svgOf = (id: string): SVGSVGElement => {
      const svg = host.querySelector<SVGSVGElement>(`[data-rfm-zone="${id}"] svg`);
      if (!svg) throw new Error(`no svg in ${id}`);
      return svg;
    };
    expect(svgOf('filled').style.backgroundColor).toBe('rgb(229, 241, 228)');
    globalThis.__rfmProbe?.isolateMarks(true);
    const cleared = (document.querySelector('#rfm-isolate-marks')?.textContent ?? '').split('{')[0]?.split(', ').at(-1) ?? '';
    expect(svgOf('filled').matches(cleared)).toBe(false);
    expect(svgOf('plain').matches(cleared)).toBe(true);
    globalThis.__rfmProbe?.isolateMarks(false);
  });

  it('never reads the app\'s statement of an omission as text', () => {
    const block = document.createElement('div');
    block.innerHTML = '<p>Sales<span data-rfm-omission="Images not drawn"> (image)</span></p><p data-rfm-map-note="">Streets not shown</p>';
    document.body.appendChild(block);
    try {
      expect(richText(block).map((l) => l.runs.map((r) => r.text).join(''))).toEqual(['Sales']);
    } finally {
      block.remove();
    }
  });

  it('reads an axis repeated per pane as several axes, and the plot as the panes without the axes', async () => {
    await render(
      <Dashboard id="d" width={600} height={400}>
        <Zone id="z" rect={[0, 0, 600, 400]}>
          {chartCase('nested-headers-columns')}
        </Zone>
        <Zone id="y" rect={[0, 0, 600, 400]}>
          <Chart id="rows" data={firstMonth} rows={[f.region.discrete, f.units.continuous]} columns={[f.fruit.discrete]}>
            <Layer mark="bar" />
          </Chart>
        </Zone>
      </Dashboard>,
    );
    const e = evidence();
    const perPane = e.axes.find((a) => a.zone === 'y')?.axes ?? [];
    expect(perPane.length).toBe(new Set(firstMonth.map((r) => r['region'])).size);
    expect(perPane.every((a) => a.position === 'left' && a.ticks.at(-1) === '0')).toBe(true);
    const tops = perPane.map((a) => a.rect?.y ?? Number.NaN);
    expect(tops).toEqual([...tops].sort((a, b) => a - b));
    expect(new Set(tops).size).toBe(perPane.length);
    // The plot starts right of the left axis, inside the surface.
    const [axis] = e.axes.find((a) => a.zone === 'z')?.axes ?? [];
    const plot = e.plots.find((p) => p.zone === 'z')?.rect;
    expect(axis?.rect && plot && plot.x >= axis.rect.x + axis.rect.width - 1).toBe(true);
    expect(plot && plot.width < 600 && plot.height < 400).toBe(true);
  });

  it('draws the pane and its axes to the zone\'s edge, as Tableau does, with no padding of its own', async () => {
    await render(
      <Dashboard id="d" width={600} height={300}>
        <Zone id="text" rect={[0, 0, 160, 24]}>
          <Chart id="t" data={firstMonth.slice(0, 1)}>
            <Layer mark="text" label={f.units.continuous} />
          </Chart>
        </Zone>
        <Zone id="bars" rect={[200, 0, 400, 300]}>
          <Chart id="b" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]}>
            <Layer mark="bar" />
          </Chart>
        </Zone>
      </Dashboard>,
    );
    const e = evidence();
    expect(e.plots.find((p) => p.zone === 'text')?.rect).toEqual({ x: 0, y: 0, width: 160, height: 24 });
    const plot = e.plots.find((p) => p.zone === 'bars')?.rect;
    const left = e.axes.find((a) => a.zone === 'bars')?.axes.find((a) => a.position === 'left')?.rect;
    // jsdom lays nothing out, so each rectangle is relative to its chart; the column field label takes the top.
    expect([left?.x, plot && plot.x + plot.width]).toEqual([0, 400]);
  });

  it('places the plot where the surface draws the panes, past the axes', async () => {
    await render(
      <Dashboard id="d" width={400} height={300}>
        <Zone id="z" rect={[0, 0, 400, 300]}>
          <Chart id="c" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]}>
            <Layer mark="bar" />
          </Chart>
        </Zone>
      </Dashboard>,
    );
    // The bars' group sits at the sum of its ancestors' translations, the left axis's width among them.
    let at: Element | null = host.querySelector('[data-rfm-zone="z"] svg.marks .mark-rect.role-mark');
    let [x, y] = [0, 0];
    for (; at && !(at instanceof SVGSVGElement); at = at.parentElement) {
      const t = /translate\(([-\d.]+),\s*([-\d.]+)\)/.exec(at.getAttribute('transform') ?? '');
      if (t) [x, y] = [x + Number(t[1]), y + Number(t[2])];
    }
    const plot = evidence().plots.find((p) => p.zone === 'z')?.rect;
    expect(x).toBeGreaterThan(0);
    expect(plot).toMatchObject({ x, y });
  });

  it('reports a value card as a chart: its plot, its title and its tooltips', async () => {
    await render(
      <Dashboard id="d" width={300} height={120}>
        <Zone id="card" rect={[0, 0, 300, 120]}>
          <ValueCard id="v" data={firstMonth.slice(0, 1)} title={[{ runs: [{ text: 'Units' }] }]} label={f.units.continuous} tooltipText={text`Units: ${f.units}`} />
        </Zone>
      </Dashboard>,
    );
    const e = evidence();
    expect(e.plots.map((p) => p.zone)).toEqual(['card']);
    expect(e.texts.find((t) => t.zone === 'card' && t.role === 'worksheetTitle')?.lines[0]?.runs[0]?.text).toBe('Units');
    expect(e.axes.find((a) => a.zone === 'card')?.axes).toEqual([]);
    expect(e.tooltips.find((t) => t.zone === 'card')?.tooltips[0]?.lines[0]?.runs.map((r) => r.text).join('')).toMatch(/^Units: /);
  });

  it('labels column headers under a vertical axis above the plot, unless the header has no title', async () => {
    const read = async (title?: string | null): Promise<ProbeEvidence['axes'][number] | undefined> => {
      await render(
        <Dashboard id="d" width={400} height={300}>
          <Zone id="z" rect={[0, 0, 400, 300]}>
            <Chart id="c" data={byRegion} columns={[f.region.discrete]} rows={[f.units.continuous]}>
              <Layer mark="bar" />
              <Header field={f.region} title={title} />
            </Chart>
          </Zone>
        </Dashboard>,
      );
      return evidence().axes[0];
    };
    const labelled = await read('Area');
    expect(labelled?.fieldLabels).toEqual([{ position: 'top', labels: ['Area'] }]);
    expect(labelled?.headers.map((h) => [h.position, [...h.labels].sort()])).toEqual([['bottom', ['East', 'North', 'South', 'West']]]);
    expect((await read(null))?.fieldLabels).toEqual([]);
  });

  it('draws every distinct tooltip of the drawn marks offscreen and reads it like text', async () => {
    await render(
      <Dashboard id="d" width={400} height={300}>
        <Zone id="z" rect={[0, 0, 400, 300]}>
          <Chart id="tips" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]}>
            <Layer mark="bar" color={scales.fruitColors} tooltipText={text`Fruit: ${bold}${f.fruit}${baseStyle}\nUnits: ${f.units}`} />
          </Chart>
        </Zone>
      </Dashboard>,
    );
    const [tips] = evidence().tooltips;
    expect(tips?.rows).toBe(firstMonth.length);
    expect(tips?.tooltips).toHaveLength(new Set(firstMonth.map((r) => `${String(r['fruit'])}|${String(r['units'])}`)).size);
    const first = tips?.tooltips[0]?.lines.map((l) => l.runs.map((r) => [r.text, r.fontWeight, r.color]));
    expect(first?.[0]?.[1]).toEqual(['apple', 700, '#1f77b4']);
    expect(first?.[1]?.[0]).toEqual(['Units: ', 400, '#333333']);
    // Nothing is left behind.
    expect(document.querySelectorAll('[data-rfm-tooltip]')).toHaveLength(0);
  });

  it("draws a tooltip's tabbed lines as Tableau's page does: one table, the text between tabs in cells with a gutter between", async () => {
    await render(
      <Dashboard id="d" width={400} height={300}>
        <Zone id="z" rect={[0, 0, 400, 300]}>
          <Chart id="tabs" data={firstMonth.slice(0, 1)} columns={[f.region.discrete]} rows={[f.units.continuous]}>
            <Layer mark="bar" tooltipText={text`Heading\nFruit:\t${bold}${f.fruit}${baseStyle}\n\nUnits:\t${f.units}`} />
          </Chart>
        </Zone>
      </Dashboard>,
    );
    const lines = evidence().tooltips[0]?.tooltips[0]?.lines ?? [];
    expect(lines.map((l) => l.runs.map((r) => [r.text, r.cell]))).toEqual([
      [['Heading', null]],
      [
        ['Fruit:', 0],
        [' ', 1],
        [String(firstMonth[0]?.['fruit']), 2],
      ],
      [
        ['Units:', 0],
        [' ', 1],
        [String(firstMonth[0]?.['units']), 2],
      ],
    ]);
    // The tabbed lines and the empty line between them are rows of one table, so their columns align.
    const run = { text: '', bold: false, italic: false, underline: false, fontFamily: null, fontSize: null, color: null };
    const box = document.createElement('div');
    document.body.appendChild(box);
    const root = createRoot(box);
    try {
      act(() => {
        root.render(
          <StyledLines
            lines={[
              { runs: [{ ...run, text: 'A:\t' }, { ...run, text: '1' }] },
              { runs: [] },
              { runs: [{ ...run, text: 'Longer:\t2' }] },
            ]}
          />,
        );
      });
      expect(box.querySelectorAll('table')).toHaveLength(1);
      expect([...box.querySelectorAll('tr')].map((tr) => tr.children.length)).toEqual([3, 1, 3]);
    } finally {
      act(() => root.unmount());
      box.remove();
    }
  });

  it('reports no tooltips for a chart whose marks all lie under something else, as no hover reaches them', async () => {
    await render(
      <Dashboard id="d" width={400} height={300}>
        <Zone id="z" rect={[0, 0, 400, 300]}>
          <Chart id="covered" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]}>
            <Layer mark="bar" tooltipText={text`Units: ${f.units}`} />
          </Chart>
        </Zone>
      </Dashboard>,
    );
    const chart = host.querySelector('[data-rfm-zone="z"]');
    const above = document.createElement('div');
    document.body.appendChild(above);
    const read = (hit: Element): ProbeEvidence['tooltips'][number] | undefined => {
      document.elementFromPoint = () => hit;
      try {
        return evidence().tooltips[0];
      } finally {
        Reflect.deleteProperty(document, 'elementFromPoint');
      }
    };
    expect(read(above)).toEqual({ zone: 'z', chart: 'covered', rows: 0, tooltips: [], empty: 'unreachable' });
    const marks = chart?.querySelector('svg.marks');
    expect(marks).not.toBeNull();
    const reached = read(marks ?? above);
    expect(reached?.rows).toBe(firstMonth.length);
    expect(reached?.empty).toBeUndefined();
    // Each drawn bar is listed with its row's values and the tooltip it shows, and is reachable.
    expect(reached?.marks).toHaveLength(firstMonth.length);
    expect(reached?.marks?.every((m) => m.tooltip !== null && m.reach !== false)).toBe(true);
    expect(reached?.marksComplete).toBe(true);
    // Each bar's centre is stated in the frame of the plot's rectangle, and lies inside it.
    const plot = evidence().plots[0]?.rect;
    expect(plot).toBeDefined();
    for (const m of reached?.marks ?? []) {
      expect(m.x).toBeGreaterThanOrEqual(plot?.x ?? Infinity);
      expect(m.x).toBeLessThanOrEqual((plot?.x ?? 0) + (plot?.width ?? 0));
      expect(m.y).toBeGreaterThanOrEqual(plot?.y ?? Infinity);
      expect(m.y).toBeLessThanOrEqual((plot?.y ?? 0) + (plot?.height ?? 0));
      expect(m.r).toBeUndefined();
    }
    above.remove();
  });

  it('reaches a bar cut by a fixed range at the part its pane shows', async () => {
    const data = [12, 14, 16, 4].map((units, i) => ({ region: `Region ${i}`, units }));
    await render(
      <Dashboard id="d" width={400} height={300}>
        <Zone id="z" rect={[0, 0, 400, 300]}>
          <Chart id="cut" data={data} rows={[f.region.discrete]} columns={[f.units.continuous]}>
            <Axis field={f.units} min={10} max={100} />
            <Layer mark="bar" tooltipText={text`Units: ${f.units}`} />
          </Chart>
        </Zone>
      </Dashboard>,
    );
    const pane = evidence().plots[0]!.rect;
    const marks = host.querySelector('[data-rfm-zone="z"] svg.marks')!;
    // Beside the pane lies another zone: a pointer there is not on the chart.
    document.elementFromPoint = (x: number) => (x >= pane.x && x <= pane.x + pane.width ? marks : document.body);
    try {
      const [tooltips] = evidence().tooltips;
      expect(tooltips?.empty).toBeUndefined();
      expect(tooltips?.tooltips).toHaveLength(4);
      expect(tooltips?.marks?.map((m) => m.reach)).toEqual([true, true, true, false]);
      expect(tooltips?.marks?.map((m) => m.tooltip)).toEqual([0, 1, 2, 3]);
    } finally {
      Reflect.deleteProperty(document, 'elementFromPoint');
    }
  });

  it.each(['on', 'off'] as const)('reports no tooltips for a chart whose marks all lie outside the pane that clips them, beside another zone (stack=%s)', async (stack) => {
    await render(
      <Dashboard id="d" width={400} height={300}>
        <Zone id="z" rect={[0, 0, 400, 300]}>
          <Chart id="outside" data={[4, 6].map((units, i) => ({ region: `Region ${i}`, units }))} rows={[f.region.discrete]} columns={[f.units.continuous]}>
            <Axis field={f.units} min={10} max={100} />
            <Layer mark="bar" stack={stack} tooltipText={text`Units: ${f.units}`} />
          </Chart>
        </Zone>
      </Dashboard>,
    );
    const pane = evidence().plots[0]!.rect;
    const marks = host.querySelector('[data-rfm-zone="z"] svg.marks')!;
    // The chart ends where its pane does, so what lies past the pane is another zone (on a page these
    // centres fall on the chart's own axis). A pixel more for rounding: a point on the edge is on the chart.
    document.elementFromPoint = (x: number) => (x > pane.x - 1 && x < pane.x + pane.width + 1 ? marks : document.body);
    try {
      expect(evidence().tooltips[0]).toEqual({ zone: 'z', chart: 'outside', rows: 0, tooltips: [], empty: 'unreachable' });
    } finally {
      Reflect.deleteProperty(document, 'elementFromPoint');
    }
  });

  it('says why a reachable chart shows no tooltip: no marks, no template, or a template with no text', async () => {
    await render(
      <Dashboard id="d" width={400} height={300}>
        <Zone id="none" rect={[0, 0, 200, 150]}>
          <Chart id="none" data={[]} columns={[f.region.discrete]} rows={[f.units.continuous]}>
            <Layer mark="bar" tooltipText={text`Units: ${f.units}`} />
          </Chart>
        </Zone>
        <Zone id="untemplated" rect={[200, 0, 200, 150]}>
          <Chart id="untemplated" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]}>
            <Layer mark="bar" />
          </Chart>
        </Zone>
        <Zone id="blank" rect={[0, 150, 200, 150]}>
          <Chart id="blank" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]}>
            <Layer mark="bar" tooltipText={text``} />
          </Chart>
        </Zone>
        <Zone id="shown" rect={[200, 150, 200, 150]}>
          <Chart id="shown" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]}>
            <Layer mark="bar" tooltipText={text`Units: ${f.units}`} />
          </Chart>
        </Zone>
      </Dashboard>,
    );
    const empty = Object.fromEntries(evidence().tooltips.map((t) => [t.chart, [t.tooltips.length, t.empty]]));
    expect(empty).toEqual({
      none: [0, 'noMarks'],
      untemplated: [0, 'noTemplate'],
      blank: [0, 'blank'],
      shown: [new Set(firstMonth.map((r) => r['units'])).size, undefined],
    });
  });
});

describe('charts and the document fonts', () => {
  interface Face {
    family: string;
    status: FontFaceLoadStatus;
    load: () => Promise<Face>;
  }
  /** A face that loads, or fails, when the test says so. */
  function lateFace(family: string): { face: Face; arrive: () => void; fail: () => void } {
    let settle: (loaded: boolean) => void = () => {};
    const done = new Promise<boolean>((resolve) => (settle = resolve));
    const face: Face = {
      family,
      status: 'unloaded',
      load: () => {
        face.status = 'loading';
        return done.then((loaded) => {
          face.status = loaded ? 'loaded' : 'error';
          if (!loaded) throw new Error(`${family} failed`);
          return face;
        });
      },
    };
    return { face, arrive: () => settle(true), fail: () => settle(false) };
  }
  const declare = (...faces: Face[]): void => {
    Object.defineProperty(document, 'fonts', { configurable: true, value: { forEach: (f: (face: Face) => void) => faces.forEach((face) => f(face)) } });
  };
  afterEach(() => {
    Reflect.deleteProperty(document, 'fonts');
    vi.useRealTimers();
  });
  const bars = (): ReactElement => (
    <Chart id="c" data={firstMonth} columns={[f.region.discrete]} rows={[f.units.continuous]}>
      <Layer mark="bar" />
    </Chart>
  );
  const drawn = (): ProbeChart | undefined => snap().charts.find((c) => c.id === 'c');

  it('is laid out only once the declared faces have loaded', async () => {
    const book = lateFace('Public Sans');
    declare(book.face);
    await act(async () => {
      root.render(bars());
      await new Promise((resolve) => setTimeout(resolve, 50));
    });
    expect(drawn()?.status).toBe('pending');
    expect(host.querySelector('svg')).toBeNull();
    book.arrive();
    await vi.waitFor(() => expect(drawn()?.status).toBe('rendered'));
    expect(drawn()?.warnings).toEqual([]);
  });

  it('is laid out with the fallback after the wait, and again, without the warning, when the face arrives', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const book = lateFace('"Public Sans"');
    declare(book.face);
    await act(async () => {
      root.render(bars());
      await Promise.resolve();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(FONT_WAIT_MS);
    });
    await vi.waitFor(() => expect(drawn()?.status).toBe('rendered'));
    expect(drawn()?.warnings).toEqual([fontWarning(['Public Sans'])]);
    book.arrive();
    await vi.waitFor(() => expect(drawn()?.warnings).toEqual([]));
    expect(drawn()?.status).toBe('rendered');
    expect(snap().charts.filter((c) => c.id === 'c')).toHaveLength(1);
    expect(host.querySelectorAll('svg.marks')).toHaveLength(1);
  });

  it('keeps the fallback layout and its warning when a face never loads', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const book = lateFace('Public Sans');
    declare(book.face);
    await act(async () => {
      root.render(bars());
      await Promise.resolve();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(FONT_WAIT_MS);
    });
    await vi.waitFor(() => expect(drawn()?.status).toBe('rendered'));
    book.fail();
    await act(() => vi.advanceTimersByTimeAsync(0));
    expect(drawn()?.warnings).toEqual([fontWarning(['Public Sans'])]);
    expect(host.querySelectorAll('svg.marks')).toHaveLength(1);
  });
});

describe('probe order', () => {
  it('lists components in document order, not in the order they mounted', async () => {
    function Late(): ReactElement | null {
      const [ready, setReady] = useState(false);
      useEffect(() => setReady(true), []);
      return ready ? <TextBlock id="first" paragraphs={[{ runs: [{ text: 'a' }] }]} /> : null;
    }
    const s = await render(
      <>
        <Late />
        <TextBlock id="second" paragraphs={[{ runs: [{ text: 'b' }] }]} />
      </>,
    );
    expect(s.components.map((c) => c.id)).toEqual(['first', 'second']);
  });
});

describe('descriptionKey', () => {
  it('changes when the folded measures of Measure Values change, and only then', () => {
    const describe = (a: ReturnType<typeof measureValues>): string =>
      descriptionKey(
        describeChart({
          id: 'mv',
          columns: [f.region.discrete],
          rows: [a.values.continuous],
          children: <Layer mark="bar" color={a.names.discrete} />,
        }),
      );
    expect(describe(measureValues(f.units, f.target))).toBe(describe(measureValues(f.units, f.target)));
    expect(describe(measureValues(f.units, f.target))).not.toBe(describe(measureValues(f.units, f.cost)));
  });

  it('updates folded mark text when only one measure format changes', async () => {
    const data = [{ amount: 12.5, target: 42 }];
    const chart = (format: typeof formats.number) => {
      const inherited = Object.create(format) as typeof format;
      const measures = measureValues(field('amount', 'number', { format: inherited }), field('target', 'number', { format: formats.integer }));
      return (
        <Chart id="folded-format" data={data} columns={[measures.names.discrete]} width={300} height={200}>
          <Layer mark="text" label={measures.values.continuous} />
        </Chart>
      );
    };
    const labels = () => Array.from(host.querySelectorAll('g.role-mark text'), (node) => node.textContent);
    await renderChart(chart(formats.integer));
    expect(labels()).toEqual(['13', '42']);
    await renderChart(chart(formats.number));
    expect(labels()).toEqual(['12.5', '42']);
  });

  it('re-renders a chart when its description changes', async () => {
    function Switch(): ReactElement {
      const [measure, setMeasure] = useState<Field<string, 'number'>>(f.units);
      return (
        <div>
          <button type="button" onClick={() => setMeasure(f.revenue)}>
            swap
          </button>
          <Chart id="swap" data={byRegion} rows={[f.region.discrete]} columns={[measure.continuous]} width={300} height={200}>
            <Layer mark="bar" />
            <Axis field={measure} title={measure.title} />
            <Header field={f.region} />
          </Chart>
        </div>
      );
    }
    let chart = await renderChart(<Switch />);
    expect(chart.grammar?.columns[0]?.field).toBe('units');
    act(() => host.querySelector('button')?.click());
    await vi.waitFor(() => {
      chart = snap().charts[0] as ProbeChart;
      expect(chart.status).toBe('rendered');
      expect(chart.grammar?.columns[0]?.field).toBe('revenue');
    });
    expect(chart.axes.some((a) => a.title === 'Revenue')).toBe(true);
  });
});

describe('the lines a chart gives to what it leaves out', () => {
  const tile = { mark: 'tile', size: f.units.continuous, label: f.fruit.discrete } as const;
  const tiles = (units: readonly unknown[], props: Partial<ChartProps> = {}, layer = <Layer {...tile} />): ReactElement => (
    <Chart id="tiles" data={units.map((value, i) => ({ fruit: `Fruit ${i}`, units: value }))} width={300} height={300} {...props}>
      {layer}
    </Chart>
  );
  const notes = (): HTMLElement[] => [...host.querySelectorAll<HTMLElement>('[data-rfm-omission]')];
  const texts = (): (string | null)[] => notes().map((note) => note.textContent);
  const drawn = (): string | null | undefined => host.querySelector('svg')?.getAttribute('height');
  const described = (): (string | undefined)[] =>
    (host.querySelector('[aria-describedby]')?.getAttribute('aria-describedby') ?? '').split(' ').map((id) => document.getElementById(id)?.closest<HTMLElement>('[data-rfm-omission]')?.dataset['rfmOmission']);

  it('counts what the warning counts, on a line of its own below the tiles', async () => {
    const chart = await renderChart(tiles([4, 0, null, -2, 3]));
    const statement = '3 rows have no tile: a tile needs a value above zero';
    expect(texts()).toEqual([statement]);
    expect(notes()[0]?.dataset['rfmOmission']).toBe(statement);
    expect(chart.warnings).toContain('layer 0 (tile): 3 rows have no positive finite size and no tile');
    expect(notes()[0]?.style.bottom).toBe('0px');
    expect(notes()[0]?.style.lineHeight).toBe('16px');
    expect(drawn()).toBe('284');
    expect(described()).toEqual([statement, undefined]);
  });

  it('says one row in the singular and takes the line back when every row has a tile', async () => {
    await renderChart(tiles([4, 0]));
    expect(texts()).toEqual(['1 row has no tile: a tile needs a value above zero']);
    await renderChart(tiles([4, 1]));
    await vi.waitFor(() => expect(drawn()).toBe('300'));
    expect(texts()).toEqual([]);
    expect(described()).toEqual([undefined]);
  });

  it('counts every row when none has a tile', async () => {
    const chart = await renderChart(tiles([0, -1]));
    expect(chart.status).toBe('rendered');
    expect(texts()).toEqual(['2 rows have no tile: a tile needs a value above zero']);
  });

  it('counts only the rows of the layer in a query of several grains', async () => {
    const grain = field('grain', 'number', { role: 'dimension' });
    await renderChart(tiles([], {
      grain,
      data: [{ fruit: 'Fig', units: 0, grain: 1 }, { fruit: 'Pear', units: 5, grain: 1 }, { fruit: null, units: null, grain: 0 }],
    }, <Layer {...tile} grain={1} />));
    expect(texts()).toEqual(['1 row has no tile: a tile needs a value above zero']);
  });

  it('is on no other chart and on no failed one', async () => {
    await renderChart(tiles([4, 0], { columns: [f.units.continuous] }, <Layer mark="bar" size={f.units.continuous} />));
    expect(texts()).toEqual([]);
    expect(drawn()).toBe('300');
    await renderChart(tiles([4, 0], { rows: [f.fruit.discrete] }));
    await vi.waitFor(() => expect(host.querySelector('[data-rfm-error]')).not.toBeNull());
    expect(texts()).toEqual([]);
    expect(described()).toEqual([undefined]);
  });

  it('stands below the statement of the mark budget and counts among the rows drawn', async () => {
    await renderChart(tiles([1, ...Array<number>(MARK_BUDGET).fill(0)]));
    expect(texts()).toEqual(['Draws the first 10,000 of 10,001 rows', '9,999 rows have no tile: a tile needs a value above zero']);
    expect(notes().map((note) => note.style.bottom)).toEqual(['20px', '0px']);
  }, 300_000);

  it('counts text and sizes that are not finite, as the warning does', async () => {
    const chart = await renderChart(tiles([4, '4', Infinity, NaN, undefined]));
    expect(texts()).toEqual(['4 rows have no tile: a tile needs a value above zero']);
    expect(chart.warnings).toContain('layer 0 (tile): 4 rows have no positive finite size and no tile');
  });

  it('stays one line in the room left, cut where the chart is narrow or lower than the line', async () => {
    await renderChart(tiles([4, 0]));
    const { maxHeight, padding, whiteSpace, overflow, textOverflow } = notes()[0]?.style ?? {};
    expect({ maxHeight, padding, whiteSpace, overflow, textOverflow })
      .toEqual({ maxHeight: '100%', padding: '0px 4px', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis' });
  });

  it('leaves the statement of the mark budget where it was when every row has a tile', async () => {
    await renderChart(tiles(Array<number>(MARK_BUDGET + 1).fill(1)));
    expect(texts()).toEqual(['Draws the first 10,000 of 10,001 rows']);
    expect(notes()[0]?.style.bottom).toBe('4px');
    await renderChart(tiles(Array<number>(MARK_BUDGET + 1).fill(1), { rows: [f.fruit.discrete] }));
    await vi.waitFor(() => expect(host.querySelector('[data-rfm-error]')).not.toBeNull());
    expect(texts()).toEqual([]);
  }, 300_000);

  it('takes its room under a title too', async () => {
    const box = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 300, 25));
    try {
      await renderChart(tiles([4, 0], { title: [{ runs: [{ text: 'Fruit' }] }] }));
      await vi.waitFor(() => expect(drawn()).toBe('259'));
      await renderChart(tiles([4, 0], { title: [{ runs: [{ text: 'Fruit' }] }], height: 34 }));
      await vi.waitFor(() => expect(drawn()).toBe('1'));
    } finally {
      box.mockRestore();
    }
  });

  it('counts again when only the size field changes', async () => {
    const data = [{ fruit: 'Fig', units: 5, revenue: 0 }, { fruit: 'Pear', units: 4, revenue: 3 }];
    await renderChart(tiles([], { data }));
    expect(texts()).toEqual([]);
    await renderChart(tiles([], { data }, <Layer {...tile} size={f.revenue.continuous} />));
    expect(texts()).toEqual(['1 row has no tile: a tile needs a value above zero']);
  });

  it('describes each chart of a page by its own line', async () => {
    await render(<>{tiles([4, 0])}{tiles([4, 0, 0], { id: 'more' })}</>);
    const own = [...host.querySelectorAll('[aria-describedby]')].map((chart) => document.getElementById(chart.getAttribute('aria-describedby')?.split(' ')[0] ?? '')?.textContent);
    expect(own).toEqual(['1 row has no tile: a tile needs a value above zero', '2 rows have no tile: a tile needs a value above zero']);
  });

  const left = 'A line is missing';

  const untiled = '1 row has no tile: a tile needs a value above zero';
  const stated = (): (string | undefined)[] => notes().map((note) => note.dataset['rfmOmission']);
  const mark = (): HTMLButtonElement | null => host.querySelector('[data-rfm-omission] > button');
  const words = (): HTMLElement | null => host.querySelector('[data-rfm-omission] > [role="tooltip"]');

  it('marks what the app leaves out at the top right of the plot, which keeps its height', async () => {
    await renderChart(tiles([4, 3], { omission: left }));
    expect([stated(), described(), drawn()]).toEqual([[left], [left, undefined], '300']);
    const { position, top, right, width, height } = notes()[0]?.style ?? {};
    expect({ position, top, right, width, height }).toEqual({ position: 'absolute', top: '0px', right: '0px', width: '16px', height: '16px' });
    // The line below the tiles keeps its room.
    await renderChart(tiles([4, 0], { omission: left }));
    await vi.waitFor(() => expect(drawn()).toBe('284'));
    expect([stated(), described()]).toEqual([[left, untiled], [left, untiled, undefined]]);
  });

  it('has the words without the mark where the plot is lower or narrower than the mark', async () => {
    await renderChart(tiles([4, 3], { omission: left, height: 16 }));
    expect([mark() !== null, drawn()]).toEqual([true, '16']);
    await renderChart(tiles([4, 3], { omission: left, width: 16 }));
    expect(mark()).not.toBeNull();
    for (const size of [{ height: 15 }, { width: 15 }]) {
      await renderChart(tiles([4, 3], { omission: left, ...size }));
      expect([mark(), texts(), described(), notes()[0]?.style.width]).toEqual([null, [left], [left, undefined], '1px']);
    }
    // The line below the tiles takes its 16 px first.
    await renderChart(tiles([4, 0], { omission: left, height: 31 }));
    await vi.waitFor(() => expect(drawn()).toBe('15'));
    expect([mark(), stated()]).toEqual([null, [left, untiled]]);
  });

  it('puts the mark under the title, and none on a failed chart', async () => {
    const box = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 300, 25));
    try {
      await renderChart(tiles([4, 3], { omission: left, title: [{ runs: [{ text: 'Fruit' }] }] }));
      await vi.waitFor(() => expect(drawn()).toBe('275'));
      expect(notes()[0]?.style.top).toBe('25px');
      // The title takes its height first.
      await renderChart(tiles([4, 3], { omission: left, title: [{ runs: [{ text: 'Fruit' }] }], height: 40 }));
      await vi.waitFor(() => expect([drawn(), mark()]).toEqual(['15', null]));
    } finally {
      box.mockRestore();
    }
    await renderChart(tiles([4, 3], { omission: left, rows: [f.fruit.discrete] }));
    await vi.waitFor(() => expect(host.querySelector('[data-rfm-error]')).not.toBeNull());
    expect([mark(), stated(), described()]).toEqual([null, [], [undefined]]);
  });

  it('is named by the words, and shows them under the pointer and with the focus', async () => {
    await renderChart(tiles([4, 3], { omission: left }));
    expect([mark()?.getAttribute('aria-label'), mark()?.textContent, mark()?.tabIndex, words()]).toEqual([left, 'i', 0, null]);
    const point = (type: string): void => act(() => { mark()?.dispatchEvent(new MouseEvent(type, { bubbles: true })); });
    point('mouseover');
    expect(words()?.textContent).toBe(left);
    // Below the mark, right edges level, no wider than the chart and on as many lines as that takes; the pointer can rest on them.
    const { position, top, left: boxLeft, right, maxWidth, whiteSpace, pointerEvents } = words()?.style ?? {};
    expect([position, top, boxLeft, right, maxWidth, whiteSpace, pointerEvents]).toEqual(['absolute', '100%', 'auto', '0px', '300px', 'normal', 'auto']);
    expect(words()?.id).not.toBe(mark()?.id);
    point('mouseout');
    expect(words()).toBeNull();
    act(() => mark()?.focus());
    expect(words()?.textContent).toBe(left);
    point('mouseover');
    point('mouseout');
    expect(words()?.textContent).toBe(left);
    act(() => mark()?.blur());
    expect(words()).toBeNull();
    act(() => mark()?.click());
    expect([words()?.textContent, document.activeElement]).toEqual([left, mark()]);
    // The focus stays on the mark after Escape: a click opens the words again.
    act(() => { mark()?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })); });
    expect(words()).toBeNull();
    act(() => mark()?.click());
    expect(words()?.textContent).toBe(left);
  });

  it('keeps its keys from the chart, and gives it Escape once the words are closed', async () => {
    const onSelect = vi.fn();
    await renderChart(tiles([4, 3], {
      omission: left, columns: [f.fruit.discrete], rows: [f.units.continuous], selected: [{ fruit: 'Fruit 0' }], onSelect,
    }, <Layer mark="bar" />));
    const press = (key: string): void => act(() => { mark()?.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true })); });
    act(() => mark()?.focus());
    for (const key of ['ArrowRight', 'Home', 'End', 'Enter', ' ']) press(key);
    expect(host.querySelector('[data-rfm-chart] > [aria-live]')?.textContent).toBe('');
    press('Escape');
    expect([words(), onSelect.mock.calls]).toEqual([null, []]);
    press('Escape');
    expect(onSelect).toHaveBeenCalledTimes(1);
    act(() => mark()?.click());
    expect(words()?.textContent).toBe(left);
    act(() => { host.querySelector('[data-rfm-chart]')?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true })); });
    expect(host.querySelector('[data-rfm-chart] > [aria-live]')?.textContent).toContain('Fruit 0');
  });

  it('comes back with its words closed after the plot had no room for it', async () => {
    await renderChart(tiles([4, 3], { omission: left }));
    act(() => mark()?.focus());
    expect(words()?.textContent).toBe(left);
    await renderChart(tiles([4, 3], { omission: left, height: 15 }));
    expect(mark()).toBeNull();
    await renderChart(tiles([4, 3], { omission: left }));
    expect([mark() !== null, words()]).toEqual([true, null]);
  });

  it('draws one pixel, not the default height, where the line leaves no room', async () => {
    await renderChart(tiles([4, 0], { height: 12 }));
    expect(drawn()).toBe('1');
  });

  it.each([
    ['folded by the chart', measureValues(field('a', 'number', { title: 'A' }), field('b', 'number', { title: 'B' })), (b: number) => [{ a: 5, b }, { a: b, b }]],
    [
      'listed by the query',
      unpivotedMeasures(field('name', 'string'), field('value', 'number'), [{ key: 'a', title: 'A' }, { key: 'b', title: 'B' }]),
      (b: number) => [{ name: 'a', value: 5 }, { name: 'b', value: b }, { name: 'a', value: b }, { name: 'b', value: b }],
    ],
  ] as const)('counts the members of Measure Values %s', async (_how, mv, data) => {
    const layer = <Layer mark="tile" size={mv.values.continuous} label={mv.names.discrete} />;
    await renderChart(tiles([], { data: data(3) }, layer));
    expect(texts()).toEqual([]);
    const chart = await renderChart(tiles([], { data: data(0) }, layer));
    expect(texts()).toEqual(['3 rows have no tile: a tile needs a value above zero']);
    expect(chart.warnings).toContain('layer 0 (tile): 3 rows have no positive finite size and no tile');
  });
});
