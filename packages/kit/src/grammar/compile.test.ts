import { createElement } from 'react';
import * as vega from 'vega';
import { describe, expect, it, vi } from 'vitest';
import { byMonthRegion, byRegion, chartCases, f, firstMonth, orchard, scales, t, tasks } from '../../bench/gallery-cases.js';
import { combine, dualAxis, field, measureNames, measureValues, unpivotedMeasures, MEASURE_NAMES, MEASURE_VALUES } from '../fields.js';
import { PT_TO_PX } from '../fonts.js';
import { aliasFormat, automaticTickCount, automaticTickStep, formats } from '../format.js';
import { KEEPER_MARK, ORDER_CAP } from '../probe.js';
import { createChartView, type ChartView, type Row } from '../render.js';
import { shownBox, surfaceOrigin } from '../surface.js';
import { Layer, compileToFit, describeChart, describeChartWithKeptMeasureNames, type ChartProps } from './Chart.js';
import { DATASET, DEFAULT_MARK_COLOR, DIM_FACTOR, PLACEHOLDER_FIELD, ROW_FIELD, SELECTED_SIGNAL, compileGrammar, type CompiledGrammar } from './compile.js';
import { average, inputReference, maximum, median, minimum, sum } from './reference.js';
import { colorAt, colorScale, DEFAULT_NULL_COLOR, resolveScale, shapeScale, sizeScale, TABLEAU_10 } from './scales.js';
import { baseStyle, renderLines, renderTemplate, text, textStyle, viewValue, type Template } from './template.js';
import { drawAllTooltips, focusTooltip } from './tooltip.js';
import { totalRows, type ChartTotal } from './totals.js';
import { rowHeaders, type RowWindow } from './window.js';
import type { AxisDescription, ChartDescription, HeaderDescription, LayerDescription, MarkType } from './types.js';

type J = Record<string, unknown>;

const SIZE = { width: 400, height: 300 };

function compile(desc: Omit<ChartDescription, 'id'>, rows: readonly Row[] = byRegion): CompiledGrammar {
  return compileGrammar({ id: 'test', ...desc }, rows, SIZE);
}

function caseDesc(name: string): { desc: ChartDescription; data: readonly Row[] } {
  const c = chartCases.find((x) => x.name === name);
  if (!c) throw new Error(`no gallery case ${name}`);
  const props = c.element.props as ChartProps;
  return { desc: describeChart(props), data: props.data };
}

function compileCase(name: string): CompiledGrammar {
  const { desc, data } = caseDesc(name);
  return compileGrammar(desc, data, SIZE);
}

const spec = (c: CompiledGrammar): J => c.spec as unknown as J;
const rowsOf = (c: CompiledGrammar): readonly J[] => c.data[DATASET];

/** Every unit spec (an object with a `mark`), depth first, through layer, concat and facet. */
function unitsOf(node: unknown): J[] {
  const out: J[] = [];
  const walk = (n: unknown): void => {
    if (Array.isArray(n)) {
      n.forEach(walk);
      return;
    }
    if (n === null || typeof n !== 'object') return;
    const o = n as J;
    if ('mark' in o) out.push(o);
    for (const k of ['layer', 'vconcat', 'hconcat', 'concat', 'spec']) if (k in o) walk(o[k]);
  };
  walk(node);
  return out;
}

const markOf = (u: J): string => (typeof u['mark'] === 'string' ? u['mark'] : String((u['mark'] as J)['type']));
const markProps = (u: J): J => u['mark'] as J;
const enc = (u: J, channel: string): J => {
  const e = (u['encoding'] as J)[channel];
  if (e === undefined) throw new Error(`no ${channel} encoding in ${JSON.stringify(u['encoding'])}`);
  return e as J;
};
/** The first unit drawing the layer's marks (not a label, reference or helper unit). */
const firstMarkUnit = (c: CompiledGrammar, type?: string): J => {
  const u = unitsOf(c.spec).find((x) => /^rfm_layer_\d+_\d+$/.test(String(x['name'])) && (type === undefined || markOf(x) === type));
  if (!u) throw new Error(`no ${type ?? ''} unit`);
  return u;
};

const regionByUnits = { rows: [f.region.discrete], columns: [f.units.continuous] };

describe('tile mark', () => {
  const tile = { mark: 'tile', size: f.units.continuous, label: f.fruit.discrete, tooltip: [f.fruit.discrete, f.units.continuous] } as const;

  it('draws rects with four quantitative edges, no axes, and the origin at the top left', () => {
    const unit = firstMarkUnit(compile({ layers: [tile] }, [{ units: 1, fruit: 'apple' }]), 'rect');
    for (const ch of ['x', 'y']) {
      expect(enc(unit, ch)).toEqual({
        field: `__rfm_tile_${ch}_0`, type: 'quantitative', scale: { domain: [0, 1], reverse: ch === 'y' }, axis: null,
      });
      expect(enc(unit, `${ch}2`)).toEqual({ field: `__rfm_tile_${ch}2_0` });
    }
    expect((unit['encoding'] as J)['size']).toBeUndefined();
  });

  it('warns that zero and negative rows have no tile', () => {
    const c = compile({ layers: [tile] }, [{ units: 4 }, { units: 0 }, { units: -1 }]);
    expect(c.warnings).toEqual(['layer 0 (tile): 2 rows have no positive finite size and no tile']);
    expect(rowsOf(c).map((row) => row['__rfm_tile_x2_0'])).toEqual([1, null, null]);
  });

  it('counts missing and non-finite sizes as undrawn', () => {
    const c = compile({ layers: [tile] }, [{ units: 4 }, {}, { units: null }, { units: NaN }, { units: Infinity }, { units: '4' }]);
    expect(c.warnings).toEqual(['layer 0 (tile): 5 rows have no positive finite size and no tile']);
    expect(rowsOf(c).map((row) => row['__rfm_tile_x2_0'])).toEqual([1, null, null, null, null, null]);
  });

  it('draws the large label but leaves the small tiles unlabelled, with tooltips', async () => {
    const c = compile({ layers: [tile] }, [
      { fruit: 'Large', units: 10000 }, { fruit: 'Tiny apple', units: 1 }, { fruit: 'Tiny pear', units: 2 },
    ]);
    const unit = firstMarkUnit(c, 'rect');
    const tooltip = enc(unit, 'tooltip')['field'] as string;
    expect(rowsOf(c)[1]?.[tooltip]).toBe('Fruit:\tTiny apple\nUnits:\t1');
    expect(rowsOf(c)[2]?.[tooltip]).toBe('Fruit:\tTiny pear\nUnits:\t2');
    const { view } = await createChartView({ spec: c.spec, data: c.data });
    try {
      const svg = new DOMParser().parseFromString(await view.toSVG(), 'image/svg+xml');
      expect(Array.from(svg.querySelectorAll('text'), (label) => label.textContent)).toEqual(['Large']);
    } finally {
      view.finalize();
    }
  });

  it('cuts a label of two fields at its tile and leaves a low tile unlabelled', async () => {
    const c = compile({ layers: [{ ...tile, label: [f.fruit.discrete, f.units.continuous] }] }, [
      { fruit: 'Large', units: 50 }, { fruit: 'A name longer than the tile it is written in, by far', units: 48 }, { fruit: 'Low', units: 2 },
    ]);
    const { view } = await createChartView({ spec: c.spec, data: c.data });
    try {
      const svg = new DOMParser().parseFromString(await view.toSVG(), 'image/svg+xml');
      expect(Array.from(svg.querySelectorAll('text'), (label) => label.textContent)).toEqual(['Large\n50', expect.stringMatching(/^A name.*…$/)]);
    } finally {
      view.finalize();
    }
  });

  it('shares the pane between the rows of its own grain, and names its size field', () => {
    const c = compile({ grain: field('level', 'number'), layers: [{ ...tile, grain: 1 }] }, [{ units: 3, level: 1 }, { units: 1, level: 1 }, { units: 4, level: 2 }]);
    expect(rowsOf(c).map((row) => row['__rfm_tile_x2_0'])).toEqual([0.75, 1, null]);
    expect(c.warnings).toEqual([]);
    expect(c.structure.layers[0]?.encodings).toContainEqual({ channel: 'size', field: 'units', kind: 'continuous' });
  });

  const refused: ReadonlyArray<readonly [string, Omit<ChartDescription, 'id'>]> = [
    ['no size field', { layers: [{ mark: 'tile' }] }],
    ['a fixed size', { layers: [{ ...tile, size: 1 }] }],
    ['a discrete size', { layers: [{ ...tile, size: f.fruit.discrete }] }],
    ['a size scale', { layers: [{ ...tile, size: sizeScale.continuous(f.units.continuous, { range: [1, 8] }) }] }],
    ['a field on rows', { rows: [f.fruit.discrete], layers: [tile] }],
    ['a field on columns', { columns: [f.units.continuous], layers: [tile] }],
    ['a second layer', { layers: [tile, { mark: 'text', label: f.fruit.discrete }] }],
    ['a label template', { layers: [{ ...tile, labelText: text`${f.fruit} ${f.units}` }] }],
    ['a template as its label', { layers: [{ ...tile, label: text`${f.fruit}` }] }],
  ];
  it.each(refused)('refuses %s', (_case, desc) => {
    expect(() => compile(desc)).toThrow('tiles need a continuous size field, no other layer and nothing on rows or columns, and take no label template');
  });
});

describe('Tableau 10', () => {
  it('is the palette as Tableau writes its colors into workbooks', () => {
    expect(TABLEAU_10.join(' ')).toBe('#4e79a7 #f28e2b #e15759 #76b7b2 #59a14f #edc948 #b07aa1 #ff9da7 #9c755f #bab0ac');
  });
});

describe('Measure Names scale mask', () => {
  const members = ['Zulu', 'Amber', 'Central', 'Birch', 'Five'];
  const mv = unpivotedMeasures(field('measureNames', 'string'), field('measureValues', 'number'), [
    { key: 'z', title: 'Zulu' },
    { key: 'a', title: 'Amber' },
    { key: 'c', title: 'Central' },
    { key: 'b', title: 'Birch' },
    { key: 'f', title: 'Five' },
  ]);
  const data = (ids: readonly string[]): Row[] => ids.map((measureNames, i) => ({ region: 'north', measureNames, measureValues: i + 1 }));
  const desc: ChartDescription = {
    id: 'measure-names',
    columns: [field('region', 'string').discrete],
    rows: [mv.values.continuous],
    layers: [{ mark: 'circle', color: colorScale.categorical(mv.names.discrete, { members }) }],
  };
  const scale = (c: CompiledGrammar, channel = 'color'): unknown => enc(firstMarkUnit(c), channel)['scale'];
  const selected = (keptMeasureNames: readonly string[], rows: readonly Row[]): CompiledGrammar =>
    compileGrammar({ ...desc, keptMeasureNames }, rows, SIZE);

  it('keeps domain order and slots 0 and 2, then keeps slot 2 when the first member is unticked', () => {
    expect(scale(selected(['Central', 'Zulu'], data(['c', 'z'])))).toMatchObject({
      domain: ['Zulu', 'Central'], range: [TABLEAU_10[0], TABLEAU_10[2]],
    });
    expect(scale(selected(['Central'], data(['c'])))).toMatchObject({ domain: ['Central'], range: [TABLEAU_10[2]] });
  });

  it('keeps a ticked member outside the window or with no non-null rows', () => {
    const windowRows = data(['z']);
    const fullRows = [...windowRows, { region: 'south', measureNames: 'c', measureValues: null }];
    const c = compileGrammar({ ...desc, keptMeasureNames: ['Zulu', 'Central'] }, windowRows, { ...SIZE, orderRows: fullRows });
    expect(scale(c)).toMatchObject({ domain: ['Zulu', 'Central'], range: [TABLEAU_10[0], TABLEAU_10[2]] });
    expect(scale(selected(['Zulu', 'Central'], fullRows))).toEqual(scale(c));
  });

  it('still draws only the headers present in the rows, in the shelf order', () => {
    const c = compileGrammar({ ...desc, rows: [mv.names.discrete, mv.values.continuous], keptMeasureNames: ['Central', 'Zulu'] }, data(['c', 'z']), SIZE);
    expect(c.structure.headers.rows[0]?.members.map((m) => m.label)).toEqual(['Zulu', 'Central']);
  });

  it('keeps an unlisted data member last when no control masks the scale', () => {
    const color = colorScale.categorical(mv.names.discrete, { members: members.slice(0, 3) });
    const c = compileGrammar({ ...desc, layers: [{ mark: 'circle', color }] }, data(['b', 'c', 'z']), SIZE);
    expect(scale(c)).toMatchObject({ domain: ['Zulu', 'Amber', 'Central', 'Birch'] });
  });

  it('does not mask ordinary discrete fields', () => {
    const region = field('region', 'string');
    const c = compileGrammar({
      ...desc,
      keptMeasureNames: [],
      layers: [{ mark: 'circle', color: colorScale.categorical(region.discrete, { members: ['north', 'south'] }) }],
    }, data(['z']), SIZE);
    expect(scale(c)).toMatchObject({ domain: ['north', 'south'] });
  });

  it('allocates explicit assignments and discrete ramps before masking', () => {
    const order = members.slice(0, 3);
    const c = (keptMeasureNames?: readonly string[]): CompiledGrammar => compileGrammar({
      ...desc,
      keptMeasureNames,
      layers: [{
        mark: 'shape',
        color: colorScale.categorical(mv.names.discrete, { members: order, assign: { Zulu: '#123456' } }),
        size: sizeScale.discrete(mv.names.discrete, { members: order, sizes: [16, 25, 36] }),
        shape: shapeScale.categorical(mv.names.discrete, { members: order, assign: { Zulu: 'cross' } }),
      }],
    }, data(['c', 'a', 'z']), SIZE);
    expect(scale(c())).toMatchObject({ domain: order, range: ['#123456', TABLEAU_10[0], TABLEAU_10[1]] });
    const noAmber = c(['Central', 'Zulu']);
    expect(scale(noAmber)).toMatchObject({ domain: ['Zulu', 'Central'], range: ['#123456', TABLEAU_10[1]] });
    expect(scale(noAmber, 'shape')).toMatchObject({ domain: ['Zulu', 'Central'], range: ['cross', 'square'] });
    expect(scale(noAmber, 'size')).toMatchObject({ domain: ['Zulu', 'Central'], range: [16, 36] });
    expect(scale(c(['Amber', 'Zulu']))).toMatchObject({ domain: ['Zulu', 'Amber'], range: ['#123456', TABLEAU_10[0]] });
  });

  it('preserves the unwired assigned drawing, and masks only when the list is supplied', () => {
    const order = members.slice(0, 3);
    const saved = unpivotedMeasures(field('measureNames', 'string'), field('measureValues', 'number'), order.map((title) => ({ key: title[0]!.toLowerCase(), title })));
    const assigned: ChartDescription = {
      ...desc,
      id: 'measure-names-unwired',
      rows: [saved.values.continuous],
      layers: [{ mark: 'circle', color: colorScale.categorical(saved.names.discrete, { members: order, assign: { Zulu: '#123456' } }) }],
    };
    const rows = data(['c', 'a', 'z']);
    const full = compileGrammar(assigned, rows, SIZE);
    expect(scale(full)).toMatchObject({ domain: ['Zulu', 'Amber', 'Central'], range: ['#123456', TABLEAU_10[0], TABLEAU_10[1]] });
    expect(full.spec).toEqual(compileGrammar({ ...assigned, keptMeasureNames: undefined }, rows, SIZE).spec);
    const empty = { ...assigned, layers: [{ mark: 'circle' as const, color: colorScale.categorical(saved.names.discrete, { members: order.slice(0, 2), assign: { Zulu: '#123456' } }) }] };
    expect(scale(compileGrammar(empty, [], SIZE))).toMatchObject({ domain: ['Zulu', 'Amber'], range: ['#123456', TABLEAU_10[0]] });
    expect(scale(compileGrammar({ ...empty, keptMeasureNames: ['Amber'] }, [], SIZE))).toMatchObject({ domain: ['Amber'], range: [TABLEAU_10[0]] });
    expect(scale(compileGrammar({ ...empty, keptMeasureNames: [] }, data(['z']), SIZE))).toMatchObject({ domain: [], range: [] });
  });

  it('carries the kept list in the scrolling descriptor without changing the public helpers', () => {
    const color = colorScale.categorical(mv.names.discrete, { members: ['Zulu', 'Amber'], assign: { Zulu: '#123456' } });
    const chart: ChartProps = {
      id: 'measure-names-scrolling',
      data: data(['z']),
      rows: desc.rows,
      columns: desc.columns,
      keptMeasureNames: ['Amber'],
      children: createElement(Layer, { mark: 'circle', color }),
    };
    const unmasked = { domain: ['Zulu', 'Amber'], range: ['#123456', TABLEAU_10[0]] };
    expect(resolveScale(color, chart.data)).toMatchObject({ kind: 'discrete', vegaLite: unmasked });
    expect(scale(compileGrammar(describeChart(chart), chart.data, SIZE))).toMatchObject(unmasked);

    const scrolling = describeChartWithKeptMeasureNames(chart, chart.keptMeasureNames);
    expect(scale(compileGrammar(scrolling, chart.data, SIZE))).toMatchObject({ domain: ['Amber'], range: [TABLEAU_10[0]] });
  });
});

describe('fields: discrete and continuous per use', () => {
  it('maps a discrete string to a nominal header axis and a continuous number to a quantitative axis', () => {
    const u = firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'bar' }] }));
    expect(enc(u, 'y')).toMatchObject({ field: 'region', type: 'nominal', axis: { title: 'Region', grid: false, ticks: false } });
    expect(enc(u, 'x')).toMatchObject({ field: 'units', type: 'quantitative', scale: { zero: true }, axis: { title: 'Units', format: 'rfm.integer', formatType: 'rfmFormat' } });
  });

  it('uses a date discretely (ordinal headers) or continuously (a UTC time axis) as the use says', () => {
    const discrete = firstMarkUnit(compile({ columns: [f.month.discrete], rows: [f.units.continuous], layers: [{ mark: 'bar' }] }, byMonthRegion));
    expect(enc(discrete, 'x')).toMatchObject({ field: 'month', type: 'ordinal', sort: null });
    const continuous = firstMarkUnit(compile({ columns: [f.month.continuous], rows: [f.units.continuous], layers: [{ mark: 'line' }] }, byMonthRegion));
    expect(enc(continuous, 'x')).toMatchObject({ field: 'month', type: 'temporal', scale: { type: 'utc' } });
    // A date with no format of its own takes Tableau's automatic calendar ticks over the padded extent.
    const day = field('day', 'date');
    const auto = firstMarkUnit(compileGrammar({ id: 'auto-date', columns: [day.continuous], rows: [f.units.continuous], layers: [{ mark: 'line' }] }, byMonthRegion.map((r) => ({ ...r, day: r['month'] })), SIZE));
    const axis = enc(auto, 'x')['axis'] as J;
    expect(String((axis['values'] as J)['expr'])).toMatch(/^rfmDateTicks\(rfmDomain, /);
    expect(String(axis['labelExpr'])).toMatch(/^rfmDateTickLabel\(datum\.value, rfmDomain, /);
    expect(enc(auto, 'x')['scale']).toMatchObject({ nice: false });
    // A date with a format of its own takes the automatic ticks and labels them in its format.
    const formatted = enc(continuous, 'x')['axis'] as J;
    expect(String((formatted['values'] as J)['expr'])).toMatch(/^rfmDateTicks\(rfmDomain, /);
    expect(formatted['labelExpr']).toBeUndefined();
  });

  it('uses a number discretely as ordinal headers', () => {
    const u = firstMarkUnit(compile({ columns: [f.target.discrete], rows: [f.units.continuous], layers: [{ mark: 'bar' }] }));
    expect(enc(u, 'x')).toMatchObject({ field: 'target', type: 'ordinal' });
  });

  it('escapes field names that Vega-Lite would read as paths', () => {
    const rows = [{ 'a.b': 'x', 'c[0]': 1 }];
    const c = compileGrammar({ id: 'escape', rows: [field('a.b', 'string').discrete], columns: [field('c[0]', 'number').continuous], layers: [{ mark: 'bar' }] }, rows, SIZE);
    const u = firstMarkUnit(c);
    expect(enc(u, 'y')['field']).toBe('a\\.b');
    expect(enc(u, 'x')['field']).toBe('c\\[0\\]');
  });
});

describe('marks', () => {
  const cases: [MarkType, Omit<ChartDescription, 'id'>, readonly Row[], string][] = [
    ['bar', { ...regionByUnits, layers: [{ mark: 'bar' }] }, byRegion, 'bar'],
    ['line', { columns: [f.month.continuous], rows: [f.units.continuous], layers: [{ mark: 'line' }] }, byMonthRegion, 'line'],
    ['area', { columns: [f.month.continuous], rows: [f.units.continuous], layers: [{ mark: 'area' }] }, byMonthRegion, 'area'],
    ['circle', { columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'circle' }] }, byRegion, 'circle'],
    ['square', { columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'square' }] }, byRegion, 'square'],
    ['text', { rows: [f.region.discrete], layers: [{ mark: 'text', label: f.units.continuous }] }, byRegion, 'text'],
    ['pie', { layers: [{ mark: 'pie', angle: f.units.continuous, color: f.region.discrete }] }, byRegion, 'arc'],
    ['gantt', { rows: [t.task.discrete], columns: [t.start.continuous], layers: [{ mark: 'gantt', size: t.days.continuous }] }, tasks, 'bar'],
    ['shape', { columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'shape', shape: f.region.discrete }] }, byRegion, 'point'],
    ['polygon', { columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'polygon' }] }, byRegion, 'line'],
  ];
  for (const [mark, desc, rows, vl] of cases) {
    it(`${mark} compiles to a Vega-Lite ${vl}`, () => {
      expect(markOf(firstMarkUnit(compile(desc, rows)))).toBe(vl);
    });
  }

  it('fills circles and squares and leaves shapes open', () => {
    expect(markProps(firstMarkUnit(compile(cases[3]![1])))['filled']).toBe(true);
    expect(markProps(firstMarkUnit(compile(cases[4]![1])))['filled']).toBe(true);
    expect(markProps(firstMarkUnit(compile(cases[8]![1])))['filled']).toBe(false);
  });

  it('draws a Gantt bar from the start to start + size days', () => {
    const c = compile({ rows: [t.task.discrete], columns: [t.start.continuous], layers: [{ mark: 'gantt', size: t.days.continuous }] }, tasks);
    const u = firstMarkUnit(c);
    const end = enc(u, 'x2')['field'] as string;
    const first = rowsOf(c)[0] as J;
    expect((first[end] as Date).getTime() - (first['start'] as Date).getTime()).toBe(10 * 86_400_000);
    expect(enc(u, 'x')['stack']).toBeNull();
  });

  it('draws a Gantt mark without a size field as a tick', () => {
    const u = firstMarkUnit(compile({ rows: [t.task.discrete], columns: [t.start.continuous], layers: [{ mark: 'gantt' }] }, tasks));
    expect(markProps(u)).toMatchObject({ type: 'tick', orient: 'vertical' });
  });

  it.each([[0.6, 0.6], [undefined, 0.75], [1.5, 1]] as const)('sizes a lone banded tick (%s) relative to the full step', (band, share) => {
    const u = firstMarkUnit(compile({ rows: [t.task.discrete], columns: [t.start.continuous], layers: [{ mark: 'gantt', band }] }, tasks));
    expect(markProps(u)['height']).toEqual({ band: share / 0.9 });
    expect(enc(u, 'y')['scale']).toMatchObject({ paddingInner: 0.1 });
  });

  it.each([[0.6, 0.6], [1.5, 1]] as const)('gives a tick with nothing across its share of a single pane (%s)', (band, share) => {
    const u = firstMarkUnit(compile({ rows: [f.revenue.continuous], layers: [{ mark: 'gantt', band }] }));
    expect(markProps(u)['width']).toEqual({ band: share });
  });

  it.each(['bar', 'gantt'] as const)('gives a %s its share of cells repeated along its own value axis', (mark) => {
    const across = { columns: [f.region.discrete, f.revenue.continuous], layers: [{ mark, band: 0.4 }] };
    expect(markProps(firstMarkUnit(compile(across)))['height']).toEqual({ band: 0.4 });
    const down = { rows: [f.region.discrete, f.revenue.continuous], layers: [{ mark, band: 0.4 }] };
    expect(markProps(firstMarkUnit(compile(down)))['width']).toEqual({ band: 0.4 });
  });

  it('keeps the empty members of a band a tick is on', () => {
    const order = ['Central', 'North', 'South', 'East', 'West'];
    const u = firstMarkUnit(compile({ columns: [f.region.discrete], rows: [f.units.continuous], layers: [{ mark: 'gantt', band: 0.6 }], headers: [{ field: f.region, order, showEmpty: true }] }));
    expect(enc(u, 'x')['scale']).toEqual({ domain: order, paddingInner: 0.1 });
  });

  it('gives a tick across a continuous field no share', () => {
    const u = firstMarkUnit(compile({ columns: [f.units.continuous], rows: [f.revenue.continuous], layers: [{ mark: 'gantt', band: 0.6 }] }));
    expect(markProps(u)).not.toHaveProperty('width');
    expect(markProps(u)).not.toHaveProperty('height');
  });

  it('does not change the bar scale inside side-by-side panes with nothing across', () => {
    const u = firstMarkUnit(compile({ columns: [f.revenue.continuous, f.units.continuous], layers: [{ mark: 'bar', band: 0.4 }] }));
    expect(markProps(u)).not.toHaveProperty('height');
    expect((u['encoding'] as J)['y']).toBeUndefined();
  });

  it('leaves the start and end positions of a sized Gantt bar alone', () => {
    const chart = { rows: [t.task.discrete], columns: [t.start.continuous], layers: [{ mark: 'gantt', size: t.days.continuous }] } as const;
    const original = compile(chart, tasks);
    const supplied = compile({ ...chart, layers: [{ ...chart.layers[0], band: 0.6 }] }, tasks);
    expect(firstMarkUnit(supplied)).toEqual(firstMarkUnit(original));
    expect(rowsOf(supplied)).toEqual(rowsOf(original));
  });

  it('sizes pie wedges by angle, stacked', () => {
    const u = firstMarkUnit(compile(cases[6]![1]));
    expect(enc(u, 'theta')).toMatchObject({ field: 'units', type: 'quantitative', stack: 'zero' });
  });

  it("sizes a pie by its diameter's share of the cell's shorter side", () => {
    const pie = { mark: 'pie', angle: f.units.continuous, color: f.region.discrete, size: 0.4 } as const;
    expect(markProps(firstMarkUnit(compile({ layers: [pie] })))['outerRadius']).toEqual({ expr: 'min(width, height) * 0.2' });
    const c = compile({ columns: [f.region.discrete, f.units.continuous], layers: [pie] });
    const cell = c.layout.cell!;
    expect(markProps(firstMarkUnit(c))['outerRadius']).toBe((0.4 * Math.min(cell.width, cell.height)) / 2);
  });

  describe('a pie in each cell of a header', () => {
    const rows: Row[] = [
      { region: 'north', fruit: 'apple', units: 1 },
      { region: 'north', fruit: 'pear', units: 1 },
      { region: 'south', fruit: 'apple', units: 6 },
      { region: 'south', fruit: 'pear', units: 2 },
    ];
    type Arc = { x: number; startAngle: number; endAngle: number; outerRadius: number };
    async function arcs(c: CompiledGrammar): Promise<Map<number, Arc[]>> {
      const { view } = await createChartView({ spec: c.spec, data: c.data });
      try {
        type Scene = { marktype?: string; name?: string; items?: Scene[] } & Partial<Arc>;
        const cells = new Map<number, Arc[]>();
        const walk = (node: Scene, x: number): void => {
          if (node.marktype === 'arc' && node.name?.startsWith('rfm_layer_') && !node.name.endsWith('_label')) {
            for (const a of node.items ?? []) cells.set(x + (a.x ?? 0), [...(cells.get(x + (a.x ?? 0)) ?? []), a as Arc]);
          } else for (const child of node.items ?? []) walk(child, x + ((node as { x?: number }).x ?? 0));
        };
        walk((view.scenegraph() as unknown as { root: Scene }).root, 0);
        return cells;
      } finally {
        view.finalize();
      }
    }
    const turns = (cell: Arc[]): number => cell.reduce((s, a) => s + a.endAngle - a.startAngle, 0) / (2 * Math.PI);

    it('draws a whole pie per cell, its wedges by the angle within the cell', async () => {
      const c = compile({ columns: [f.region.discrete], layers: [{ mark: 'pie', angle: f.units.continuous, color: f.fruit.discrete }] }, rows);
      const byX = [...(await arcs(c)).entries()].sort(([p], [q]) => p - q);
      expect(byX.map(([, cell]) => turns(cell))).toEqual([expect.closeTo(1, 9), expect.closeTo(1, 9)]);
      expect(Math.max(...byX[1]![1].map((a) => a.endAngle - a.startAngle))).toBeCloseTo(1.5 * Math.PI, 9);
      // Half the band across where no size is written.
      const radii = new Set(byX.flatMap(([, cell]) => cell.map((a) => a.outerRadius)));
      expect(radii.size).toBe(1);
      expect([...radii][0]).toBeCloseTo((byX[1]![0] - byX[0]![0]) * 0.25, 1);
    });

    it("sizes each pie's area by its cell's total, the largest the band's share across", async () => {
      const c = compile({ columns: [f.region.discrete], layers: [{ mark: 'pie', color: f.fruit.discrete, size: f.units.continuous, band: 0.8 }] }, rows);
      const byX = [...(await arcs(c)).entries()].sort(([p], [q]) => p - q);
      expect(byX.map(([, cell]) => turns(cell))).toEqual([expect.closeTo(1, 9), expect.closeTo(1, 9)]);
      // With no angle, the size gives the wedges' angles too: 6 of 8 for the larger wedge in the south.
      const south = byX[1]![1];
      expect(Math.max(...south.map((a) => a.endAngle - a.startAngle))).toBeCloseTo(1.5 * Math.PI, 9);
      const [north, southRadius] = byX.map(([, cell]) => cell[0]!.outerRadius);
      expect(north! / southRadius!).toBeCloseTo(Math.sqrt(2 / 8), 9);
      expect(southRadius).toBeCloseTo((byX[1]![0] - byX[0]![0]) * 0.4, 1);
    });
  });

  it('rejects descriptions a mark cannot draw', () => {
    expect(() => compile({ rows: [f.region.discrete], layers: [{ mark: 'text' }] })).toThrow(/needs a label/);
    expect(() => compile({ ...regionByUnits, layers: [{ mark: 'bar', path: f.region.discrete }] })).toThrow(/path channel applies to marks "line" and "polygon" only/);
    expect(() => compile({ layers: [{ mark: 'pie', angle: f.units.discrete }] })).toThrow(/angle takes a continuous field/);
    expect(() => compile({ ...regionByUnits, layers: [] })).toThrow(/at least one layer/);
  });
});

describe('marks card channels', () => {
  it('colors by a categorical scale with explicit member order and assignments', () => {
    const u = firstMarkUnit(compile({ columns: [f.region.discrete], rows: [f.units.continuous], layers: [{ mark: 'bar', color: scales.fruitColors }] }, firstMonth));
    expect(enc(u, 'color')).toEqual({
      field: 'fruit',
      type: 'nominal',
      scale: { type: 'ordinal', domain: ['apple', 'pear', 'plum'], range: ['#59a14f', '#edc948', '#b07aa1'] },
      legend: null,
    });
  });

  it('colors each combination of several fields, reports each field on color, and labels a combination by its parts', () => {
    const regionHalf = combine(f.region, f.half);
    const color = colorScale.categorical(regionHalf.discrete, { assign: { 'East\nH2': '#e15759' }, palette: ['#4e79a7', '#f28e2b'] });
    const c = compile({ columns: [f.month.discrete], rows: [f.units.continuous], layers: [{ mark: 'bar', color }] }, byMonthRegion);
    const scale = enc(firstMarkUnit(c), 'color')['scale'] as J;
    expect(scale['domain']).toEqual(['North\nH1', 'South\nH1', 'East\nH1', 'West\nH1', 'North\nH2', 'South\nH2', 'East\nH2', 'West\nH2']);
    expect(scale['range']).toEqual(['#4e79a7', '#f28e2b', '#4e79a7', '#f28e2b', '#4e79a7', '#f28e2b', '#e15759', '#4e79a7']);
    expect(c.structure.layers[0]?.encodings.filter((b) => b.channel === 'color')).toEqual([
      { channel: 'color', field: 'region', kind: 'discrete' },
      { channel: 'color', field: 'half', kind: 'discrete' },
    ]);
    expect(c.selection.fields).toEqual(['month', 'region', 'half']);
    const legend = resolveScale(color, byMonthRegion);
    expect(legend.kind === 'discrete' ? legend.entries.map((e) => e.label).slice(0, 2) : []).toEqual(['North, H1', 'South, H1']);
  });

  it("colors a member by a stored key that differs from it only by case when it has none of its own, and an exact key always wins", () => {
    const colors = (assign: Record<string, string>, members: string[]): string[] => {
      const r = resolveScale(colorScale.categorical(f.region.discrete, { assign, palette: ['#000000'] }), members.map((region) => ({ region })));
      return r.kind === 'discrete' ? r.entries.map((e) => e.color ?? '') : [];
    };
    expect(colors({ 'No analysis': '#59a14f', ÉTÉ: '#4e79a7' }, ['No Analysis', 'été'])).toEqual(['#59a14f', '#4e79a7']);
    // Both spellings stored: each member takes its own, and a third spelling neither.
    expect(colors({ North: '#111111', north: '#222222' }, ['north', 'North', 'NORTH'])).toEqual(['#222222', '#111111', '#000000']);
    // A key one member has exactly is that member's alone.
    expect(colors({ North: '#111111' }, ['North', 'north'])).toEqual(['#111111', '#000000']);
  });

  it('colors by a sequential ramp and a diverging ramp with a centre', () => {
    const seq = firstMarkUnit(compile({ rows: [f.region.discrete], layers: [{ mark: 'text', label: f.units.continuous, color: scales.revenueRamp }] }));
    expect(enc(seq, 'color')).toMatchObject({ field: 'revenue', type: 'quantitative', scale: { range: ['#dbe9f6', '#08519c'] } });
    const div = firstMarkUnit(compile({ rows: [f.region.discrete], columns: [f.growth.continuous], layers: [{ mark: 'bar', color: scales.growthColors }] }));
    expect(enc(div, 'color')['scale']).toMatchObject({ type: 'linear', domain: [-0.2, 0, 0.2], range: ['#c25b1b', '#f2f2f2', '#2b6aa6'] });
  });

  it('spreads a diverging ramp symmetrically around its center unless it uses the full range, and its legend shows the part the data covers', () => {
    const rows = [{ growth: -0.1 }, { growth: 0.4 }];
    const colors = ['#ff0000', '#ffffff', '#0000ff'];
    const symmetric = resolveScale(colorScale.diverging(f.growth.continuous, { colors }), rows);
    expect(symmetric.vegaLite).toMatchObject({ type: 'linear', domain: [-0.4, 0, 0.4], range: colors });
    // -0.1 is a quarter of the way from the center to the far end: a quarter of the way from white to red.
    expect(symmetric.kind === 'continuous' && symmetric.stops).toEqual([
      { value: -0.1, color: '#ffbfbf' },
      { value: 0, color: '#ffffff' },
      { value: 0.4, color: '#0000ff' },
    ]);
    const full = resolveScale(colorScale.diverging(f.growth.continuous, { colors, fullRange: true }), rows);
    expect(full.vegaLite).toMatchObject({ domain: [-0.1, 0, 0.4] });
    expect(full.kind === 'continuous' && full.stops[0]).toEqual({ value: -0.1, color: '#ff0000' });
  });

  it('draws a stepped ramp as equal bins over its range, each in the color the ramp has at that step', () => {
    const rows = [{ growth: 0 }, { growth: 1 }];
    const stepped = resolveScale(colorScale.sequential(f.growth.continuous, { colors: ['#000000', '#ffffff'], steps: 3 }), rows);
    expect(stepped.vegaLite).toEqual({ type: 'quantize', domain: [0, 1], range: ['#000000', '#808080', '#ffffff'], zero: false });
    expect(stepped.kind === 'continuous' && stepped.stops.map((s) => s.color)).toEqual(['#000000', '#000000', '#808080', '#808080', '#ffffff', '#ffffff']);
  });

  it('centers a diverging ramp on 0 only when the data reaches both sides of it, and steps each side to its end', () => {
    const colors = ['#ff0000', '#ffffff', '#0000ff'];
    const positive = resolveScale(colorScale.diverging(f.growth.continuous, { colors }), [{ growth: 1 }, { growth: 3 }]);
    expect(positive.vegaLite).toMatchObject({ domain: [1, 2, 3] });
    // Four steps take the ramp at 0, 1/4, 3/4 and 1: two per side, the outermost at the ends, none at the center.
    const stepped = resolveScale(colorScale.diverging(f.growth.continuous, { colors, steps: 4 }), [{ growth: -1 }, { growth: 1 }]);
    expect((stepped.vegaLite as J)['range']).toEqual(['#ff0000', '#ff8080', '#8080ff', '#0000ff']);
    const odd = resolveScale(colorScale.diverging(f.growth.continuous, { colors, steps: 5 }), [{ growth: -1 }, { growth: 1 }]);
    expect((odd.vegaLite as J)['range']).toEqual(['#ff0000', '#ff8080', '#ffffff', '#8080ff', '#0000ff']);
  });

  it("labels a ramp's ends with no format in the automatic format of the field's values", () => {
    const ends = (scale: ReturnType<typeof resolveScale>): [string, string] | undefined =>
      scale.kind === 'continuous' ? [scale.minLabel, scale.maxLabel] : undefined;
    const time = field('time', 'number', { role: 'measure', real: true });
    expect(ends(resolveScale(colorScale.sequential(time.continuous), [{ time: 33.48 }, { time: 101.2 }, { time: 322.32 }]))).toEqual(['33.5', '322.3']);
    expect(ends(resolveScale(colorScale.diverging(time.continuous), [{ time: 214 }, { time: 482 }]))).toEqual(['214.0', '482.0']);
    const count = field('count', 'number', { role: 'measure' });
    expect(ends(resolveScale(colorScale.sequential(count.continuous), [{ count: 4416 }, { count: 15344 }]))).toEqual(['4,416', '15,344']);
    const priced = field('price', 'number', { role: 'measure', real: true, format: formats.integer });
    expect(ends(resolveScale(colorScale.sequential(priced.continuous), [{ price: 33.48 }, { price: 322.32 }]))).toEqual(['33', '322']);
  });

  it('rejects a ramp it cannot interpolate', () => {
    expect(() => colorScale.sequential(f.growth.continuous, { colors: ['red', '#ffffff'] })).toThrow(/hex/);
    expect(() => colorScale.sequential(f.growth.continuous, { colors: ['#000000', '#ffffff'], steps: 1 })).toThrow(/steps/);
    expect(colorAt([{ value: 0, color: '#000000' }, { value: 1, color: '#ffffff' }], 0.5)).toBe('#808080');
  });

  it('applies one fixed color, size and opacity per layer', () => {
    const u = firstMarkUnit(compile({ columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'circle', color: '#123456', size: 50, opacity: 0.5 }] }));
    expect(markProps(u)).toMatchObject({ color: '#123456', size: 50 });
    expect(enc(u, 'opacity')).toMatchObject({ condition: { value: 0.5 }, value: 0.1 });
  });

  it("draws a layer's mark border as a one-pixel stroke, never on lines", () => {
    const bar = firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'bar', border: '#ffffff' }] }));
    expect(enc(bar, 'stroke')['value']).toBe('#ffffff');
    expect(enc(bar, 'strokeWidth')['value']).toBe(1);
    expect(enc(firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'bar' }] })), 'strokeWidth')['value']).toBe(0);
    const line = firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'line', border: '#ffffff' }] }), 'line');
    expect((line['encoding'] as J)['stroke']).toBeUndefined();
  });

  it("grows a bordered point by its stroke, so that the fill keeps the point's size", () => {
    const across = (u: J): number => Math.sqrt((4 * (markProps(u)['size'] as number)) / Math.PI);
    const circle = firstMarkUnit(compile({ columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'circle', border: '#555555' }] }), 'circle');
    expect(across(circle)).toBeCloseTo(Math.sqrt((4 * 30) / Math.PI) + 1, 6);
    const sized = firstMarkUnit(compile({ columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'circle', size: 50, border: '#555555' }] }), 'circle');
    expect(across(sized)).toBeCloseTo(Math.sqrt((4 * 50) / Math.PI) + 1, 6);
    const square = firstMarkUnit(compile({ columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'square', size: 49, border: '#555555' }] }), 'square');
    expect(markProps(square)['size']).toBeCloseTo(64, 6);
    expect(markProps(firstMarkUnit(compile({ columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'circle' }] }), 'circle'))['size']).toBeUndefined();
  });

  it('states the color of a layer without one instead of leaving it to Vega-Lite', () => {
    const bar = firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'bar' }] }));
    expect(markProps(bar)['color']).toBe(DEFAULT_MARK_COLOR);
    const label = firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'text', label: f.units.continuous }] }), 'text');
    expect(markProps(label)['color']).toBe('#333333');
    const barLabel = unitsOf(compile({ ...regionByUnits, layers: [{ mark: 'bar', label: f.units.continuous }] }).spec).find((u) => markOf(u) === 'text') as J;
    expect(markProps(barLabel)['color']).toBe('#000000');
  });

  it('draws an unsized line at Tableau default width and an unsized square between headers as its cell', () => {
    const line = firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'line' }] }), 'line');
    expect(markProps(line)['strokeWidth']).toBe(2.6);
    const sized = firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'line', size: 2 }] }), 'line');
    expect(markProps(sized)['strokeWidth']).toBe(2);
    const marked = firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'line', color: '#595959', markers: true }] }), 'line');
    expect(markProps(marked)['point']).toMatchObject({ filled: true, color: '#595959' });
    const cells = compile({ rows: [f.region.discrete], columns: [f.fruit.discrete], layers: [{ mark: 'square' }] }, orchard);
    expect(JSON.stringify(cells.spec)).toContain('"type":"rect"');
    const points = compile({ ...regionByUnits, layers: [{ mark: 'square' }] });
    expect(JSON.stringify(points.spec)).not.toContain('"type":"rect"');
  });

  it('maps a fixed size to stroke width for lines and font size for text', () => {
    const line = firstMarkUnit(compile({ columns: [f.month.continuous], rows: [f.units.continuous], layers: [{ mark: 'line', size: 3 }] }, byMonthRegion));
    expect(markProps(line)['strokeWidth']).toBe(3);
    const label = firstMarkUnit(compile({ rows: [f.region.discrete], layers: [{ mark: 'text', label: f.units.continuous, size: 14 }] }));
    expect(markProps(label)['fontSize']).toBe(14);
  });

  it('sizes by a continuous size scale with an explicit range', () => {
    const u = firstMarkUnit(compile({ columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'circle', size: sizeScale.continuous(f.cost.continuous, { range: [20, 200] }) }] }));
    expect(enc(u, 'size')).toMatchObject({ field: 'cost', type: 'quantitative', scale: { range: [20, 200] } });
  });

  it('sizes by a discrete field in its members order without a warning', async () => {
    const c = compile({ columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'circle', size: f.region.discrete }] });
    const size = enc(firstMarkUnit(c), 'size');
    expect(size['sort']).toEqual((size['scale'] as J)['domain']);
    const { view, log } = await createChartView({ spec: c.spec, data: c.data });
    try {
      expect(log.warnings).toEqual([]);
    } finally {
      view.finalize();
    }
  });

  it('draws nulls on a continuous color or size scale in the null color or at the smallest size', () => {
    const config = (c: CompiledGrammar): J => (c.spec as unknown as J)['config'] as J;
    const ramp = colorScale.sequential(f.growth.continuous, { nullColor: '#aaaaaa' });
    const colored = compile({ ...regionByUnits, layers: [{ mark: 'bar', color: ramp }, { mark: 'circle', size: sizeScale.continuous(f.cost.continuous, { range: [20, 200] }) }] });
    expect(config(colored)['scale']).toEqual({ invalid: { color: { value: '#aaaaaa' }, size: { value: 20 } } });
    const defaults = compile({ ...regionByUnits, layers: [{ mark: 'line', color: f.growth.continuous, size: f.cost.continuous }] });
    expect(config(defaults)['scale']).toEqual({ invalid: { color: { value: DEFAULT_NULL_COLOR }, strokeWidth: { value: 1 } } });
    // Categorical scales draw a null as a member of its own.
    expect(config(compile({ ...regionByUnits, layers: [{ mark: 'bar', color: f.fruit.discrete }] }))['scale']).toBeUndefined();
  });

  it('splits marks by detail fields without encoding them', () => {
    const u = firstMarkUnit(compile({ columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'circle', detail: [f.region.discrete, f.fruit.discrete] }] }, firstMonth));
    expect(enc(u, 'detail')).toEqual([
      { field: 'region', type: 'nominal' },
      { field: 'fruit', type: 'nominal' },
    ]);
  });

  it('renders several label fields on separate lines, each with its format', () => {
    const c = compile({ rows: [f.region.discrete], layers: [{ mark: 'text', label: [f.units.continuous, f.revenue.continuous] }] });
    expect((rowsOf(c)[0] as J)['__rfm_label_0']).toBe('171\n$289');
    expect(enc(firstMarkUnit(c), 'text')).toEqual({ field: '__rfm_label_0', type: 'nominal' });
  });

  it('renders tooltips as "Title:", tab, value lines, or from a template with formats', () => {
    const lines = compile({ ...regionByUnits, layers: [{ mark: 'bar', tooltip: [f.region.discrete, f.revenue.continuous] }] });
    expect((rowsOf(lines)[0] as J)['__rfm_tooltip_0']).toBe('Region:\tNorth\nRevenue:\t$289');
    // Tableau's default look: grey labels, bold values.
    const grey = { bold: null, italic: null, underline: null, fontFamily: null, fontSize: null, color: '#757575', align: null };
    const bold = { ...grey, bold: true, color: null };
    expect(lines.structure.layers[0]?.tooltipStyles).toEqual([grey, bold, grey, bold]);
    const tpl = compile({ ...regionByUnits, layers: [{ mark: 'bar', tooltip: text`${f.region} sold ${f.units} (${f.revenue})` }] });
    expect((rowsOf(tpl)[0] as J)['__rfm_tooltip_0']).toBe('North sold 171 ($289)');
  });

  it('says what tooltipText says, reporting only the tooltip fields as bindings', () => {
    const c = compile({ ...regionByUnits, layers: [{ mark: 'bar', tooltip: [f.revenue.continuous], tooltipText: text`${f.region}\nRevenue: ${f.revenue}` }] });
    expect((rowsOf(c)[0] as J)['__rfm_tooltip_0']).toBe('North\nRevenue: $289');
    expect(c.structure.layers[0]?.encodings).toEqual([{ channel: 'tooltip', field: 'revenue', kind: 'continuous' }]);
    expect(c.structure.layers[0]?.tooltip).toEqual([{ field: 'region' }, '\nRevenue: ', { field: 'revenue' }]);
    expect(compile({ ...regionByUnits, layers: [{ mark: 'bar' }] }).structure.layers[0]?.tooltip).toBeNull();
  });

  it("gives a measure without a format Tableau's automatic format: whole numbers plain, else decimals by range", () => {
    const share = field('share', 'number', { title: 'Share' });
    const tip = (values: number[]): string[] => {
      const rows = values.map((v, k) => ({ region: `R${k}`, units: 1, share: v }));
      return rowsOf(compile({ ...regionByUnits, layers: [{ mark: 'bar', tooltip: [share.continuous] }] }, rows)).map((r) => String(r['__rfm_tooltip_0']));
    };
    expect(tip([1234, 56])).toEqual(['Share:\t1,234', 'Share:\t56']);
    expect(tip([118.4191, 150])).toEqual(['Share:\t118.42', 'Share:\t150.00']);
    expect(tip([0.5, 10.25])).toEqual(['Share:\t0.500', 'Share:\t10.250']);
    expect(tip([0.12, 0.345])).toEqual(['Share:\t0.1200', 'Share:\t0.3450']);
    // One value, or equal values, has no range: the decimals come from its magnitude.
    expect(tip([2.5])).toEqual(['Share:\t2.500']);
    expect(tip([12345.67, 12345.67])).toEqual(['Share:\t12,346', 'Share:\t12,346']);
    // A real field keeps its decimals on whole values, as a dimension too.
    const real = field('ratio', 'number', { title: 'Ratio', real: true, role: 'dimension' });
    const rows = [1, 150].map((v, k) => ({ region: `R${k}`, units: 1, ratio: v, share: v }));
    const both = compile({ ...regionByUnits, layers: [{ mark: 'bar', tooltip: [real.discrete, share.continuous] }] }, rows);
    expect(rowsOf(both).map((r) => String(r['__rfm_tooltip_0']))).toEqual(['Ratio:\t1.0\nShare:\t1', 'Ratio:\t150.0\nShare:\t150']);
  });

  it("gives a percent quick table calculation's tooltip the automatic decimals of its values as percentages", () => {
    const share = field('share', 'number', { title: 'Share', format: formats.automaticPercent });
    const tip = (values: number[]): string[] => {
      const rows = values.map((v, k) => ({ region: `R${k}`, units: 1, share: v }));
      return rowsOf(compile({ ...regionByUnits, layers: [{ mark: 'bar', tooltip: [share.continuous] }] }, rows)).map((r) => String(r['__rfm_tooltip_0']));
    };
    expect(tip([0.4, 4.21357])).toEqual(['Share:\t40.0%', 'Share:\t421.4%']);
    expect(tip([0.0067])).toEqual(['Share:\t0.6700%']);
  });

  it('styles template text from each textStyle to the next, baseStyle returning to the base', () => {
    const title = textStyle({ fontSize: 12, align: 'center' });
    const bold = textStyle({ bold: true });
    const t = text`${title}Regions\n${bold}${f.region}${baseStyle} sold ${f.units}`;
    const plain = { bold: false, italic: false, underline: false, fontFamily: null, fontSize: null, color: null };
    expect(renderLines(t, byRegion[0]!)).toEqual([
      { align: 'center', runs: [{ ...plain, text: 'Regions', fontSize: 12 }] },
      {
        align: undefined,
        runs: [
          { ...plain, text: 'North', bold: true },
          { ...plain, text: ' sold ' },
          { ...plain, text: '171' },
        ],
      },
    ]);
    expect(renderTemplate(t, byRegion[0]!)).toBe('Regions\nNorth sold 171');
    // A string argument (a parameter's label the app computes) is literal text under the current style.
    expect(renderLines(text`${bold}${'Top 5'}${baseStyle} of ${f.region}`, byRegion[0]!)).toEqual([
      { align: undefined, runs: [{ ...plain, text: 'Top 5', bold: true }, { ...plain, text: ' of ' }, { ...plain, text: 'North' }] },
    ]);
  });

  it("shows a field of the view as a worksheet's title does: its one value, * for several, nothing for none", () => {
    expect([viewValue(byRegion.slice(0, 1), f.region), viewValue(byRegion, f.region), viewValue([], f.region)]).toEqual(['North', '*', '']);
  });

  it('says what labelText says, reporting only the label fields as bindings, and no text for hidden labels', () => {
    const layer = { mark: 'bar', label: [f.revenue.continuous], labelText: text`${f.region}: ${f.revenue}` } as const;
    const c = compile({ ...regionByUnits, layers: [layer] });
    expect((rowsOf(c)[0] as J)['__rfm_label_0']).toBe('North: $289');
    expect(c.structure.layers[0]?.encodings).toEqual([{ channel: 'label', field: 'revenue', kind: 'continuous' }]);
    expect(c.structure.layers[0]?.label).toEqual([{ field: 'region' }, ': ', { field: 'revenue' }]);
    const hidden = compile({ ...regionByUnits, layers: [{ ...layer, labelStyle: { visible: false } }] });
    expect(hidden.structure.layers[0]?.label).toBeNull();
    expect(compile({ ...regionByUnits, layers: [{ mark: 'bar', label: [f.region.discrete, f.revenue.continuous] }] }).structure.layers[0]?.label).toEqual([
      { field: 'region' },
      '\n',
      { field: 'revenue' },
    ]);
  });

  it('connects line points in path order rather than along the axis', () => {
    const c = compile({ columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'line', path: f.month.discrete }] }, byMonthRegion.filter((r) => r['region'] === 'North'));
    const u = firstMarkUnit(c);
    expect(enc(u, 'order')).toEqual({ field: '__rfm_path_0', type: 'quantitative' });
    expect(rowsOf(c).map((r) => r['__rfm_path_0'])).toEqual([0, 1, 2, 3, 4, 5]);
  });

  it('draws one line when the path field is also on Detail', () => {
    const rows = byMonthRegion.filter((r) => r['region'] === 'North');
    const line = (detail: LayerDescription['detail']): J =>
      firstMarkUnit(compile({ columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'line', path: f.month.discrete, detail }] }, rows));
    expect((line([f.month.discrete])['encoding'] as J)['detail']).toBeUndefined();
    expect(enc(line([f.month.discrete, f.region.discrete]), 'detail')).toEqual({ field: 'region', type: 'nominal' });
  });

  it('splits no line, area or bar by a measure on Detail, and still splits it by a dimension there', () => {
    const rows = byMonthRegion.filter((r) => r['region'] === 'North');
    const unit = (mark: 'line' | 'area' | 'bar', detail: LayerDescription['detail']): J =>
      firstMarkUnit(compile({ columns: [f.month.continuous], rows: [f.units.continuous], layers: [{ mark, detail }] }, rows), mark);
    for (const mark of ['line', 'area', 'bar'] as const) {
      expect((unit(mark, [f.revenue.continuous, f.cost.discrete])['encoding'] as J)['detail']).toBeUndefined();
      expect(enc(unit(mark, [f.revenue.continuous, f.region.discrete]), 'detail')).toEqual({ field: 'region', type: 'nominal' });
    }
  });

  it('draws one path through a line whose measure on Detail differs at every point', async () => {
    const c = compile({ columns: [f.month.continuous], rows: [f.units.continuous], layers: [{ mark: 'line', detail: f.revenue.continuous }] }, byMonthRegion.filter((r) => r['region'] === 'North'));
    const { view } = await createChartView({ spec: c.spec, data: c.data });
    try {
      type Scene = { marktype?: string; name?: string; items?: Scene[] };
      const paths: number[] = [];
      const walk = (node: Scene): void => {
        if (node.marktype === 'line' && node.name?.startsWith('rfm_layer_')) paths.push(node.items?.length ?? 0);
        else for (const child of node.items ?? []) walk(child);
      };
      walk((view.scenegraph() as unknown as { root: Scene }).root);
      expect(paths).toEqual([6]);
    } finally {
      view.finalize();
    }
  });

  it('fills a polygon through its points in path order, one per detail member, with no stroke and no size', () => {
    const c = compile(
      { columns: [f.revenue.continuous], rows: [f.units.continuous], layers: [{ mark: 'polygon', path: f.month.discrete, detail: f.region.discrete, color: f.region.discrete, size: 30 }] },
      byMonthRegion,
    );
    const u = firstMarkUnit(c);
    expect(markProps(u)).toMatchObject({ type: 'line', filled: true, interpolate: 'linear', invalid: 'filter' });
    expect(markProps(u)['size']).toBeUndefined();
    expect(markProps(u)['strokeWidth']).toBeUndefined();
    expect(enc(u, 'order')).toEqual({ field: '__rfm_path_0', type: 'quantitative' });
    expect(enc(u, 'detail')).toEqual({ field: 'region', type: 'nominal' });
    expect(enc(u, 'strokeWidth')['value']).toBe(0);
    expect(c.warnings).toEqual(['layer 0 (polygon): a polygon has no size; its size is not drawn']);
  });

  it('never stacks a polygon, and splits it once by a header also on its detail', () => {
    const c = compile({ rows: [f.region.discrete], columns: [f.revenue.continuous], layers: [{ mark: 'polygon', stack: 'on', detail: f.region.discrete }] }, byMonthRegion);
    const u = firstMarkUnit(c);
    expect(enc(u, 'x')['stack']).toBeNull();
    expect(enc(u, 'detail')).toEqual({ field: 'region', type: 'nominal' });
  });

  it('joins a polygon without a path in row order, and splits it by a header on rows', () => {
    const c = compile({ rows: [f.region.discrete], columns: [f.revenue.continuous], layers: [{ mark: 'polygon' }] }, byMonthRegion);
    const u = firstMarkUnit(c);
    expect(rowsOf(c).map((r) => r['__rfm_path_0'])).toEqual(rowsOf(c).map((_r, k) => k));
    expect(enc(u, 'order')).toEqual({ field: '__rfm_path_0', type: 'quantitative' });
    expect(enc(u, 'detail')).toEqual({ field: 'region', type: 'nominal' });
  });

  it('splits a polygon into cells by a header on columns', () => {
    const u = firstMarkUnit(compile({ columns: [f.region.discrete], rows: [f.revenue.continuous], layers: [{ mark: 'polygon' }] }, byMonthRegion));
    expect(markProps(u)).toMatchObject({ type: 'line', filled: true });
    expect(enc(u, 'order')).toEqual({ field: '__rfm_path_0', type: 'quantitative' });
    expect(enc(u, 'detail')).toEqual({ field: 'region', type: 'nominal' });
  });
});

describe('styled mark labels as drawn', () => {
  const amount = field('amount', 'number');
  const blank = field('blank', 'string');
  const big = textStyle({ fontSize: 22, fontFamily: 'Georgia', bold: true });
  const small = textStyle({ fontSize: 8, color: '#757575', italic: true, bold: false });
  const plain = text`${amount}\nCrates packed`;
  const rows = [{ amount: 42 }];
  const card = (labelText: Template, labelStyle?: LayerDescription['labelStyle']): CompiledGrammar =>
    compile({ layers: [{ mark: 'text', labelText, labelStyle }] }, rows);
  /** A size Tableau states in points, as drawn. */
  const px = (points: number): number => points * PT_TO_PX;
  const plainSpec = {
    $schema: 'https://vega.github.io/schema/vega-lite/v6.json',
    data: { name: 'rows' },
    params: [{ name: 'rfm_selected', value: [] }, { name: 'rfm_focus', value: -1 }],
    padding: 0,
    config: {
      customFormatTypes: true,
      font: '"Tableau Book", sans-serif',
      view: { stroke: 'transparent' },
      axis: { labelColor: '#333333', titleColor: '#333333', gridColor: '#f2f2f2', domainColor: '#f5f5f5' },
    },
    layer: [{
      name: 'rfm_layer_0_0',
      mark: { type: 'text', lineBreak: '\n', fontSize: 11, color: '#333333' },
      encoding: {
        text: { field: '__rfm_label_0', type: 'nominal' },
        opacity: { condition: { test: 'length(rfm_selected) == 0 || indexof(rfm_selected, datum.__rfm_row) >= 0', value: 1 }, value: 0.2 },
      },
    }],
    width: 400,
    height: 300,
    autosize: { type: 'fit', contains: 'padding' },
  };

  type Item = {
    datum: Row; text: string; x: number; y: number; dx: number; dy: number; theta?: number; radius?: number;
    bounds: { x1: number; x2: number }; opacity: number; fill: string;
  };
  type Scene = { marktype?: string; name?: string; items?: Scene[] };
  async function textSets(c: CompiledGrammar, prepare?: (view: ChartView['view']) => void | Promise<void>): Promise<{ name: string; items: Item[] }[]> {
    const { view, log } = await createChartView({ spec: c.spec, data: c.data });
    try {
      await prepare?.(view);
      expect(log.errors).toEqual([]);
      expect(log.warnings).toEqual([]);
      const sets: { name: string; items: Item[] }[] = [];
      const walk = (node: Scene): void => {
        if (node.marktype === 'text' && node.name?.startsWith('rfm_layer_')) {
          sets.push({ name: node.name, items: (node.items ?? []) as unknown as Item[] });
        } else for (const child of node.items ?? []) walk(child);
      };
      walk((view.scenegraph() as unknown as { root: Scene }).root);
      return sets;
    } finally {
      view.finalize();
    }
  }

  function expectSameAnchors(before: Item[], after: Item[]): void {
    const byRow = new Map(before.map((item) => [item.datum[ROW_FIELD], item]));
    for (const item of after) {
      const other = byRow.get(item.datum[ROW_FIELD])!;
      expect(item.x).toBeCloseTo(other.x, 10);
      expect(item.y).toBeCloseTo(other.y, 10);
    }
  }

  it('keeps the old text spec without style tokens', () => {
    const c = card(plain);
    expect(c.spec).toStrictEqual(plainSpec);
    expect(rowsOf(c)).toEqual([{ amount: 42, [ROW_FIELD]: 0, __rfm_label_0: '42\nCrates packed' }]);
  });

  it('draws a text mark per row for a present, empty label template', async () => {
    const c = compile({ layers: [{ mark: 'text', labelText: text`` }] }, [{ amount: 42 }, { amount: 19 }]);
    expect(await textSets(c)).toMatchObject([{ items: [
      { text: '', datum: { [ROW_FIELD]: 0 } },
      { text: '', datum: { [ROW_FIELD]: 1 } },
    ] }]);
  });

  it('folds a uniform style into the old multiline text item', async () => {
    const style = { fontSize: 24, fontFamily: 'Georgia', bold: true, color: '#475569' } as const;
    const c = card(text`${textStyle(style)}${amount}${baseStyle}\n${textStyle(style)}Crates packed`);
    const mark = { ...plainSpec.layer[0]!.mark, fontSize: 32, font: 'Georgia, serif', fontWeight: 'bold', color: '#475569' };
    expect(c.spec).toStrictEqual({ ...plainSpec, layer: [{ ...plainSpec.layer[0], mark }] });
    expect(await textSets(c)).toMatchObject([{ name: 'rfm_layer_0_0_marks', items: [{ text: '42\nCrates packed', fontSize: 32, font: 'Georgia, serif', fontWeight: 'bold', fill: '#475569' }] }]);
  });

  it('draws a size stated in points at 4/3 as many pixels, and 11px when none is', async () => {
    expect(await textSets(card(plain, { fontSize: 9 }))).toMatchObject([{ items: [{ fontSize: 12 }] }]);
    expect(await textSets(card(plain))).toMatchObject([{ items: [{ fontSize: 11 }] }]);
    const onBar = compile({ layers: [{ mark: 'bar', label: amount.continuous, labelStyle: { fontSize: 15 } }] }, rows);
    expect(await textSets(onBar)).toMatchObject([{ name: 'rfm_layer_0_1_label_marks', items: [{ text: '42', fontSize: 20 }] }]);
  });

  it('lets a uniform run override the base size without resetting weight or color', async () => {
    const c = card(text`${textStyle({ fontSize: 20 })}${amount}`, { fontSize: 13, fontWeight: 'bold', color: '#445566' });
    expect(await textSets(c)).toMatchObject([{ items: [{ text: '42', fontSize: px(20), fontWeight: 'bold', fill: '#445566' }] }]);
  });

  it('keeps the old text spec when a run only restates the bold base', () => {
    const base = { fontWeight: 'bold' } as const;
    const c = card(text`${textStyle({ bold: true })}A${baseStyle}B`, base);
    expect(c.spec).toStrictEqual(card(text`AB`, base).spec);
  });

  it('draws an unstyled label and runs without a family in the base font', async () => {
    const base = { fontFamily: 'Verdana' };
    expect(await textSets(card(plain, base))).toMatchObject([{ items: [{ text: '42\nCrates packed', font: 'Verdana, sans-serif' }] }]);
    const mixed = card(text`${big}${amount}${baseStyle} crates`, base);
    expect(await textSets(mixed)).toMatchObject([{ items: [
      { text: '42', font: 'Georgia, serif' },
      { text: ' crates', font: 'Verdana, sans-serif' },
    ] }]);
  });

  it('centres differently styled runs on one baseline without drawing a spacer', async () => {
    const c = card(text`${big}${amount} ${small}crates`);
    const { items } = (await textSets(c))[0]!;
    expect(items).toMatchObject([
      { text: '42 ', fontSize: px(22), font: 'Georgia, serif', fontWeight: 'bold', datum: { [ROW_FIELD]: 0, __rfm_run: 0 } },
      { text: 'crates', fontSize: px(8), fill: '#757575', fontStyle: 'italic', fontWeight: 'normal', datum: { [ROW_FIELD]: 0, __rfm_run: 1 } },
    ]);
    const [a, b] = items;
    expect([a!.x, a!.y, a!.dy]).toEqual([b!.x, b!.y, b!.dy]);
    expect(b!.bounds.x1).toBeGreaterThan(a!.bounds.x2);
    expect((a!.bounds.x1 + b!.bounds.x2) / 2).toBeCloseTo(a!.x);
  });

  it('inherits weight and text mark encodings only where a run sets no override', async () => {
    const category = field('category', 'string');
    const override = textStyle({ fontSize: 20, bold: false, color: '#765432' });
    const c = compile({ layers: [{
      mark: 'text',
      labelText: text`${override}A${baseStyle}B`,
      labelStyle: { fontWeight: 'bold' },
      size: sizeScale.continuous(amount.continuous, { range: [10, 18], min: 0, max: 42 }),
      color: colorScale.categorical(category.discrete, { assign: { Crates: '#123456' } }),
    }] }, [{ amount: 42, category: 'Crates' }]);
    expect(await textSets(c)).toMatchObject([{ items: [
      { text: 'A', fontSize: px(20), fontWeight: 'normal', fill: '#765432' },
      { text: 'B', fontSize: 18, fontWeight: 'bold', fill: '#123456' },
    ] }]);
  });

  it('uses each line size and alignment instead of the largest run in the block', async () => {
    const right = textStyle({ ...small.style, align: 'right' });
    const [a, b] = (await textSets(card(text`${big}${amount}\n${right}crates`)))[0]!.items;
    // Lines of 22pt and 8pt: 48px high in all, each 1.2 times its size.
    expect(a!.dy - 0.29 * px(22)).toBeCloseTo(-6.4);
    expect(b!.dy - 0.29 * px(8)).toBeCloseTo(17.6);
    expect((a!.bounds.x1 + a!.bounds.x2) / 2).toBeCloseTo(a!.x);
    expect(b!.bounds.x2).toBeCloseTo(b!.x);
  });

  it('drops empty field runs but gives a fully empty line a base-size box', async () => {
    const base = { fontSize: 10 };
    const [a, b] = (await textSets(card(text`${big}${amount}\n${small}short`, base)))[0]!.items;
    const { items } = (await textSets(card(text`${big}${amount}\n${blank}\n${small}short`, base)))[0]!;
    expect(items.map((item) => [item.text, item.datum['__rfm_run'], item.datum['__rfm_run_line']])).toEqual([['42', 0, 0], ['short', 1, 2]]);
    expect(items.map(({ datum }) => [datum[ROW_FIELD], datum['__rfm_run_label']])).toEqual([
      [0, '42\n\nshort'], [0, '42\n\nshort'],
    ]);
    // The empty line is 1.2 times 10pt high, and moves the lines either side by half of that.
    expect(items[0]!.dy).toBeCloseTo(a!.dy - 8);
    expect(items[1]!.dy).toBeCloseTo(b!.dy + 8);
  });

  it('hoists a shared run fill despite a wholly empty label row', async () => {
    const up = field('upValue', 'string');
    const down = field('downValue', 'string');
    const color = '#287758';
    const large = textStyle({ fontSize: 22, color });
    const little = textStyle({ fontSize: 8, color });
    const c = compile({ layers: [{ mark: 'text', labelText: text`${large}${up}${little}${down}` }] }, [
      { upValue: '+3', downValue: ' crates' },
      { upValue: '', downValue: '' },
      { upValue: '-2', downValue: ' crates' },
    ]);
    const unit = unitsOf(c.spec).find((u) => markProps(u)['baseline'] === 'alphabetic')!;
    expect(markProps(unit)['fill']).toBe(color);
    expect(unit['transform']).not.toContainEqual(expect.objectContaining({ as: '__rfm_run_fill' }));
    const { items } = (await textSets(c))[0]!;
    expect(items.filter((item) => item.datum[ROW_FIELD] === 1).map((item) => item.text)).toEqual(['']);
  });

  it('draws only the nonempty run of each badge with its own style and the base size', async () => {
    const up = field('upValue', 'string');
    const down = field('downValue', 'string');
    const rising = textStyle({ fontFamily: 'Trebuchet MS', bold: true, color: '#287758' });
    const falling = textStyle({ fontFamily: 'Trebuchet MS', bold: true, color: '#a6304f' });
    const c = compile({ layers: [{ mark: 'square', labelText: text`${rising}${up}${falling}${down}`, labelStyle: { fontSize: 13, fontWeight: 'normal' } }] },
      [{ upValue: '+3', downValue: '' }, { upValue: '', downValue: '-2' }]);
    expect(await textSets(c)).toMatchObject([{ name: 'rfm_layer_0_1_label_marks', items: [
      { text: '+3', fontSize: px(13), font: '"Trebuchet MS", sans-serif', fontWeight: 'bold', fill: '#287758', datum: { [ROW_FIELD]: 0, __rfm_run: 0 } },
      { text: '-2', fontSize: px(13), font: '"Trebuchet MS", sans-serif', fontWeight: 'bold', fill: '#a6304f', datum: { [ROW_FIELD]: 1, __rfm_run: 0 } },
    ] }]);
  });

  it('keeps the anchor and gap of a label at the end of a bar', async () => {
    const onBar = (labelText: Template): CompiledGrammar =>
      compile({ columns: [amount.continuous], axes: [{ field: amount, min: 0, max: 100 }], layers: [{ mark: 'bar', labelText }] }, rows);
    const [old] = (await textSets(onBar(text`AB`)))[0]!.items;
    const { name, items } = (await textSets(onBar(text`${big}A${small}B`)))[0]!;
    expect(name).toBe('rfm_layer_0_1_label_marks');
    expect(items.map((r) => [r.x, r.y])).toEqual([[old!.x, old!.y], [old!.x, old!.y]]);
    expect(items[0]!.dx).toBe(3);
  });

  it('lists a label drawn as runs once per row in the tooltip evidence, at the centre of all its runs', async () => {
    const c = compile({ layers: [{ mark: 'text', labelText: text`${big}${amount} ${small}crates`, tooltipText: text`Units: ${amount}` }] },
      [{ amount: 42 }, { amount: 7 }]);
    let drawn: ReturnType<typeof drawAllTooltips> | undefined;
    let origin = [0, 0];
    const { items } = (await textSets(c, (view) => {
      origin = surfaceOrigin(view);
      drawn = drawAllTooltips(c, view, document.createElement('div'));
    }))[0]!;
    drawn?.dispose();
    expect(items).toHaveLength(4);
    expect(drawn?.rows).toBe(2);
    expect(drawn?.marks.map((m) => m.values)).toEqual([{ amount: 42 }, { amount: 7 }]);
    // Each row's runs are centred on its anchor together, so their union is centred on it too.
    for (const [row, mark] of (drawn?.marks ?? []).entries()) {
      expect(mark.x - origin[0]!).toBeCloseTo(items.find((item) => item.datum[ROW_FIELD] === row)!.x);
    }
  });

  it('keeps both runs of a card inside its own facet cell', async () => {
    const pane = field('pane', 'string');
    const band = field('band', 'string');
    const c = compile({ columns: [pane.discrete, band.discrete], layers: [{ mark: 'text', labelText: text`${big}${amount}\n${small}crates` }] },
      [{ pane: 'West', band: 'Crates', amount: 12 }, { pane: 'East', band: 'Crates', amount: 34 }]);
    const cells = await textSets(c);
    expect(cells.map(({ items }) => items.map((r) => r.text))).toEqual([['34', 'crates'], ['12', 'crates']]);
    for (const { items } of cells) {
      expect(items.map((r) => [r.x, r.y])).toEqual(items.map(() => [c.layout.cell!.width / 2, c.layout.cell!.height / 2]));
    }
  });

  it('stacks the source rows of faceted bars and pies before drawing their runs', async () => {
    const pane = field('pane', 'string');
    const band = field('band', 'string');
    const group = field('group', 'string');
    const data = [
      { pane: 'West', band: 'Crates', group: 'A', amount: 3 }, { pane: 'West', band: 'Crates', group: 'B', amount: 7 },
      { pane: 'East', band: 'Crates', group: 'A', amount: 2 }, { pane: 'East', band: 'Crates', group: 'B', amount: 4 },
    ];
    for (const mark of ['bar', 'pie'] as const) {
      const onMark = (labelText: Template): CompiledGrammar => compile({
        columns: [pane.discrete, band.discrete],
        ...(mark === 'bar' ? { rows: [amount.continuous] } : {}),
        layers: [{ mark, color: group.discrete, labelText, ...(mark === 'pie' ? { angle: amount.continuous } : {}) }],
      }, data);
      const items = async (labelText: Template): Promise<Item[]> => (await textSets(onMark(labelText))).flatMap((m) => m.items);
      const anchor = (r: Item): unknown => [r.x, r.y, r.theta, r.radius];
      const before = new Map((await items(text`AB`)).map((item) => [item.datum[ROW_FIELD], anchor(item)]));
      const after = await items(text`${big}A${small}B`);
      expect(after).toHaveLength(data.length * 2);
      for (const item of after) expect(anchor(item)).toEqual(before.get(item.datum[ROW_FIELD]));
    }
  });

  it('keeps the unstyled stack order when input, colour and text orders differ', async () => {
    const group = field('group', 'string');
    const caption = field('caption', 'string');
    const color = colorScale.categorical(group.discrete, { members: ['A', 'B', 'C'] });
    const data = [
      { amount: 4, group: 'B', caption: 'A' },
      { amount: 8, group: 'C', caption: 'C' },
      { amount: 20, group: 'A', caption: 'B' },
    ];
    const onBar = (labelText: Template): CompiledGrammar => compile({
      columns: [amount.continuous],
      axes: [{ field: amount, min: 0, max: 40 }],
      layers: [{ mark: 'bar', color, labelText }],
    }, data);
    const before = (await textSets(onBar(text`${caption}!`)))[0]!.items;
    const after = (await textSets(onBar(text`${big}${caption}${small}!`)))[0]!.items;
    expect(before.toSorted((a, b) => a.x - b.x).map((r) => r.datum[ROW_FIELD])).toEqual([2, 0, 1]);
    expect(after).toHaveLength(6);
    expectSameAnchors(before, after);
  });

  it('keeps empty end rows in a text-only scale and preserves the other rows’ anchors', async () => {
    const up = field('upValue', 'string');
    const down = field('downValue', 'string');
    const data = [
      { amount: 4, upValue: '', downValue: '' },
      { amount: 8, upValue: 'Loaded', downValue: ' crates' },
      { amount: 20, upValue: '', downValue: '' },
    ];
    const drawing = async (labelText: Template): Promise<{ items: Item[]; domain: number[] | undefined }> => {
      const c = compile({
        columns: [amount.continuous],
        axes: [{ field: amount, includeZero: false }],
        layers: [{ mark: 'text', labelText }],
      }, data);
      let domain: number[] | undefined;
      const { items } = (await textSets(c, (view) => {
        domain = (view.scale('x') as { domain: () => number[] }).domain();
      }))[0]!;
      return { items, domain };
    };
    const before = await drawing(text`${up}${down}`);
    const after = await drawing(text`${big}${up}${small}${down}`);
    expect(after.items.map((item) => [item.datum[ROW_FIELD], item.text])).toEqual([
      [0, ''], [1, 'Loaded'], [1, ' crates'], [2, ''],
    ]);
    expect(before.domain).toHaveLength(2);
    expect(after.domain).toEqual(before.domain);
    expectSameAnchors(before.items, after.items);
  });

  it('keeps the origin of a zero stack when the axis does not include zero', async () => {
    const group = field('group', 'string');
    const data = [{ amount: 4, group: 'A' }, { amount: 8, group: 'B' }, { amount: 20, group: 'C' }];
    for (const mark of ['text', 'bar'] as const) {
      const onStack = (labelText: Template): CompiledGrammar => compile({
        columns: [amount.continuous],
        axes: [{ field: amount, includeZero: false }],
        layers: [{ mark, stack: 'on', color: group.discrete, labelText }],
      }, data);
      const before = (await textSets(onStack(text`AB`)))[0]!.items;
      const after = (await textSets(onStack(text`${big}A${small}B`)))[0]!.items;
      expect(after).toHaveLength(6);
      expectSameAnchors(before, after);
    }
  });

  it('dims every run of an unselected mark', async () => {
    const group = field('group', 'string');
    const c = compile({
      columns: [group.discrete],
      layers: [{ mark: 'square', labelText: text`${big}A${small}B` }],
    }, [{ group: 'A' }, { group: 'B' }]);
    const [labels] = await textSets(c, async (view) => {
      await view.signal(SELECTED_SIGNAL, [0]).runAsync();
    });
    expect(labels!.items.map((item) => [item.datum[ROW_FIELD], item.opacity])).toEqual([
      [0, 1], [0, 1], [1, DIM_FACTOR], [1, DIM_FACTOR],
    ]);
  });

  it('draws no runs when mark labels are hidden', async () => {
    const c = compile({
      layers: [{ mark: 'square', labelText: text`${big}A${small}B`, labelStyle: { visible: false } }],
    }, rows);
    expect(await textSets(c)).toEqual([]);
  });

  it('draws a run that inherits continuous colour with the same fill as unstyled text', async () => {
    const color = colorScale.sequential(amount.continuous, { colors: ['#000000', '#ffffff'], min: 0, max: 40 });
    const withRamp = (labelText: Template): CompiledGrammar =>
      compile({ layers: [{ mark: 'text', color, labelText }] }, [{ amount: 10 }, { amount: 30 }]);
    const before = (await textSets(withRamp(text`${amount}%`)))[0]!.items;
    const after = (await textSets(withRamp(text`${big}${amount}${small}%`)))[0]!.items;
    const fills = before.map((item) => item.fill);
    expect(new Set(fills).size).toBe(2);
    expect(after.map((item) => item.fill)).toEqual([fills[0], small.style.color, fills[1], small.style.color]);
  });
});

describe('computed member order', () => {
  // Two rows per region: North sums highest, South has the highest single row.
  const sales: Row[] = [
    { region: 'East', fruit: 'Apple', units: 5 },
    { region: 'North', fruit: 'Apple', units: 20 },
    { region: 'South', fruit: 'Apple', units: 25 },
    { region: 'West', fruit: 'Apple', units: 1 },
    { region: 'East', fruit: 'Pear', units: 6 },
    { region: 'North', fruit: 'Pear', units: 20 },
    { region: 'South', fruit: 'Pear', units: 1 },
    { region: 'West', fruit: 'Pear', units: 1 },
  ];
  const ordered = (c: CompiledGrammar): unknown[] => {
    const rank = new Map(rowsOf(c).map((r) => [r['region'], r['__rfm_ord_region'] as number]));
    return [...rank.entries()].sort((a, b) => a[1] - b[1]).map(([k]) => k);
  };
  const byUnits = (headers: ChartDescription['headers'], rows: readonly Row[] = sales, orderRows?: readonly Row[]): CompiledGrammar =>
    compileGrammar({ id: 'test', ...regionByUnits, layers: [{ mark: 'bar' }], headers }, rows, { ...SIZE, orderRows });

  it('orders members by the sum of a field over their rows', () => {
    expect(ordered(byUnits([{ field: f.region, order: { by: f.units, direction: 'descending' } }]))).toEqual(['North', 'South', 'East', 'West']);
    expect(ordered(byUnits([{ field: f.region, order: { by: f.units.continuous } }]))).toEqual(['West', 'East', 'South', 'North']);
  });

  it('orders members with equal values by themselves, ascending unless told otherwise', () => {
    const rows = ['West', 'East', 'North', 'South'].map((region) => ({ region, fruit: 'Apple', units: region === 'North' ? 2 : 1 }));
    expect(ordered(byUnits([{ field: f.region, order: { by: f.units, direction: 'descending' } }], rows))).toEqual(['North', 'East', 'South', 'West']);
    expect(ordered(byUnits([{ field: f.region, order: { by: f.units, direction: 'descending', ties: 'descending' } }], rows))).toEqual(['North', 'West', 'South', 'East']);
    expect(ordered(byUnits([{ field: f.region, order: { by: f.units } }], rows))).toEqual(['East', 'South', 'West', 'North']);
  });

  it('orders by the minimum or maximum of a member rows', () => {
    expect(ordered(byUnits([{ field: f.region, order: { by: f.units, aggregate: 'max', direction: 'descending' } }]))).toEqual(['South', 'North', 'East', 'West']);
    expect(ordered(byUnits([{ field: f.region, order: { by: f.units, aggregate: 'min' } }]))).toEqual(['South', 'West', 'East', 'North']);
  });

  it('puts a member with no value last in either direction', () => {
    const rows = [...sales, { region: 'Central', fruit: 'Apple', units: null }];
    expect(ordered(byUnits([{ field: f.region, order: { by: f.units } }], rows)).at(-1)).toBe('Central');
    expect(ordered(byUnits([{ field: f.region, order: { by: f.units, direction: 'descending' } }], rows)).at(-1)).toBe('Central');
  });

  it('orders members by themselves, text ignoring accents and case, a null member last', () => {
    const rows = ['b', null, 'Sorgues', 'a', 'Sète', 'C', 'A'].map((region, i) => ({ region, units: i }));
    expect(ordered(byUnits([{ field: f.region, order: { by: 'member' } }], rows))).toEqual(['A', 'a', 'b', 'C', 'Sète', 'Sorgues', null]);
    expect(ordered(byUnits([{ field: f.region, order: { by: 'member', direction: 'descending' } }], rows))).toEqual(['Sorgues', 'Sète', 'C', 'b', 'a', 'A', null]);
  });

  it('orders text with aliases by its aliases', () => {
    const tier = field('region', 'string', { format: aliasFormat([['1', 'Gold'], ['2', 'Bronze'], ['3', 'Silver']], formats.text) });
    const rows = ['1', '2', '3'].map((region, i) => ({ region, units: i }));
    const chart = (order: HeaderDescription['order']): CompiledGrammar =>
      compileGrammar({ id: 'test', rows: [tier.discrete], columns: [f.units.continuous], layers: [{ mark: 'bar' }], headers: [{ field: tier, order }] }, rows, SIZE);
    expect(ordered(chart({ by: 'member' }))).toEqual(['2', '1', '3']);
    expect(ordered(chart({ by: 'member', direction: 'descending' }))).toEqual(['3', '1', '2']);
  });

  it('takes the order from all the rows when only some are drawn', () => {
    const drawn = sales.filter((r) => r['fruit'] === 'Apple');
    const order: ChartDescription['headers'] = [{ field: f.region, order: { by: f.units, direction: 'descending' } }];
    expect(ordered(byUnits(order, drawn))).toEqual(['South', 'North', 'East', 'West']);
    expect(ordered(byUnits(order, drawn, sales))).toEqual(['North', 'South', 'East', 'West']);
  });

  it('orders a nested field within each member of the field before it', () => {
    const rows: Row[] = [
      { half: 'H1', region: 'East', units: 1 },
      { half: 'H1', region: 'West', units: 9 },
      { half: 'H1', region: 'North', units: 5 },
      { half: 'H2', region: 'East', units: 7 },
      { half: 'H2', region: 'West', units: 2 },
      { half: 'H2', region: 'North', units: 4 },
    ];
    const chart = (nested: boolean, data: readonly Row[] = rows, ties?: 'descending'): CompiledGrammar =>
      compile({ rows: [f.half.discrete, f.region.discrete], columns: [f.units.continuous], layers: [{ mark: 'bar' }], headers: [{ field: f.region, order: { by: f.units, direction: 'descending', nested, ties } }] }, data);
    expect((chart(true).structure.headers.rows.at(-1)?.members ?? []).map((m) => m.label)).toEqual(['West', 'North', 'East', 'East', 'North', 'West']);
    // Over the whole chart (East 8, West 11, North 9), on a band both halves share.
    expect(ordered(chart(false))).toEqual(['West', 'North', 'East']);
    // Within a half, equal values are ordered by the members themselves.
    const tied = rows.map((r) => (r['half'] === 'H2' ? { ...r, units: 3 } : r));
    expect((chart(true, tied).structure.headers.rows.at(-1)?.members ?? []).map((m) => m.label)).toEqual(['West', 'North', 'East', 'East', 'North', 'West']);
    expect((chart(true, tied, 'descending').structure.headers.rows.at(-1)?.members ?? []).map((m) => m.label)).toEqual(['West', 'North', 'East', 'West', 'North', 'East']);
  });

  it('orders ties within each member of an outer field whose list places the others', () => {
    const units: Record<string, number[]> = { H1: [1, 9, 5], H2: [3, 3, 3], H3: [7, 2, 4] };
    const rows: Row[] = Object.entries(units).flatMap(([half, [east, west, north]]) => [
      { half, region: 'East', units: east },
      { half, region: 'West', units: west },
      { half, region: 'North', units: north },
    ]);
    const labels = (ties?: 'descending'): string[][] =>
      compile(
        {
          rows: [f.half.discrete, f.region.discrete],
          columns: [f.units.continuous],
          layers: [{ mark: 'bar' }],
          headers: [
            { field: f.half, order: { first: ['H3'], last: ['H1'] } },
            { field: f.region, order: { by: f.units, direction: 'descending', nested: true, ties } },
          ],
        },
        rows,
      ).structure.headers.rows.map((h) => h.members.map((m) => m.label));
    expect(labels('descending')).toEqual([
      ['H3', 'H2', 'H1'],
      ['East', 'North', 'West', 'West', 'North', 'East', 'West', 'North', 'East'],
    ]);
    expect(labels()[1]?.slice(3, 6)).toEqual(['East', 'North', 'West']);
  });

  it('numbers a scrolling table row headers in the computed order', () => {
    const desc: ChartDescription = { id: 'test', ...regionByUnits, layers: [{ mark: 'bar' }], headers: [{ field: f.region, order: { by: f.units, direction: 'descending' } }] };
    expect([...rowHeaders(sales, [f.region], desc).of]).toEqual([2, 0, 1, 3, 2, 0, 1, 3]);
  });

  it('orders members over the rows of several levels of detail', () => {
    // The query's rows by region alone, then by region and fruit. A measure is null on the rows of
    // a level that does not return it, and the order must not come from each member's first row.
    const day = (d: number): Date => new Date(Date.UTC(2024, 0, d));
    const rows: Row[] = [
      { region: 'South', fruit: null, coarse: 2, fine: null, both: 5, tied: 0.5, on: null, buyer: null },
      { region: 'North', fruit: null, coarse: 1, fine: null, both: 9, tied: 0.75, on: null, buyer: null },
      { region: 'East', fruit: null, coarse: 3, fine: null, both: 3, tied: 0.5, on: null, buyer: null },
      { region: 'South', fruit: 'Apple', coarse: null, fine: 1, both: 1, tied: 0.375, on: day(6), buyer: 'Joe' },
      { region: 'South', fruit: 'Pear', coarse: null, fine: 4, both: 4, tied: 0.125, on: day(2), buyer: 'Zoe' },
      { region: 'North', fruit: 'Apple', coarse: null, fine: 3, both: 9, tied: 0.75, on: day(4), buyer: 'Lee' },
      { region: 'East', fruit: 'Apple', coarse: null, fine: 2, both: 1, tied: 0.25, on: day(5), buyer: 'Kim' },
      { region: 'East', fruit: 'Pear', coarse: null, fine: 2, both: 2, tied: 0.25, on: day(9), buyer: 'Ann' },
    ];
    const by = (name: string, type: 'number' | 'date' | 'string', order: { aggregate?: 'min' | 'max'; direction?: 'descending' } = {}): unknown[] =>
      ordered(byUnits([{ field: f.region, order: { by: field(name, type), ...order } }], rows));
    expect(by('coarse', 'number')).toEqual(['North', 'South', 'East']);
    expect(by('fine', 'number', { direction: 'descending' })).toEqual(['South', 'East', 'North']);
    expect(by('both', 'number', { direction: 'descending' })).toEqual(['North', 'South', 'East']);
    // South and East have equal sums over both levels: by name.
    expect(by('tied', 'number', { direction: 'descending' })).toEqual(['North', 'East', 'South']);
    expect(by('on', 'date', { aggregate: 'min' })).toEqual(['South', 'North', 'East']);
    expect(by('on', 'date', { aggregate: 'max', direction: 'descending' })).toEqual(['East', 'South', 'North']);
    expect(by('buyer', 'string', { aggregate: 'min' })).toEqual(['East', 'South', 'North']);
    expect(by('buyer', 'string', { aggregate: 'max', direction: 'descending' })).toEqual(['South', 'North', 'East']);
  });
});

describe('stacking', () => {
  const stacked = (layer: Partial<LayerDescription>): J =>
    firstMarkUnit(compile({ columns: [f.region.discrete], rows: [f.units.continuous], layers: [{ mark: 'bar', color: scales.fruitColors, ...layer }] }, firstMonth));

  it('stacks bars from zero by default, and can turn stacking off or normalize to percent', () => {
    expect(enc(stacked({}), 'y')['stack']).toBe('zero');
    expect(enc(stacked({ stack: 'off' }), 'y')['stack']).toBeNull();
    expect(enc(stacked({ stack: 'percent' }), 'y')['stack']).toBe('normalize');
  });

  it('does not stack lines or circles by default', () => {
    const line = firstMarkUnit(compile({ columns: [f.month.continuous], rows: [f.units.continuous], layers: [{ mark: 'line', color: f.region.discrete }] }, byMonthRegion));
    expect(enc(line, 'y')['stack']).toBeNull();
  });

  it('orders the stack by the color scale (first member at zero) or by the data', () => {
    const byColor = compile({ columns: [f.region.discrete], rows: [f.units.continuous], layers: [{ mark: 'bar', color: colorScale.categorical(f.fruit.discrete, { members: ['plum', 'apple', 'pear'] }) }] }, firstMonth);
    const north = rowsOf(byColor).filter((r) => r['region'] === 'North');
    const rank = (fruit: string): number => north.find((r) => r['fruit'] === fruit)?.['__rfm_order_0'] as number;
    expect(rank('plum')).toBeLessThan(rank('apple'));
    expect(rank('apple')).toBeLessThan(rank('pear'));
    const byData = compile({ columns: [f.region.discrete], rows: [f.units.continuous], layers: [{ mark: 'bar', color: scales.fruitColors, stackOrder: 'data' }] }, firstMonth);
    expect(rowsOf(byData).map((r) => r['__rfm_order_0'])).toEqual(rowsOf(byData).map((r) => r[ROW_FIELD]));
  });

  it('gives an area one order value per series, so each series draws as one path', () => {
    const c = compile({ columns: [f.month.continuous], rows: [f.units.continuous], layers: [{ mark: 'area', color: scales.fruitColors }] }, orchard.filter((r) => r['region'] === 'North'));
    const byFruit = new Map<unknown, Set<unknown>>();
    for (const r of rowsOf(c)) byFruit.set(r['fruit'], (byFruit.get(r['fruit']) ?? new Set()).add(r['__rfm_order_0']));
    expect([...byFruit.entries()].map(([k, v]) => [k, [...v]])).toEqual([
      ['apple', [0]],
      ['pear', [1]],
      ['plum', [2]],
    ]);
  });

  it('centres labels in stacked segments, and puts them at the end of unsplit bars', () => {
    const split = compile({ columns: [f.region.discrete], rows: [f.units.continuous], layers: [{ mark: 'bar', color: scales.fruitColors, label: f.units.continuous }] }, firstMonth);
    expect(markProps(unitsOf(split.spec).find((u) => markOf(u) === 'text') as J)).toMatchObject({ align: 'center', baseline: 'middle' });
    const whole = compile({ ...regionByUnits, layers: [{ mark: 'bar', label: f.units.continuous }] });
    const label = unitsOf(whole.spec).find((u) => markOf(u) === 'text') as J;
    expect(markProps(label)).toMatchObject({ align: 'left', baseline: 'middle', dx: 3 });
    expect(enc(label, 'x')['stack']).toBeNull();
    // A measure on Detail does not split the bar.
    const measured = compile({ ...regionByUnits, layers: [{ mark: 'bar', detail: f.revenue.continuous, label: f.units.continuous }] });
    expect(markProps(unitsOf(measured.spec).find((u) => markOf(u) === 'text') as J)).toMatchObject({ align: 'left', baseline: 'middle', dx: 3 });
  });

  it('draws labels opaque over a transparent mark, dimming them only with the selection', () => {
    const c = compile({ ...regionByUnits, layers: [{ mark: 'circle', opacity: 0, label: f.units.continuous }] });
    expect(enc(firstMarkUnit(c), 'opacity')).toMatchObject({ condition: { value: 0 }, value: 0 });
    const label = unitsOf(c.spec).find((u) => markOf(u) === 'text') as J;
    expect(enc(label, 'opacity')).toMatchObject({ condition: { value: 1 }, value: DIM_FACTOR });
  });

  it('keeps hidden label fields bound and reported without drawing them', () => {
    const c = compile({ ...regionByUnits, layers: [{ mark: 'bar', label: f.units.continuous, labelStyle: { visible: false } }] });
    expect(unitsOf(c.spec).some((u) => markOf(u) === 'text')).toBe(false);
    expect(c.structure.layers[0]?.encodings).toContainEqual({ channel: 'label', field: 'units', kind: 'continuous' });
  });
});

describe('rows and columns shelves', () => {
  it('turns an outer discrete field into a facet in the order of its header', () => {
    const c = compileCase('facet-columns');
    expect(spec(c)['facet']).toMatchObject({ column: { field: 'region', type: 'nominal', sort: { field: '__rfm_ord_region', op: 'min' } } });
    expect(c.layout).toMatchObject({ composite: true, columns: 5, rows: 1 });
  });

  it('keeps an empty member of a facet with showEmpty: a placeholder row and a layer that keeps it', () => {
    const c = compileCase('facet-columns');
    expect(rowsOf(c).filter((r) => r[PLACEHOLDER_FIELD] === true).map((r) => r['region'])).toEqual(['Central']);
    const inner = (spec(c)['spec'] as J)['layer'] as J[];
    expect(inner.at(-1)).toMatchObject({ name: KEEPER_MARK, mark: { type: 'text', text: '' } });
    const drawn = unitsOf(c.spec).filter((u) => u['name'] !== KEEPER_MARK);
    for (const u of drawn) expect(u['transform']).toEqual([{ filter: `datum.${PLACEHOLDER_FIELD} !== true` }]);
  });

  it('gives an empty member of a band axis its header through an explicit domain', () => {
    const c = compile({ columns: [f.region.discrete], rows: [f.units.continuous], layers: [{ mark: 'bar' }], headers: [{ field: f.region, order: ['Central', 'North', 'South', 'East', 'West'], showEmpty: true }] });
    expect(enc(firstMarkUnit(c), 'x')['scale']).toEqual({ domain: ['Central', 'North', 'South', 'East', 'West'] });
  });

  it('requires an explicit order to show empty members', () => {
    expect(() => compile({ columns: [f.region.discrete], rows: [f.units.continuous], layers: [{ mark: 'bar' }], headers: [{ field: f.region, showEmpty: true }] })).toThrow(/showEmpty needs an explicit member order/);
  });

  it('orders headers by a given list, then any other members in data order', () => {
    const c = compile({ ...regionByUnits, layers: [{ mark: 'bar' }], headers: [{ field: f.region, order: ['West', 'East'] }] });
    const ord = new Map(rowsOf(c).map((r) => [r['region'], r['__rfm_ord_region']]));
    expect([...ord.entries()].sort((a, b) => (a[1] as number) - (b[1] as number)).map(([k]) => k)).toEqual(['West', 'East', 'North', 'South']);
    expect(enc(firstMarkUnit(c), 'y')['sort']).toEqual({ field: '__rfm_ord_region', op: 'min' });
  });

  it('places the members a list leaves out between its first and last members', () => {
    const order = (first?: string[]): string[] => {
      const c = compile({ ...regionByUnits, layers: [{ mark: 'bar' }], headers: [{ field: f.region, order: { first, last: ['North'] } }] });
      const ord = new Map(rowsOf(c).map((r) => [r['region'], r['__rfm_ord_region']]));
      return [...ord.entries()].sort((a, b) => (a[1] as number) - (b[1] as number)).map(([k]) => k as string);
    };
    expect(order(['West'])).toEqual(['West', 'South', 'East', 'North']);
    expect(order()).toEqual(['South', 'East', 'West', 'North']);
  });

  it('draws nested header fields on one shelf as one band per field, outer members spanning their inner ones', () => {
    const c = compileCase('nested-headers-rows');
    expect(c.warnings).toEqual([]);
    const span = (value: string, start: number, end: number): J => ({ value, label: value, start, end });
    expect(c.structure.headers.rows).toEqual([
      { field: 'half', visible: true, members: [span('H1', 0, 3), span('H2', 4, 7)] },
      { field: 'region', visible: true, members: ['North', 'South', 'East', 'West', 'North', 'South', 'East', 'West'].map((r, i) => span(r, i, i)) },
    ]);
    expect(c.structure.headers.columns).toEqual([]);
    // Bands to the left of the facet; the facet splits by the combination's rank and draws no header itself.
    // Each band's field label sits above it, in a strip of its own since no column band is there to hold it.
    const top = spec(c);
    const [half, region, stack] = top['hconcat'] as J[];
    expect([half, region].map((u) => (u?.['layer'] as J[]).map((l) => l['name']))).toEqual([
      ['rfm_header_rows_half_box', 'rfm_header_rows_half', 'rfm_header_label_rows_half'],
      ['rfm_header_rows_region_box', 'rfm_header_rows_region', 'rfm_header_label_rows_region'],
    ]);
    expect([half, region].map((u) => (((u?.['layer'] as J[])[2]?.['data'] as J)['values'] as J[])[0]?.['label'])).toEqual(['Half', 'Region']);
    const [strip, body] = stack?.['vconcat'] as J[];
    expect(strip).toMatchObject({ name: 'rfm_header_strip', height: 20 });
    expect(body).toMatchObject({ bounds: 'flush', spacing: 0, facet: { row: { field: '__rfm_hdr_rows', type: 'ordinal', header: { labels: false, title: null } } } });
    expect(rowsOf(c).map((r) => r['__rfm_hdr_rows'])).toEqual(rowsOf(c).map((r) => (r['half'] === 'H1' ? 0 : 4) + ['North', 'South', 'East', 'West'].indexOf(String(r['region']))));
    // The cells lie flush, and the outer band's boxes span the cells of their inner members exactly.
    const cellH = c.layout.cell?.height ?? 0;
    expect((half?.['data'] as J)['values']).toEqual([
      expect.objectContaining({ label: 'H1', from: 0, to: 4 * cellH }),
      expect.objectContaining({ label: 'H2', from: 4 * cellH, to: 8 * cellH }),
    ]);
  });

  it('puts column header bands above the cells, keeps header order, and draws no band for a hidden level', () => {
    const desc: Omit<ChartDescription, 'id'> = {
      columns: [f.half.discrete, f.region.discrete, f.fruit.discrete],
      rows: [f.units.continuous],
      layers: [{ mark: 'bar' }],
      headers: [{ field: f.half, visible: false }, { field: f.region, order: ['West', 'East', 'South', 'North'] }],
    };
    const c = compile(desc, orchard);
    expect(c.structure.headers.columns.map((l) => [l.field, l.visible, l.members.map((m) => m.label).join(' ')])).toEqual([
      ['half', false, 'H1 H2'],
      ['region', true, 'West East South North West East South North'],
    ]);
    const [band, body] = spec(c)['vconcat'] as J[];
    expect((band?.['layer'] as J[])[0]?.['name']).toBe('rfm_header_columns_region_box');
    expect(body).toMatchObject({ bounds: 'flush', facet: { column: { field: '__rfm_hdr_columns', header: { labels: false } } } });
  });

  it('draws each nested column header level at the height it stores, and the cells below all of them', () => {
    const levels = (headers: ChartDescription['headers']): { bands: number[]; cell: number } => {
      const c = compile({ columns: [f.half.discrete, f.region.discrete, f.fruit.discrete], rows: [f.units.continuous], layers: [{ mark: 'bar' }], headers }, orchard);
      const parts = spec(c)['vconcat'] as J[];
      const body = parts.at(-1) as J;
      return { bands: parts.slice(0, -1).map((u) => u['height'] as number), cell: ((body['spec'] as J)['height'] as number) };
    };
    const plain = levels([]);
    expect(plain.bands).toEqual([20, 20]);
    const stored = levels([{ field: f.half, height: 32 }, { field: f.region, height: 24 }]);
    expect(stored.bands).toEqual([32, 24]);
    expect(plain.cell - stored.cell).toBe(16);
    expect(compile({ columns: [f.half.discrete, f.region.discrete, f.fruit.discrete], rows: [f.units.continuous], layers: [{ mark: 'bar' }], headers: [{ field: f.half, height: 32 }] }, orchard).structure.headers.columns[0]?.height).toBe(32);
  });

  it('draws each nested row header level at the width it stores, and at least 80 px where it stores none', () => {
    const widths = (headers: ChartDescription['headers']): number[] => {
      const c = compile({ rows: [f.half.discrete, f.region.discrete, f.fruit.discrete], columns: [f.units.continuous], layers: [{ mark: 'bar' }], headers }, orchard);
      return (spec(c)['hconcat'] as J[]).slice(0, -1).map((u) => u['width'] as number);
    };
    expect(widths([])).toEqual([80, 80]);
    expect(widths([{ field: f.half, width: 96 }])).toEqual([96, 80]);
    expect(widths([{ field: f.half, width: 40 }, { field: f.region, width: 200 }])).toEqual([40, 200]);
  });

  it('draws one row per combination present when the inner members differ between outer members, the bar its share of the row', () => {
    const group = field('group', 'string');
    const item = field('item', 'string');
    const value = field('value', 'number');
    const data = [
      { group: 'A', item: '', value: 5 },
      { group: 'B', item: 'b1', value: 3 },
      { group: 'B', item: 'b2', value: 4 },
      { group: 'B', item: 'b3', value: 2 },
      { group: 'C', item: '', value: 6 },
    ];
    const c = compile({ rows: [group.discrete, item.discrete], columns: [value.continuous], layers: [{ mark: 'bar', band: 0.75 }] }, data);
    expect(c.layout.rows).toBe(5);
    expect(c.structure.headers.rows.map((l) => [l.field, l.members.map((m) => `${m.label}:${m.start}-${m.end}`).join(' ')])).toEqual([
      ['group', 'A:0-0 B:1-3 C:4-4'],
      ['item', ':0-0 b1:1-1 b2:2-2 b3:3-3 :4-4'],
    ]);
    const bar = firstMarkUnit(c, 'bar');
    expect((bar['encoding'] as J)['y']).toBeUndefined();
    expect(markProps(bar)['height']).toEqual({ band: 0.75 });
    // Every combination present (a full cross product): the band scale stays, shared by the cells.
    const full = compile({ rows: [group.discrete, item.discrete], columns: [value.continuous], layers: [{ mark: 'bar', band: 0.75 }] }, data.slice(1, 4));
    expect(full.layout.rows).toBe(1);
    expect(enc(firstMarkUnit(full, 'bar'), 'y')['field']).toBe('item');
  });

  describe('a nested shelf whose pairs are not a cross product, in a chart with no axis', () => {
    const group = field('group', 'string');
    const item = field('item', 'string');
    const kind = field('kind', 'string');
    const part = field('part', 'string');
    const value = field('value', 'number');
    const data = [
      { group: 'A', item: 'a1', kind: 'x', part: 'p1', value: 5 },
      { group: 'B', item: 'b1', kind: 'x', part: 'p2', value: 3 },
      { group: 'B', item: 'b2', kind: 'y', part: 'p3', value: 4 },
      { group: 'C', item: 'c1', kind: 'y', part: 'p3', value: 6 },
    ];
    const rows = [group.discrete, item.discrete];
    const headers = (c: CompiledGrammar, shelf: 'rows' | 'columns'): string[] => c.structure.headers[shelf].map((l) => l.members.map((m) => m.label).join(' '));

    it('draws a text table one row per pair present, each label centred in its row', () => {
      const c = compile({ rows, columns: [kind.discrete], layers: [{ mark: 'text', label: value.continuous }] }, data);
      expect(c.layout.rows).toBe(4);
      expect(headers(c, 'rows')).toEqual(['A B C', 'a1 b1 b2 c1']);
      const label = firstMarkUnit(c, 'text');
      expect((label['encoding'] as J)['y']).toBeUndefined();
      expect(enc(label, 'x')['field']).toBe('kind');
    });

    it('labels nested column fields once above their bands, as Tableau writes it, unless the cells draw the innermost', () => {
      const nested = (d: readonly Row[]): J => spec(compile({ rows: [kind.discrete], columns: rows, layers: [{ mark: 'text', label: value.continuous }] }, d));
      const [label, outer, inner] = nested(data)['vconcat'] as J[];
      expect(label).toMatchObject({ name: 'rfm_header_label_columns_group_item', height: 20, data: { values: [{ label: 'group / item' }] } });
      expect([outer, inner].map((u) => (u?.['layer'] as J[])[1]?.['name'])).toEqual(['rfm_header_columns_group', 'rfm_header_columns_item']);
      // Every pair present: the innermost field is the cells' band, its axis title its label.
      const full = data.flatMap((r) => ['a1', 'b1'].map((i) => ({ ...r, item: i })));
      expect(JSON.stringify(nested(full))).not.toContain('rfm_header_label_columns');
    });

    it('fills each pair of a heat map with its square, and nests both shelves of a grid', () => {
      const heat = firstMarkUnit(compile({ rows, columns: [kind.discrete], layers: [{ mark: 'square' }] }, data));
      expect(markOf(heat)).toBe('rect');
      expect((heat['encoding'] as J)['y']).toBeUndefined();
      const grid = compile({ rows, columns: [kind.discrete, part.discrete], layers: [{ mark: 'square' }] }, data);
      expect([grid.layout.rows, grid.layout.columns]).toEqual([4, 3]);
      expect(headers(grid, 'columns')).toEqual(['x y', 'p1 p2 p3']);
      const cell = firstMarkUnit(grid);
      expect(markOf(cell)).toBe('rect');
      expect(Object.keys(cell['encoding'] as J).filter((k) => k === 'x' || k === 'y')).toEqual([]);
    });

    it('keeps the shared band where every pair is present, or where empty members are shown', () => {
      const full = compile({ rows, columns: [kind.discrete], layers: [{ mark: 'text', label: value.continuous }] }, data.slice(1, 3));
      expect(full.layout.rows).toBe(1);
      expect(enc(firstMarkUnit(full, 'text'), 'y')['field']).toBe('item');
      const shown = compile(
        { rows, columns: [kind.discrete], layers: [{ mark: 'text', label: value.continuous }], headers: [{ field: item, order: ['a1', 'b1', 'b2', 'c1'], showEmpty: true }] },
        data,
      );
      expect(shown.layout.rows).toBe(3);
      expect(enc(firstMarkUnit(shown, 'text'), 'y')['field']).toBe('item');
    });
  });

  it('draws a single header field per shelf with the facet header, as before', () => {
    const c = compileCase('nested-headers');
    expect(c.structure.headers.rows).toEqual([{ field: 'half', visible: true, members: [{ value: 'H1', label: 'H1', start: 0, end: 0 }, { value: 'H2', label: 'H2', start: 1, end: 1 }] }]);
    expect(spec(c)['hconcat']).toBeUndefined();
    expect(spec(c)['bounds']).toBeUndefined();
  });

  it('writes column header labels just above the panes, and leaves row headers and turned labels as they were', () => {
    const c = compileCase('facet-columns');
    const header = ((spec(c)['facet'] as J)['column'] as J)['header'] as J;
    expect(header).toMatchObject({ labelBaseline: 'top', labelPadding: 0, labelAngle: 0 });
    const rows = compile({ rows: [f.region.discrete, f.units.continuous], columns: [f.month.continuous], layers: [{ mark: 'line' }] }, byMonthRegion);
    const rowHeader = ((spec(rows)['facet'] as J)['row'] as J)['header'] as J;
    expect(rowHeader['labelBaseline']).toBeUndefined();
    expect(rowHeader['labelPadding']).toBeUndefined();
    const turned = compile({ columns: [f.region.discrete, f.month.continuous], rows: [f.units.continuous], layers: [{ mark: 'line' }], headers: [{ field: f.region, labelAngle: -90 }] }, byMonthRegion);
    const turnedHeader = ((spec(turned)['facet'] as J)['column'] as J)['header'] as J;
    expect(turnedHeader['labelAngle']).toBe(-90);
    expect(turnedHeader['labelBaseline']).toBeUndefined();
    expect(spec(turned)['padding']).toBe(spec(rows)['padding']);
  });

  it('keeps the room above an untitled column header as the view top padding, so its band is 20 px', () => {
    const titled = spec(compileCase('facet-columns'));
    const untitled = spec(compile({ columns: [f.region.discrete, f.month.continuous], rows: [f.units.continuous], layers: [{ mark: 'line' }], headers: [{ field: f.region, title: null }] }, byMonthRegion));
    expect(((untitled['facet'] as J)['column'] as J)['header']).toMatchObject({ labelBaseline: 'top', labelPadding: 3 });
    const side = titled['padding'] as number;
    expect(untitled['padding']).toEqual({ top: side + 6, left: side, right: side, bottom: side });
  });

  it('resolves an independent axis per pane', () => {
    expect(spec(compileCase('facet-rows-independent'))['resolve']).toEqual({ scale: { x: 'independent' } });
  });

  it('draws several continuous fields on one shelf as side-by-side panes with their own axes and marks', () => {
    const v = compileCase('panes-per-measure');
    expect((spec(v)['vconcat'] as J[]).map((p) => markOf(unitsOf(p)[0] as J))).toEqual(['bar', 'line']);
    expect(spec(v)['resolve']).toEqual({ scale: { x: 'shared' } });
    expect(v.layout).toMatchObject({ rows: 2, columns: 1 });
    const h = compileCase('panes-across');
    expect((spec(h)['hconcat'] as J[]).map((p) => enc(unitsOf(p)[0] as J, 'x')['field'])).toEqual(['units', 'revenue']);
    expect(spec(h)['resolve']).toEqual({ scale: { y: 'shared' } });
  });

  it('rejects a grid of several continuous fields on both shelves', () => {
    expect(() => compile({ rows: [f.units.continuous, f.cost.continuous], columns: [f.revenue.continuous, f.target.continuous], layers: [{ mark: 'circle' }] })).toThrow(/not supported yet/);
  });

  it('puts a dual axis in one pane with independent scales and the secondary axis opposite', () => {
    const c = compileCase('dual-axis');
    expect(spec(c)['resolve']).toEqual({ scale: { y: 'independent' }, axis: { y: 'independent' } });
    const [primary, secondary] = spec(c)['layer'] as J[];
    expect(markOf(((primary as J)['layer'] as J[])[0] as J)).toBe('bar');
    const line = ((secondary as J)['layer'] as J[])[0] as J;
    expect(markOf(line)).toBe('line');
    expect(enc(line, 'y')).toMatchObject({ field: 'revenue', axis: { orient: 'right' } });
  });

  it('shares the scale of a synchronized dual axis', () => {
    expect(spec(compileCase('dual-axis-synchronized'))['resolve']).toEqual({ scale: { y: 'shared' }, axis: { y: 'independent' } });
  });

  it('folds Measure Values into one name and one value field per row and measure', () => {
    const mv = measureValues(f.units, f.target);
    const c = compile({ columns: [f.region.discrete], rows: [mv.values.continuous], layers: [{ mark: 'bar', color: mv.names.discrete, stack: 'off' }] });
    expect(rowsOf(c)).toHaveLength(byRegion.length * 2);
    expect(rowsOf(c).slice(0, 2).map((r) => [r[MEASURE_NAMES], r[MEASURE_VALUES]])).toEqual([
      ['Units', 171],
      ['Target', 150],
    ]);
    expect(enc(firstMarkUnit(c), 'y')['field']).toBe(MEASURE_VALUES);
  });

  it('builds per-measure marks cards: a layer with a measure only draws that measure', () => {
    const c = compile({ rows: [dualAxis(f.units.continuous, f.revenue.continuous)], columns: [f.region.discrete], layers: [{ mark: 'bar', measure: f.units }, { mark: 'circle', measure: f.revenue }] });
    expect(c.structure.panes[0]?.marks.map((m) => [m.mark, m.secondary])).toEqual([
      ['bar', false],
      ['circle', true],
    ]);
    expect(() => compile({ ...regionByUnits, layers: [{ mark: 'bar' }, { mark: 'line', measure: f.cost }] })).toThrow(/draws no pane/);
  });

  it('labels each layer of a dual axis in the number format of its own measure', () => {
    const c = compile({
      rows: [dualAxis(f.units.continuous, f.revenue.continuous)],
      columns: [f.region.discrete],
      layers: [
        { mark: 'bar', measure: f.units, label: f.units.continuous },
        { mark: 'circle', measure: f.revenue, label: f.revenue.continuous },
      ],
    });
    const north = rowsOf(c).filter((r) => r['region'] === 'North');
    const labels = north.flatMap((r) => Object.entries(r).filter(([k, v]) => k.startsWith('__rfm_label_') && typeof v === 'string' && v !== '').map(([, v]) => v));
    expect(labels.sort()).toEqual(['$289', '171']);
  });

  it('takes the members of a layer scale from the rows the layer draws, not rows where its measure is null', () => {
    // A dual axis whose two measures come at different grains: the colored bars' rows have no line value and
    // the line's rows have no color and no bar value, as when a query unions two levels of detail.
    const rows: Row[] = [
      ...byRegion.map((r) => ({ region: r['region'], fruit: 'apple', units: r['units'], revenue: null })),
      ...byRegion.map((r) => ({ region: r['region'], fruit: null, units: null, revenue: r['revenue'] })),
    ];
    const c = compile(
      { columns: [f.region.discrete], rows: [dualAxis(f.units.continuous, f.revenue.continuous)], layers: [{ mark: 'bar', measure: f.units, color: f.fruit.discrete }, { mark: 'line', measure: f.revenue }] },
      rows,
    );
    const units = unitsOf(c.spec);
    expect(enc(units.find((u) => markOf(u) === 'bar') as J, 'color')['scale']).toMatchObject({ domain: ['apple'] });
    expect(markProps(units.find((u) => markOf(u) === 'line') as J)).toMatchObject({ invalid: 'filter' });
  });

  it('draws each layer from the rows of its own grain, and breaks a line at a null of its own grain', () => {
    // As the query returns a union of grains: the line's rows (grain 2) include a true null, which must
    // break the line, and are not to be confused with the bars' rows (grain 1), which have no line value.
    const grain = field('@grain', 'number');
    const rows: Row[] = [
      ...byRegion.map((r) => ({ '@grain': 1, region: r['region'], fruit: 'apple', units: r['units'], revenue: null })),
      ...byRegion.map((r, i) => ({ '@grain': 2, region: r['region'], fruit: null, units: null, revenue: i === 1 ? null : r['revenue'] })),
    ];
    const desc: Omit<ChartDescription, 'id'> = {
      grain,
      columns: [f.region.discrete],
      rows: [dualAxis(f.units.continuous, f.revenue.continuous)],
      layers: [
        { mark: 'bar', measure: f.units, color: f.fruit.discrete, grain: 1 },
        { mark: 'line', measure: f.revenue, grain: 2 },
      ],
    };
    const units = unitsOf(compile(desc, rows).spec);
    const bar = units.find((u) => markOf(u) === 'bar') as J;
    const line = units.find((u) => markOf(u) === 'line') as J;
    expect(bar['transform']).toEqual([{ filter: 'datum["@grain"] === 1' }]);
    expect(line['transform']).toEqual([{ filter: 'datum["@grain"] === 2' }]);
    expect(markProps(line)).toMatchObject({ invalid: 'break-paths-filter-domains' });
    expect(enc(bar, 'color')['scale']).toMatchObject({ domain: ['apple'] });
    expect(() => compile({ ...desc, layers: [{ mark: 'bar', measure: f.units, grain: 1 }, { mark: 'line', measure: f.revenue }] }, rows)).toThrow(/names the grain/);
    expect(() => compile({ ...regionByUnits, layers: [{ mark: 'bar', grain: 1 }] })).toThrow(/needs the chart's grain column/);
  });

  it('reads unpivoted Measure Values by member key, titles them and orders them by member', () => {
    const names = field('measureNames', 'string');
    const values = field('measureValues', 'number');
    const mv = unpivotedMeasures(names, values, [
      { key: 'avg:b', title: 'B', format: formats.currency },
      { key: 'avg:a', title: 'A' },
    ]);
    const rows: Row[] = [
      { region: 'north', measureNames: 'avg:a', measureValues: 1 },
      { region: 'north', measureNames: 'avg:b', measureValues: 2.5 },
    ];
    const c = compile({ rows: [f.region.discrete], columns: [mv.names.discrete], layers: [{ mark: 'text', label: mv.values.discrete }] }, rows);
    expect(rowsOf(c).map((r) => [r[MEASURE_NAMES], r[MEASURE_VALUES]])).toEqual([
      ['A', 1],
      ['B', 2.5],
    ]);
    // Each value shows in its member's format, or, for a member with none, in the automatic format of
    // all the values of Measure Values as real numbers; members are in member order, not the data's.
    const labels = rowsOf(c).map((r) => r['__rfm_label_0']);
    expect(labels).toEqual(['1.000', '$3']);
    expect(rowsOf(c).map((r) => r['__rfm_ord__Measure_Names'])).toEqual([1, 0]);
    expect(enc(firstMarkUnit(c), 'x')['sort']).toMatchObject({ field: '__rfm_ord__Measure_Names' });
    expect(() => compile({ columns: [mv.names.discrete], layers: [{ mark: 'text', label: mv.values.discrete }] }, [{ measureNames: 'avg:c', measureValues: 1 }])).toThrow(/no member of Measure Values has the key "avg:c"/);
  });

  it('does not split a line by Measure Names on Detail, and still reports the binding', () => {
    const mv = unpivotedMeasures(field('measureNames', 'string'), field('measureValues', 'number'), [
      { key: 'one', title: 'one' },
      { key: 'zero', title: 'zero' },
    ]);
    const c = compile({ rows: [mv.values.continuous], layers: [{ mark: 'line', detail: mv.names.discrete }] }, [
      { measureNames: 'one', measureValues: 1 },
      { measureNames: 'zero', measureValues: 0 },
    ]);
    expect((firstMarkUnit(c)['encoding'] as J)['detail']).toBeUndefined();
    expect(c.structure.layers[0]?.encodings).toContainEqual(expect.objectContaining({ channel: 'detail', field: MEASURE_NAMES }));
  });

  it('joins a line through the members of Measure Names on Path, in member order, per member of its Detail', () => {
    const mv = unpivotedMeasures(field('measureNames', 'string'), field('measureValues', 'number'), [
      { key: 'y2', title: 'Second' },
      { key: 'y1', title: 'First' },
    ]);
    const rows: Row[] = ['north', 'south'].flatMap((region) => [
      { region, measureNames: 'y1', measureValues: 1 },
      { region, measureNames: 'y2', measureValues: 2 },
    ]);
    const c = compile({ columns: [f.region.discrete], rows: [mv.values.continuous], layers: [{ mark: 'line', path: mv.names.discrete, detail: f.region.discrete }] }, rows);
    const u = firstMarkUnit(c);
    expect(enc(u, 'order')).toEqual({ field: '__rfm_path_0', type: 'quantitative' });
    expect(enc(u, 'detail')).toEqual({ field: 'region', type: 'nominal' });
    expect(rowsOf(c).map((r) => [r['region'], r[MEASURE_NAMES], r['__rfm_path_0']])).toEqual([
      ['north', 'First', 1],
      ['north', 'Second', 0],
      ['south', 'First', 1],
      ['south', 'Second', 0],
    ]);
  });

  describe('Measure Names and Measure Values on Detail and Size', () => {
    const mv = unpivotedMeasures(field('measureNames', 'string'), field('measureValues', 'number'), [
      { key: 'small', title: 'Small' },
      { key: 'large', title: 'Large' },
    ]);
    const rows: Row[] = ['north', 'south'].flatMap((region, i) => [
      { region, measureNames: 'small', measureValues: 1 + i },
      { region, measureNames: 'large', measureValues: 10 + i },
    ]);

    it('splits no mark by Measure Values on Detail: one line per member of Measure Names on Color', async () => {
      const c = compile({ columns: [f.region.discrete], rows: [f.units.continuous], layers: [{ mark: 'line', color: mv.names.discrete, detail: mv.values.continuous }] }, rows.map((r) => ({ ...r, units: 3 })));
      expect((firstMarkUnit(c)['encoding'] as J)['detail']).toBeUndefined();
      expect(c.structure.layers[0]?.encodings).toContainEqual(expect.objectContaining({ channel: 'detail', field: MEASURE_VALUES }));
      const { view } = await createChartView({ spec: c.spec, data: c.data });
      try {
        type Scene = { marktype?: string; name?: string; items?: Scene[] };
        const paths: number[] = [];
        const walk = (node: Scene): void => {
          if (node.marktype === 'line' && node.name?.startsWith('rfm_layer_')) paths.push(node.items?.length ?? 0);
          else for (const child of node.items ?? []) walk(child);
        };
        walk((view.scenegraph() as unknown as { root: Scene }).root);
        expect(paths.sort()).toEqual([2, 2]);
      } finally {
        view.finalize();
      }
    });

    it('sizes the marks by the members of Measure Names on Size, in member order', () => {
      const c = compile({ columns: [f.region.discrete], rows: [mv.values.continuous], layers: [{ mark: 'bar', color: mv.names.discrete, size: mv.names.discrete }] }, rows);
      const size = enc(firstMarkUnit(c), 'size');
      expect(size['field']).toBe(MEASURE_NAMES);
      expect((size['scale'] as J)['domain']).toEqual(['Small', 'Large']);
      const range = (size['scale'] as J)['range'] as number[];
      expect(range[0]).toBeLessThan(range[1] as number);
    });

    it("sizes a pie's radius by Measure Values on Size: by its cell's total, by area", () => {
      const c = compile({ columns: [f.region.discrete], layers: [{ mark: 'pie', color: mv.names.discrete, size: mv.values.continuous }] }, rows);
      const u = firstMarkUnit(c, 'arc');
      expect(enc(u, 'radius')).toMatchObject({ field: '__rfm_pie_total_0', type: 'quantitative', scale: { type: 'sqrt', zero: true } });
      expect(u['transform']).toContainEqual(expect.objectContaining({ joinaggregate: [{ op: 'sum', field: MEASURE_VALUES, as: '__rfm_pie_total_0' }] }));
    });
  });

  it('names each layer by its measure with Measure Names and no Measure Values', () => {
    const mv = measureNames(field('measureNames', 'string'), [
      { key: 'sum:units', title: 'Units' },
      { key: 'sum:revenue', title: 'Revenue' },
    ]);
    const rows: Row[] = [
      { region: 'north', measureNames: 'sum:units', units: 4, revenue: null },
      { region: 'north', measureNames: 'sum:revenue', units: null, revenue: 7 },
    ];
    const desc: Omit<ChartDescription, 'id'> = {
      columns: [f.region.discrete],
      rows: [dualAxis(f.units.continuous, f.revenue.continuous)],
      layers: [
        { mark: 'bar', measure: f.units, color: mv.names.discrete },
        { mark: 'circle', measure: f.revenue, color: mv.names.discrete },
      ],
    };
    const c = compile(desc, rows);
    expect(rowsOf(c).map((r) => [r[MEASURE_NAMES], r[MEASURE_VALUES]])).toEqual([
      ['Units', null],
      ['Revenue', null],
    ]);
    expect(c.structure.layers.map((l) => l.encodings.find((e) => e.channel === 'color')?.field)).toEqual([MEASURE_NAMES, MEASURE_NAMES]);
    expect(['bar', 'circle'].map((m) => (enc(firstMarkUnit(c, m), 'color')['scale'] as J)['domain'])).toEqual([['Units'], ['Revenue']]);
    expect(compile({ ...desc, keptMeasureNames: ['Units'] }, rows).spec).toEqual(c.spec);
    // A legend reads the query's rows, not the chart's: the scale folds them the same way.
    const legend = resolveScale(colorScale.categorical(mv.names.discrete), rows);
    expect(legend.kind === 'discrete' && legend.entries.map((e) => e.label)).toEqual(['Units', 'Revenue']);
  });

  it('draws a dual axis inside a facet with each axis shared by every cell', () => {
    // Vega-Lite cannot share a layer's own scales across facet cells (it fails at render); the compiler
    // gives every cell the domain one shared scale would have: stacked totals, zero included, over all cells.
    // A synchronized pair's one scale is shared by the facet itself.
    const rows: Row[] = [
      { fruit: 'apple', region: 'north', units: 4, revenue: -2 },
      { fruit: 'apple', region: 'north', units: 5, revenue: null },
      { fruit: 'apple', region: 'south', units: 6, revenue: 10 },
      { fruit: 'pear', region: 'north', units: 3, revenue: 5 },
    ];
    const desc = (synchronized: boolean): Omit<ChartDescription, 'id'> => ({
      rows: [f.fruit.discrete, dualAxis(f.units.continuous, f.revenue.continuous, { synchronized })],
      columns: [f.region.discrete],
      layers: [{ mark: 'bar', measure: f.units }, { mark: 'circle', measure: f.revenue }],
    });
    const yScale = (c: CompiledGrammar, mark: string): unknown => enc(unitsOf(c.spec).find((u) => markOf(u) === mark) as J, 'y')['scale'];
    const c = compile(desc(false), rows);
    expect(spec(c)['resolve']).toEqual({ scale: { y: 'independent' } });
    // Each domain is Tableau's automatic range: 5% of the extent beyond each end, but not below a bar's zero.
    expect(yScale(c, 'bar')).toMatchObject({ domain: [0, expect.closeTo(9.45)] });
    expect(yScale(c, 'circle')).toMatchObject({ domain: [expect.closeTo(-2.6), expect.closeTo(10.6)] });
    const synced = compile(desc(true), rows);
    expect(spec(synced)).not.toHaveProperty('resolve');
    expect(yScale(synced, 'bar')).toMatchObject({ domain: [expect.closeTo(-2.6), expect.closeTo(10.6)] });
    expect(yScale(synced, 'circle')).toMatchObject({ domain: [expect.closeTo(-2.6), expect.closeTo(10.6)] });
    // A synchronized secondary axis follows the primary's fixed range: two different domains would be merged.
    const fixed = compile({ ...desc(true), axes: [{ field: f.units, min: -5, max: 20 }] }, rows);
    expect(yScale(fixed, 'bar')).toEqual(yScale(fixed, 'circle'));
    expect(yScale(fixed, 'circle')).toMatchObject({ domain: [-5, 20] });
    expect(yScale(fixed, 'circle')).not.toHaveProperty('nice');
  });

  it('gives a synchronized secondary axis the primary fixed range outside a facet, with rows or none', () => {
    const desc: Omit<ChartDescription, 'id'> = {
      rows: [dualAxis(f.units.continuous, f.revenue.continuous, { synchronized: true })],
      columns: [f.region.discrete],
      layers: [{ mark: 'bar', measure: f.units }, { mark: 'circle', measure: f.revenue }],
      axes: [{ field: f.units, min: 0, max: 400, reversed: true }],
    };
    for (const rows of [byRegion, []]) {
      const units = unitsOf(compile(desc, rows).spec);
      const scales = ['bar', 'circle'].map((mark) => enc(units.find((u) => markOf(u) === mark) as J, 'y')['scale']);
      expect(scales[1]).toEqual(scales[0]);
      expect(scales[1]).toMatchObject({ domain: [0, 400], reverse: true });
    }
  });
});

describe('axes', () => {
  const axisOf = (a: Omit<NonNullable<ChartDescription['axes']>[number], 'field'>): J =>
    enc(firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'bar' }], axes: [{ field: f.units, ...a }] })), 'x');

  it('includes zero by default and can exclude it', () => {
    expect(axisOf({})['scale']).toMatchObject({ zero: true });
    expect(axisOf({ includeZero: false })['scale']).toMatchObject({ zero: false });
  });

  it('pads an automatic range by 5% of its extent at each end, unrounded, keeping a bar zero baseline', () => {
    const bar = axisOf({})['scale'] as J;
    expect(bar).toMatchObject({ nice: false, padding: { expr: `width * ${0.05 / 1.1}` }, domainMin: 0 });
    const line = enc(firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'line' }] })), 'x')['scale'] as J;
    expect(line).toEqual({ zero: true, nice: false, padding: { expr: `width * ${0.05 / 1.1}` } });
    expect(axisOf({ min: 0, max: 500 })['scale']).not.toHaveProperty('padding');
  });

  it('draws the end labels of a vertical number axis inside the axis, and leaves the other axes as they were', () => {
    const vertical = (columns: ChartDescription['columns'], rows: ChartDescription['rows'], layers: LayerDescription[], more: Partial<ChartDescription> = {}): J =>
      firstMarkUnit(compile({ columns, rows, layers, ...more }, byMonthRegion));
    const bars = vertical([f.region.discrete], [f.units.continuous], [{ mark: 'bar' }]);
    expect(enc(bars, 'y')['axis']).toMatchObject({ labelFlush: true });
    expect(enc(bars, 'y')['axis']).not.toHaveProperty('labelFlushOffset');
    // The band axis beside it, a horizontal number axis (Vega-Lite's own flush), and a log axis are untouched.
    expect(enc(bars, 'x')['axis']).not.toHaveProperty('labelFlush');
    expect(enc(firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'bar' }] })), 'x')['axis']).not.toHaveProperty('labelFlush');
    expect(enc(firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'bar' }] })), 'y')['axis']).not.toHaveProperty('labelFlush');
    const log = vertical([f.region.discrete], [f.units.continuous], [{ mark: 'circle' }], { axes: [{ field: f.units, scale: 'log' }] });
    expect(enc(log, 'y')['axis']).not.toHaveProperty('labelFlush');
    // A vertical date axis: automatic calendar ticks keep their own setting, one with a tick count has none.
    const day = field('day', 'date');
    const dated = byMonthRegion.map((r) => ({ ...r, day: r['month'] }));
    const auto = firstMarkUnit(compileGrammar({ id: 'auto-date', columns: [f.units.continuous], rows: [day.continuous], layers: [{ mark: 'line' }] }, dated, SIZE));
    expect(enc(auto, 'y')['axis']).toMatchObject({ labelFlush: false });
    const months = firstMarkUnit(compile({ columns: [f.units.continuous], rows: [f.month.continuous], layers: [{ mark: 'line' }], axes: [{ field: f.month, tickCount: 4 }] }, byMonthRegion));
    expect(enc(months, 'y')['axis']).not.toHaveProperty('labelFlush');
  });

  describe("a circle chart's automatic range", () => {
    // Tableau widens each end by 5% of the extent plus the marks' radius, so that the outermost circles are drawn whole.
    const rows: Row[] = [
      { region: 'North', fruit: 'apple', units: 3, revenue: 1200.5 },
      { region: 'South', fruit: 'apple', units: 60, revenue: 5000.25 },
      { region: 'East', fruit: 'pear', units: 41, revenue: 3100 },
    ];
    const xScale = (layers: LayerDescription[], more: Partial<ChartDescription> = {}, data: readonly Row[] = rows): J =>
      enc(firstMarkUnit(compile({ ...regionByUnits, layers, ...more }, data)), 'x')['scale'] as J;
    /** The domain of a pane `length` pixels wide: one facet row per fruit, so that the pane's length is known. */
    const domainAt = (length: number, layers: LayerDescription[], more: Partial<ChartDescription> = {}, data: readonly Row[] = rows): [number, number] => {
      const c = compileGrammar({ id: 'test', ...regionByUnits, rows: [f.fruit.discrete, f.region.discrete], layers, ...more }, data, { ...SIZE, cell: { width: length, height: 100 } });
      return (enc(firstMarkUnit(c), 'x')['scale'] as J)['domain'] as [number, number];
    };
    // A circle of radius 4 pixels.
    const r4 = 16 * Math.PI;

    it('keeps the zero end at 0 when the nearest circle fits there, and rounds whole numbers outward', () => {
      // 3 to 60 on 565 px: 60 + 2.85 + 4 px of radius (0.45) is 63.3, so 64.
      expect(domainAt(565, [{ mark: 'circle', size: r4 }])).toEqual([0, 64]);
      // A single pane fits the chart, so its domain is an expression of the plot's width.
      const single = xScale([{ mark: 'circle', size: r4 }]);
      expect(single).toMatchObject({ zero: true, nice: false });
      expect((single['domain'] as { expr: string }).expr).toContain('width');
      expect(single).not.toHaveProperty('padding');
    });

    it('widens the zero end too when the nearest circle would be cut', () => {
      // 0 - 3 - 4 px (0.47), rounded outward to -4; the other end as wide.
      expect(domainAt(565, [{ mark: 'circle', size: r4 }], {}, [{ region: 'North', fruit: 'apple', units: 0 }, ...rows.slice(1)])).toEqual([-4, 64]);
    });

    it('widens both ends of a range without zero, unrounded for fractions, the default circle included', () => {
      const [lo, hi] = domainAt(400, [{ mark: 'circle', size: r4 }], { columns: [f.revenue.continuous], axes: [{ field: f.revenue, includeZero: false }] });
      const pad = (5000.25 - 1200.5) * 0.05;
      const radius = (4 * (5000.25 - 1200.5 + 2 * pad)) / (400 - 8);
      expect(lo).toBeCloseTo(1200.5 - pad - radius, 6);
      expect(hi).toBeCloseTo(5000.25 + pad + radius, 6);
      // The outermost circles' centres are then 4 px plus 5% inside the ends.
      expect(((1200.5 - lo) / (hi - lo)) * 400).toBeCloseTo(4 + (pad / (hi - lo)) * 400, 6);
      // Vega-Lite's default circle (30 square pixels) is about 3.1 px across its radius.
      const [dlo] = domainAt(400, [{ mark: 'circle' }], { columns: [f.revenue.continuous], axes: [{ field: f.revenue, includeZero: false }] });
      expect(((1200.5 - dlo) / (hi - lo)) * 400).toBeLessThan(((1200.5 - lo) / (hi - lo)) * 400);
    });
    it('leaves every other chart on the 5% rule', () => {
      const padded = { nice: false, padding: { expr: `width * ${0.05 / 1.1}` } };
      // Circles sized by a field, circles with bars or lines, shapes, and stacked circles.
      expect(xScale([{ mark: 'circle', size: f.revenue.continuous }])).toMatchObject(padded);
      expect(xScale([{ mark: 'circle' }, { mark: 'line' }])).toMatchObject(padded);
      expect(xScale([{ mark: 'shape' }])).toMatchObject(padded);
      expect(xScale([{ mark: 'square' }])).toMatchObject(padded);
      expect(xScale([{ mark: 'circle', stack: 'on' }])).toMatchObject(padded);
      // A fixed end, and a log scale, as before.
      expect(xScale([{ mark: 'circle' }], { axes: [{ field: f.units, min: 1 }] })).toEqual({ zero: true, domainMin: 1 });
      expect(xScale([{ mark: 'circle' }], { axes: [{ field: f.units, scale: 'log' }] })).not.toHaveProperty('domain');
      // A dual axis keeps its own rule.
      const dual = compile({ rows: [f.region.discrete], columns: [dualAxis(f.units.continuous, f.revenue.continuous)], layers: [{ mark: 'circle', measure: f.units }, { mark: 'circle', measure: f.revenue }] }, rows);
      expect(enc(firstMarkUnit(dual), 'x')['scale']).toMatchObject(padded);
    });
  });

  it('puts at least 40 pixels between the ticks of an automatic number axis, on a 1-2-5 step', () => {
    expect(axisOf({})['axis']).toMatchObject({ tickCount: { expr: 'rfmTickCount(rfmDomain, width, "rfm.integer", true)' } });
    expect(axisOf({ tickCount: 4 })['axis']).toMatchObject({ tickCount: 4 });
    expect(automaticTickStep([0, 4800], 405)).toBe(500);
    expect(automaticTickStep([0, 4800], 1006)).toBe(200);
    expect(automaticTickStep([0, 840_000], 220)).toBe(200_000);
    expect(automaticTickStep([0, 52], 415)).toBe(10);
    // A short axis keeps three labelled ticks, though they are then under 40 pixels apart; three it keeps at 40.
    expect(automaticTickStep([0, 0.95], 121)).toBe(0.2);
    expect(automaticTickStep([-0.5, 7.4], 67)).toBe(2);
    expect(automaticTickStep([0, 11_000], 197)).toBe(5000);
    expect(automaticTickCount([0, 4800], 405)).toBeCloseTo(9.6);
  });

  it('widens the step until a horizontal axis fits its labels, and never repeats a label of a fixed format', () => {
    // 40 pixels would take 5K; labels like `130.00K` need about 54.
    const twoDecimalsK = (v: number): string => `${(v / 1000).toFixed(2)}K`;
    expect(automaticTickStep([0, 136_000], 1266)).toBe(5000);
    expect(automaticTickStep([0, 136_000], 1266, { format: twoDecimalsK, horizontal: true })).toBe(10_000);
    expect(automaticTickStep([0, 136_000], 1266, { format: twoDecimalsK })).toBe(5000);
    // Short labels fit at 40 pixels, so the step is the same either way.
    expect(automaticTickStep([0, 4800], 405, { horizontal: true })).toBe(500);
    // A whole-number format never ticks below 1, nor `0K` below 1,000.
    const whole = (v: number): string => v.toFixed(0);
    expect(automaticTickStep([0, 5.3], 961)).toBe(0.5);
    expect(automaticTickStep([0, 5.3], 961, { format: whole })).toBe(1);
    expect(automaticTickStep([0, 4300], 600, { format: (v) => `${(v / 1000).toFixed(0)}K` })).toBe(1000);
  });

  it("follows the author's tick spacing, or draws no ticks", () => {
    expect(axisOf({ majorTicks: { step: 50, origin: 10 } })['axis']).toMatchObject({ values: { expr: 'rfmTickValues(rfmDomain, 50, 10)' } });
    expect(axisOf({ majorTicks: { step: 50 } })['axis']).not.toHaveProperty('tickCount');
    expect(axisOf({ majorTicks: false })['axis']).toMatchObject({ labels: false, ticks: false, grid: false });
    const date = (unit: 'quarter' | 'month'): J =>
      enc(firstMarkUnit(compile({ rows: [t.task.discrete], columns: [t.start.continuous], layers: [{ mark: 'gantt', size: t.days.continuous }], axes: [{ field: t.start, majorTicks: { step: 2, unit } }] }, tasks)), 'x')[
        'axis'
      ] as J;
    expect(date('quarter')).toMatchObject({ tickCount: { interval: 'month', step: 6 } });
    expect(date('month')).toMatchObject({ tickCount: { interval: 'month', step: 2 } });
    expect(date('month')).not.toHaveProperty('tickMinStep');
  });

  it('fixes one or both ends of the range', () => {
    expect(axisOf({ min: 0, max: 500 })['scale']).toMatchObject({ domain: [0, 500] });
    expect(axisOf({ min: 100 })['scale']).toMatchObject({ domainMin: 100 });
    expect(axisOf({ max: 300 })['scale']).toMatchObject({ domainMax: 300 });
  });

  it.each([
    { bounds: {}, scale: { zero: true } },
    { bounds: { min: 50 }, scale: { zero: true, domainMin: 50 } },
    { bounds: { max: -50 }, scale: { zero: true, domainMax: -50 } },
    { bounds: { min: -50, max: 100 }, scale: { zero: true, domain: [-50, 100] } },
    { bounds: { min: 0, max: 100 }, scale: { zero: true, domain: [0, 100] } },
    { bounds: { min: 100, max: 50 }, scale: { zero: true, domain: [100, 50] } },
    { bounds: { min: 50, max: 50 }, scale: { zero: true, domain: [50, 50] } },
    { bounds: { scale: 'log' as const, min: 50, max: 100 }, scale: { type: 'log', domain: [50, 100] } },
  ])('does not clip an ineligible range ($bounds)', ({ bounds, scale }) => {
    const c = compile({ ...regionByUnits, layers: [{ mark: 'bar' }], axes: [{ field: f.units, ...bounds }] });
    expect(enc(firstMarkUnit(c), 'x')['scale']).toMatchObject(scale);
    expect(unitsOf(c.spec).every((u) => !('clip' in markProps(u)))).toBe(true);
  });

  it('does not clip a complete date range or an empty chart', () => {
    const date = compile({ columns: [t.start.continuous], rows: [t.task.discrete], layers: [{ mark: 'gantt', size: t.days.continuous }], axes: [{ field: t.start, min: 50, max: 100 }] }, tasks);
    const empty = compile({ ...regionByUnits, layers: [{ mark: 'bar' }], axes: [{ field: f.units, min: 50, max: 100 }] }, []);
    expect(enc(firstMarkUnit(date), 'x')['scale']).toEqual({ type: 'utc', domain: { expr: '[50, 100]' } });
    expect(enc(firstMarkUnit(empty), 'x')['scale']).toEqual({ domain: [50, 100] });
    for (const c of [date, empty]) expect(unitsOf(c.spec).every((u) => !('clip' in markProps(u)))).toBe(true);
  });

  it('gives a fixed date range as an expression, which Vega-Lite does not rewrite', () => {
    const u = firstMarkUnit(compile({ rows: [t.task.discrete], columns: [t.start.continuous], layers: [{ mark: 'gantt', size: t.days.continuous }], axes: [{ field: t.start, min: 0, max: 86_400_000 }] }, tasks));
    expect(enc(u, 'x')['scale']).toEqual({ type: 'utc', domain: { expr: '[0, 86400000]' } });
  });

  describe('clipping a fixed number range', () => {
    type Box = { x1: number; y1: number; x2: number; y2: number };
    type Item = { datum?: Row; bounds: Box; width: number; height: number; items?: Mark[]; x: number; y: number; dy?: number; text?: string; opacity?: number };
    type Mark = { name: string; marktype: string; bounds: Box; clip?: boolean; items: Item[] };

    function layerMarks(view: ChartView['view']): { mark: Mark; pane: Item }[] {
      const visit = (mark: Mark, pane?: Item): { mark: Mark; pane: Item }[] =>
        mark.marktype === 'group'
          ? mark.items.flatMap((item) => (item.items ?? []).flatMap((child) => visit(child, item)))
          : pane && mark.name?.endsWith('_marks')
            ? [{ mark, pane }]
            : [];
      return visit((view.scenegraph() as unknown as { root: Mark }).root);
    }

    async function fitted(desc: Omit<ChartDescription, 'id'>, data: readonly Row[], check: (c: CompiledGrammar, view: ChartView['view'], svg: string) => void) {
      const c = await compileToFit({ id: 'fixed-range', ...desc }, data, SIZE.width, SIZE.height);
      const { view, log } = await createChartView({ spec: c.spec, data: c.data });
      try {
        expect(log.errors).toEqual([]);
        expect(log.warnings).toEqual([]);
        check(c, view, await view.toSVG());
      } finally {
        view.finalize();
      }
    }

    const fixed = { field: f.units, min: 50, max: 100, visible: false, grid: false };
    const headers = [{ field: f.region, visible: false }];
    const span = (box: Box, horizontal: boolean): [number, number] => (horizontal ? [box.x1, box.x2] : [box.y1, box.y2]);
    const overlap = ([lo, hi]: [number, number], length: number): number => Math.max(0, Math.min(length, hi) - Math.max(0, lo));

    describe('authored point label sides', () => {
      const xAxis = { ...fixed, min: 0.5, max: 1.5 };
      const point = (labelSide: NonNullable<LayerDescription['labelSide']>): LayerDescription =>
        ({ mark: 'circle', labelSide, size: 100, label: f.fruit.discrete });
      const markIn = (view: ChartView['view'], type: string) =>
        layerMarks(view).find(({ mark }) => mark.marktype === type && (type !== 'text' || mark.name.includes('_label_')))!;
      const single = [{ units: 1, fruit: 'One' }];

      it.each([false, true])('centres the label on the point, with continuous x = %s', async (withX) => {
        await fitted({
          columns: withX ? [f.units.continuous] : [],
          axes: [xAxis],
          layers: [point('center')],
        }, single, (_, view) => {
          const [symbol] = markIn(view, 'symbol').mark.items;
          const [label] = markIn(view, 'text').mark.items;
          expect((label!.bounds.x1 + label!.bounds.x2) / 2).toBeCloseTo(symbol!.x);
          expect(label!.y + (label!.dy ?? 0)).toBeCloseTo(symbol!.y);
          expect(label).toMatchObject({ text: 'One', baseline: 'middle' });
        });
      });

      it.each(['left', 'right'] as const)('draws the %s label 11px from the centre of the transparent point', async (side) => {
        await fitted({
          rows: [f.units.continuous],
          axes: [xAxis],
          layers: [{ ...point(side), opacity: 0 }],
        }, single, (_, view) => {
          const [symbol] = markIn(view, 'symbol').mark.items;
          const [label] = markIn(view, 'text').mark.items;
          expect(symbol!.opacity).toBe(0);
          expect(label).toMatchObject({ text: 'One', opacity: 1, baseline: 'middle' });
          expect(label!.y + (label!.dy ?? 0)).toBeCloseTo(symbol!.y);
          const gap = side === 'left' ? symbol!.x - label!.bounds.x2 : label!.bounds.x1 - symbol!.x;
          expect(gap).toBeCloseTo(11);
        });
      });

      it('keeps a left shape label in the same place with or without painted ink', async () => {
        const positions: number[][] = [];
        for (const opacity of [1, 0]) {
          await fitted({ layers: [{ ...point('left'), mark: 'shape', opacity }] }, single, (_, view) => {
            const [symbol] = markIn(view, 'symbol').mark.items;
            const [label] = markIn(view, 'text').mark.items;
            expect(symbol!.opacity).toBe(opacity);
            expect(label).toMatchObject({ text: 'One', opacity: 1 });
            positions.push([label!.bounds.x1, label!.bounds.x2, label!.bounds.y1, label!.bounds.y2]);
          });
        }
        expect(positions[1]).toEqual(positions[0]);
      });

      it('keeps left and right labels two pixels inside their panes', async () => {
        await fitted({ layers: [point('left')] }, [{ fruit: 'Several words in a label '.repeat(2) }], (_, view) => {
          expect(markIn(view, 'text').mark.items[0]!.bounds.x1).toBeCloseTo(2);
        });
        await fitted({
          columns: [f.units.continuous],
          axes: [{ ...xAxis, includeZero: false }],
          layers: [point('right')],
        }, [{ units: 1.48, fruit: 'At the right edge' }], (_, view) => {
          const { mark, pane } = markIn(view, 'text');
          expect(mark.items[0]!.bounds.x2).toBeCloseTo(pane.width - 2);
        });
      });

      it.each([['left', 'units', f.units], ['right', 'units', f.units], ['left', 'a.b', field('a.b', 'number')]] as const)(
        'keeps the %s label of a mark at the end of an automatic range inside a pane as wide as without labels, on %s',
        async (side, _name, on) => {
          const desc = { columns: [on.continuous], axes: [{ field: on, visible: false, grid: false }] };
          const rows = [0, 100].map((value) => ({ [on.name]: value, fruit: 'A long label near the edge' }));
          let bare = 0;
          await fitted({ ...desc, layers: [{ mark: 'circle', size: 100 }] }, rows, (_, view) => {
            bare = markIn(view, 'symbol').pane.width;
          });
          await fitted({ ...desc, layers: [point(side)] }, rows, (_, view) => {
            const { mark, pane } = markIn(view, 'text');
            const { bounds } = mark.items.find((item) => item.datum?.[on.name] === (side === 'left' ? 0 : 100))!;
            expect(pane.width).toBeCloseTo(bare);
            expect(side === 'left' ? bounds.x1 : pane.width - bounds.x2).toBeCloseTo(2);
          });
        },
      );

      it('keeps two panes whole beside a label at the end of the first and one on the mark of the second', async () => {
        const rows = ['North', 'South', 'East'].map((region) => ({ region, units: -5, cost: 5, fruit: `Name of ${region}` }));
        const desc = {
          rows: [f.region.discrete],
          columns: [f.units.continuous, f.cost.continuous],
          axes: [f.units, f.cost].map((on) => ({ field: on, visible: false, grid: false })),
          headers,
        };
        const widths: number[] = [];
        for (const labels of [false, true]) {
          await fitted({
            ...desc,
            layers: [
              { ...point('left'), mark: 'shape', opacity: 0, measure: f.units, ...(labels ? {} : { label: undefined }) },
              { ...point('center'), mark: 'shape', measure: f.cost, label: labels ? f.cost.continuous : undefined },
            ],
          }, rows, (_, view) => {
            widths.push(markIn(view, 'symbol').pane.width);
            if (labels) for (const { bounds } of markIn(view, 'text').mark.items) expect(bounds.x1).toBeCloseTo(2);
          });
        }
        expect(widths[1]).toBeCloseTo(widths[0]!);
      });

      it.each([['left', 0.4], ['right', 1.6]] as const)('leaves the %s label of an out-of-range mark outside the fixed pane and clips its ink', async (side, units) => {
        await fitted({
          columns: [f.units.continuous],
          axes: [xAxis],
          layers: [point(side)],
        }, [{ units, fruit: 'Outside' }], (_, view, svg) => {
          const { mark, pane } = markIn(view, 'text');
          const { bounds, x } = mark.items[0]!;
          expect(side === 'left' ? -bounds.x2 : bounds.x1 - pane.width).toBeGreaterThan(0);
          expect(side === 'left' ? x - bounds.x2 : bounds.x1 - x).toBeCloseTo(11);
          expect(mark.clip).toBe(true);
          expect(svg).toMatch(/class="mark-text role-mark rfm_layer_[^"]*_label_marks"[^>]*clip-path="url\(#/);
        });
      });

      it('keeps a mixed-style block inside the pane and right-aligns its short line inside it', async () => {
        const large = textStyle({ fontSize: 20, bold: true });
        const smallRight = textStyle({ fontSize: 10, align: 'right' });
        const labelText = text`${large}A wider first line\n${smallRight}Short`;
        const desc = {
          columns: [f.units.continuous],
          axes: [xAxis],
          layers: [{ ...point('right'), labelText }],
        };
        await fitted(desc, [{ units: 1.48 }], (_, view) => {
          const { mark, pane } = markIn(view, 'text');
          const [wide, short] = mark.items;
          expect(mark.items.map((item) => item.text)).toEqual(['A wider first line', 'Short']);
          expect(wide!.bounds.x2).toBeCloseTo(pane.width - 2);
          expect(short!.bounds.x2).toBeCloseTo(wide!.bounds.x2);
          expect(short!.bounds.x1).toBeGreaterThan(wide!.bounds.x1);
        });
        await fitted(desc, [{ units: 1.6 }], (_, view) => {
          const { mark, pane } = markIn(view, 'text');
          const [wide, short] = mark.items;
          expect(wide!.bounds.x1).toBeGreaterThan(pane.width);
          expect(short!.bounds.x2).toBeCloseTo(wide!.bounds.x2);
        });
      });

      it('adds no placement to blank panes and can lay out empty labels', async () => {
        const desc = { rows: [f.region.discrete], columns: [f.fruit.discrete, f.units.continuous] };
        const noData = compile({ ...desc, layers: [point('left')] }, []);
        const automatic = compile({ ...desc, layers: [{ ...point('left'), labelSide: undefined }] }, []);
        expect(noData.spec).toEqual(automatic.spec);
        await fitted({ ...desc, layers: [point('left')] }, [], (_, view) => {
          expect(layerMarks(view).flatMap(({ mark }) => mark.items).some((i) => i.text)).toBe(false);
        });
        await fitted({ layers: [{ ...point('left'), labelText: text`` }] }, single, (_, view) => {
          expect(markIn(view, 'text').mark.items.every((i) => !i.text)).toBe(true);
        });
      });

      it('centres the label on a point of a number axis up the pane', async () => {
        await fitted({ rows: [f.units.continuous], axes: [xAxis], layers: [point('center')] }, single, (_, view) => {
          const [symbol] = markIn(view, 'symbol').mark.items;
          const [label] = markIn(view, 'text').mark.items;
          expect(label!.y + (label!.dy ?? 0)).toBeCloseTo(symbol!.y);
          expect((label!.bounds.x1 + label!.bounds.x2) / 2).toBeCloseTo(symbol!.x);
        });
      });

      it.each([[400, 16], [undefined, Math.sqrt(30) / 2 + 6]])('starts the label 6px past half the width of a point of %s px²', async (size, gap) => {
        await fitted({ layers: [{ ...point('right'), size }] }, single, (_, view) => {
          const [symbol] = markIn(view, 'symbol').mark.items;
          expect(markIn(view, 'text').mark.items[0]!.bounds.x1 - symbol!.x).toBeCloseTo(gap);
        });
      });

      it.each([
        { name: 'logarithmic', axis: { min: 1, max: 1000, scale: 'log' }, units: 900 },
        { name: 'reversed', axis: { min: 0.5, max: 1.5, reversed: true }, units: 0.52 },
        // An unstacked bar on a wholly negative range retains zero, unlike the positive fixed range above.
        { name: 'zero-extended', axis: { min: -1.5, max: -0.5, includeZero: true }, units: -0.02 },
      ] as const)('moves a label by the place of its mark on a $name axis', async ({ axis, units }) => {
        await fitted({ columns: [f.units.continuous], axes: [{ ...fixed, ...axis }], layers: [point('right'), { mark: 'bar', stack: 'off' }] },
          [{ units, fruit: 'A long label near the edge' }], (_, view) => {
            const { mark, pane } = markIn(view, 'text');
            const [symbol] = markIn(view, 'symbol').mark.items;
            expect(symbol!.x).toBeGreaterThan(pane.width * 0.9);
            expect(symbol!.x).toBeLessThan(pane.width);
            expect(mark.items[0]!.bounds.x2).toBeCloseTo(pane.width - 2);
          });
      });

      it('moves a label by the place of its mark on a date axis', async () => {
        const rows = [0, 6].map((month) => ({ month: new Date(Date.UTC(2024, month, 1)), units: month, fruit: 'A long label near the edge' }));
        await fitted({ columns: [f.month.continuous], rows: [f.units.continuous], layers: [point('left')] }, rows, (_, view) => {
          expect(markIn(view, 'text').mark.items[0]!.bounds.x1).toBeCloseTo(2);
        });
      });

      it.each([
        ['one header member', false, ['North']],
        ['several header members', false, ['North', 'South']],
        ['several header members and bars', true, ['North', 'South']],
      ] as const)('keeps a label of more than half a pane inside the pane beside %s', async (_name, bars, regions) => {
        const rows = regions.map((region) => ({ region, units: 1, fruit: 'A label of more than half a pane' }));
        await fitted({
          columns: [f.region.discrete],
          ...(bars ? { rows: [f.units.continuous] } : {}),
          layers: [...(bars ? [{ mark: 'bar' } as const] : []), point('left')],
        }, rows, (_, view) => {
          const { mark: { items }, pane } = markIn(view, 'text');
          expect(items).toHaveLength(regions.length);
          expect(items[0]!.bounds.x1).toBeCloseTo(2);
          for (const { bounds } of items) expect(bounds.x2).toBeLessThan(pane.width - 1);
        });
      });

      it('keeps the label of each facet cell inside its own cell', async () => {
        await fitted({ columns: [f.region.discrete, f.units.continuous], axes: [xAxis], layers: [point('right')] },
          [{ region: 'North', units: 1.48, fruit: 'At the right edge' }, { region: 'South', units: 1.48, fruit: 'At the right edge' }], (_, view) => {
            const labels = layerMarks(view).filter(({ mark }) => mark.marktype === 'text' && mark.name.includes('_label_') && mark.items.length > 0);
            expect(labels).toHaveLength(2);
            for (const { mark, pane } of labels) expect(mark.items[0]!.bounds.x2).toBeCloseTo(pane.width - 2);
          });
      });

      it('measures the label of each card by its own text', async () => {
        await fitted({ columns: [f.units.continuous], axes: [xAxis], layers: [point('right'), { ...point('right'), label: f.region.discrete }] },
          [{ units: 1.48, fruit: 'Short', region: 'A much longer second label' }], (_, view) => {
            const labels = layerMarks(view).filter(({ mark }) => mark.marktype === 'text' && mark.name.includes('_label_'));
            expect(labels).toHaveLength(2);
            for (const { mark, pane } of labels) expect(mark.items[0]!.bounds.x2).toBeCloseTo(pane.width - 2);
          });
      });

      it('measures a label of several lines by its widest', async () => {
        await fitted({ columns: [f.units.continuous], axes: [xAxis], layers: [{ ...point('right'), label: [f.region.discrete, f.fruit.discrete] }] },
          [{ units: 1.48, region: 'N', fruit: 'The wider second line' }], (_, view) => {
            const { mark, pane } = markIn(view, 'text');
            expect(mark.items[0]!.bounds.x2).toBeCloseTo(pane.width - 2);
          });
      });

      it('measures the label in the weight and slant it is drawn in', () => {
        const { textMetrics } = vega as typeof vega & { textMetrics: { width: (style: { fontWeight?: string; fontStyle?: string }, text: string) => number } };
        const width = vi.spyOn(textMetrics, 'width');
        try {
          compile({ layers: [{ ...point('right'), labelText: text`${textStyle({ bold: true, italic: true })}One` }] }, single);
          const styles = width.mock.calls.filter(([, value]) => value === 'One').map(([style]) => `${style.fontWeight} ${style.fontStyle}`);
          expect(new Set(styles)).toEqual(new Set(['bold italic']));
        } finally {
          width.mockRestore();
        }
      });

      it('centres a block of mixed styles on the point and right-aligns its short line inside it', async () => {
        const labelText = text`${textStyle({ fontSize: 20 })}A wider first line\n${textStyle({ fontSize: 10, align: 'right' })}Short`;
        await fitted({ layers: [{ ...point('center'), labelText }] }, single, (_, view) => {
          const [symbol] = markIn(view, 'symbol').mark.items;
          const [wide, short] = markIn(view, 'text').mark.items;
          expect((wide!.bounds.x1 + wide!.bounds.x2) / 2).toBeCloseTo(symbol!.x);
          expect(short!.bounds.x2).toBeCloseTo(wide!.bounds.x2);
        });
      });

      it.each([
        ['a right-aligned widest line', text`${textStyle({ fontSize: 10 })}Short\n${textStyle({ fontSize: 20, align: 'right' })}A wider line`],
        ['two styles on one line', text`${textStyle({ fontSize: 20 })}First ${textStyle({ fontSize: 10 })}and second`],
      ] as const)('keeps a label with %s two pixels inside its pane', async (_name, labelText) => {
        await fitted({ columns: [f.units.continuous], axes: [xAxis], layers: [{ ...point('right'), labelText }] }, [{ units: 1.48 }], (_, view) => {
          const { mark, pane } = markIn(view, 'text');
          expect(Math.max(...mark.items.map(({ bounds }) => bounds.x2))).toBeCloseTo(pane.width - 2);
        });
      });

      it('starts the label 6px past the centre line of a circle border', async () => {
        await fitted({ layers: [{ ...point('right'), border: '#555555' }] }, single, (_, view) => {
          const [symbol] = markIn(view, 'symbol').mark.items;
          expect(markIn(view, 'text').mark.items[0]!.bounds.x1 - symbol!.x).toBeCloseTo((10 + Math.sqrt(Math.PI / 4)) / 2 + 6);
        });
      });

      it('leaves a label beside a stacked point, whose own value is not its place', async () => {
        await fitted({
          columns: [f.units.continuous],
          axes: [{ ...xAxis, min: 0, max: 100 }],
          layers: [{ ...point('left'), stack: 'on' }],
        }, [{ units: 90, fruit: 'A long first name' }, { units: 5, fruit: 'A long second name' }], (_, view) => {
          const points = markIn(view, 'symbol').mark.items;
          const labels = markIn(view, 'text').mark.items;
          expect(labels).toHaveLength(2);
          labels.forEach((label, i) => expect(points[i]!.x - label.bounds.x2).toBeCloseTo(11));
        });
      });

      it.each([
        ['a band of its own', ['A long first name', 'A long second name', 'A long third name'], false],
        ['a shared band of one member', ['A long name', 'A long name', 'A long name'], true],
        ['a shared band of several members', ['A long first name', 'A long second name', 'A long third name'], true],
      ] as const)('starts a label wider than its pane at the left edge under two header levels: %s', async (_name, names, line) => {
        const rows = names.map((fruit, i) => ({ region: `R${i}`, fruit, units: 1 }));
        await fitted({
          columns: [f.region.discrete, f.fruit.discrete],
          rows: [f.units.continuous],
          layers: line ? [{ mark: 'line' }, point('left')] : [point('left')],
        }, rows, (_, view) => {
          const labels = layerMarks(view)
            .filter(({ mark }) => mark.marktype === 'text' && mark.name.startsWith('rfm_layer_'))
            .flatMap(({ mark }) => mark.items);
          expect(labels).toHaveLength(3);
          for (const { bounds } of labels) expect(bounds.x1).toBeCloseTo(2);
        });
      });

      it.each(['bar', 'text'] as const)('ignores an authored side on a %s mark', async (type) => {
        const draw = async (labelSide: LayerDescription['labelSide']) => {
          const positions: Box[] = [];
          await fitted({ layers: [{ ...point('left'), mark: type, labelSide }] }, single, (_, view) => {
            positions.push(...layerMarks(view)
              .filter(({ mark }) => mark.marktype === 'text')
              .flatMap(({ mark }) => mark.items.map(({ bounds: { x1, x2, y1, y2 } }) => ({ x1, x2, y1, y2 }))));
          });
          expect(positions).toHaveLength(1);
          return positions;
        };
        expect(await draw('left')).toEqual(await draw(undefined));
      });
    });

    it.each(
      [true, false].flatMap((horizontal) => [true, false].flatMap((reversed) => (['on', 'off'] as const).map((stack) => ({ horizontal, reversed, stack })))),
    )('keeps the bar baseline and clips the paint (horizontal=$horizontal, reverse=$reversed, stack=$stack)', async ({ horizontal, reversed, stack }) => {
      const values = [75, 40, 120];
      const data = values.map((units, i) => ({ region: `Region ${i}`, units }));
      const channel = horizontal ? 'x' : 'y';
      await fitted(
        {
          columns: [horizontal ? f.units.continuous : f.region.discrete],
          rows: [horizontal ? f.region.discrete : f.units.continuous],
          layers: [{ mark: 'bar', stack }],
          axes: [{ ...fixed, reversed }],
          headers,
        },
        data,
        (c, view, svg) => {
          const unit = firstMarkUnit(c);
          expect(markProps(unit)['clip']).toBe(true);
          expect((view.scale(channel) as { domain: () => number[] }).domain()).toEqual([50, 100]);
          expect(svg).toMatch(/class="mark-rect role-mark rfm_layer_[^"]*"[^>]*clip-path="url\(#/);
          const { mark, pane } = layerMarks(view).find(({ mark }) => mark.name === `${String(unit['name'])}_marks`)!;
          const length = horizontal ? pane.width : pane.height;
          expect(length).toBeGreaterThanOrEqual((horizontal ? SIZE.width : SIZE.height) - 3);
          expect(mark.items.map((item) => item.datum?.['units'])).toEqual(values);
          const bounds = mark.items.map((item) => span(item.bounds, horizontal));
          expect(bounds.map((box) => overlap(box, length) / length)).toEqual([0.5, 0, 1]);
          expect((bounds[1]![1] - bounds[1]![0]) / length).toBeCloseTo(stack === 'on' ? 0.8 : 0.2);
          expect((bounds[2]![1] - bounds[2]![0]) / length).toBeCloseTo(stack === 'on' ? 2.4 : 1.4);
          expect(span(mark.bounds, horizontal)).toEqual([0, length]);
        },
      );
    });

    it('clips a stack in row order without clamping or deleting its segments', async () => {
      const values = [30, 30, 20, 40, 10];
      await fitted(
        { ...regionByUnits, headers, axes: [fixed], layers: [{ mark: 'bar', stack: 'on', stackOrder: 'data', color: f.fruit.discrete }] },
        values.map((units, i) => ({ region: 'North', fruit: `Part ${i}`, units })),
        (c, view, svg) => {
          expect(markProps(firstMarkUnit(c))['clip']).toBe(true);
          expect(svg).toContain('clip-path="url(#');
          const { mark, pane } = layerMarks(view).find(({ mark }) => mark.marktype === 'rect')!;
          expect(pane.width).toBeGreaterThanOrEqual(SIZE.width - 3);
          expect(mark.items.map((i) => i.datum?.['units'])).toEqual(values);
          mark.items.forEach((item, i) =>
            expect(overlap(span(item.bounds, true), pane.width) / pane.width).toBeCloseTo([0, 0.2, 0.4, 0.4, 0][i]!),
          );
          expect(mark.items[0]!.bounds.x2).toBeLessThan(0);
          expect(mark.items[4]!.bounds.x1).toBeGreaterThan(pane.width);
        },
      );
    });

    it('keeps a crossing line and its outlying markers in the scene items', async () => {
      await fitted(
        { columns: [f.units.continuous], rows: [f.revenue.continuous], axes: [fixed, { field: f.revenue, visible: false, grid: false }], layers: [{ mark: 'line', markers: true }] },
        [{ units: 10, revenue: 20 }, { units: 150, revenue: 80 }],
        (c, view, svg) => {
          expect(unitsOf(c.spec).every((u) => markProps(u)['clip'] === true)).toBe(true);
          expect(svg.match(/clip-path="url\(#/g)).toHaveLength(2);
          const { mark, pane } = layerMarks(view).find(({ mark }) => mark.marktype === 'symbol')!;
          expect(pane.width).toBeGreaterThanOrEqual(SIZE.width - 3);
          expect(mark.items.map((i) => i.datum?.['units'])).toEqual([10, 150]);
          expect(mark.items[0]!.bounds.x2).toBeLessThan(0);
          expect(mark.items[1]!.bounds.x1).toBeGreaterThan(pane.width);
        },
      );
    });

    it('clips labels, zero lines and reference lines along with the mark', async () => {
      await fitted(
        {
          ...regionByUnits,
          headers,
          axes: [{ ...fixed, zeroLine: true }],
          layers: [{ mark: 'circle', label: f.fruit.discrete }],
          referenceLines: [{ axis: f.units, value: 110 }],
        },
        [{ region: 'North', fruit: 'Label at the edge', units: 100 }],
        (c, view, svg) => {
          const units = unitsOf(c.spec);
          expect(units.map(markOf)).toEqual(['circle', 'text', 'rule', 'rule']);
          expect(units.every((u) => markProps(u)['clip'] === true)).toBe(true);
          expect(svg.match(/clip-path="url\(#/g)).toHaveLength(units.length);
          const { mark, pane } = layerMarks(view).find(({ mark }) => mark.marktype === 'text')!;
          expect(pane.width).toBeGreaterThanOrEqual(SIZE.width - 3);
          expect(mark.items[0]!.bounds.x2).toBeGreaterThan(pane.width);
          expect(mark.bounds.x2).toBeCloseTo(pane.width);
        },
      );
    });

    it.each([
      { bounds: { min: 50, max: 100 }, clips: true },
      { bounds: { min: 50, max: 100, visible: false }, clips: true },
      { bounds: { min: -100, max: -50 }, clips: true },
      { bounds: { min: -100, max: 0 }, clips: false },
      { bounds: { min: -50, max: 100, includeZero: false }, clips: false },
    ])('clips a circle when its range leaves out zero, on a drawn axis and on a hidden one ($bounds)', ({ bounds, clips }) => {
      const c = compile({ ...regionByUnits, layers: [{ mark: 'circle' }], axes: [{ field: f.units, ...bounds }] });
      const unit = firstMarkUnit(c);
      expect(markProps(unit)['clip']).toBe(clips ? true : undefined);
      expect(enc(unit, 'x')['scale']).toMatchObject({ zero: !clips && !('includeZero' in bounds), domain: [bounds.min, bounds.max] });
    });

    it('keeps zero below zero for an unstacked area and for a bar beside another mark, not for a percent stack', async () => {
      const below = [{ field: f.units, min: -100, max: -50 }];
      const area = { columns: [f.month.continuous], rows: [f.units.continuous], layers: [{ mark: 'area', stack: 'off' }], axes: below } as const;
      const beside = compile({ ...regionByUnits, layers: [{ mark: 'bar', stack: 'off' }, { mark: 'circle' }], axes: below });
      const after = compile({ ...regionByUnits, layers: [{ mark: 'circle' }, { mark: 'bar', stack: 'off' }], axes: below });
      const percent = compile({ ...regionByUnits, layers: [{ mark: 'bar', stack: 'percent' }], axes: [{ field: f.units, min: -1, max: -0.5 }] });
      for (const c of [beside, after]) expect(unitsOf(c.spec).every((u) => !('clip' in markProps(u)))).toBe(true);
      expect(markProps(firstMarkUnit(percent))['clip']).toBe(true);
      await fitted(area, byMonthRegion, (c, view) => {
        expect(unitsOf(c.spec).every((u) => !('clip' in markProps(u)))).toBe(true);
        expect((view.scale('y') as { domain: () => number[] }).domain()).toEqual([-100, 0]);
      });
    });

    it('keeps and clips a positive fixed range on a percent stack', async () => {
      await fitted(
        { ...regionByUnits, headers, axes: [{ ...fixed, min: 0.5, max: 1 }], layers: [{ mark: 'bar', stack: 'percent', color: f.fruit.discrete }] },
        [{ region: 'North', fruit: 'A', units: 1 }, { region: 'North', fruit: 'B', units: 2 }],
        (c, view) => {
          expect(markProps(firstMarkUnit(c))['clip']).toBe(true);
          expect((view.scale('x') as { domain: () => number[] }).domain()).toEqual([0.5, 1]);
        },
      );
    });

    it('clips an area on a positive fixed range', async () => {
      await fitted(
        { columns: [f.month.continuous], rows: [f.units.continuous], axes: [fixed], layers: [{ mark: 'area', stack: 'off' }] },
        byMonthRegion,
        (c, view, svg) => {
          expect(markProps(firstMarkUnit(c))['clip']).toBe(true);
          expect((view.scale('y') as { domain: () => number[] }).domain()).toEqual([50, 100]);
          expect(svg).toMatch(/class="mark-area role-mark rfm_layer_[^"]*"[^>]*clip-path="url\(#/);
        },
      );
    });

    it.each([[10, 150], [30, 70]])('clips a reference band from %i to %i and its edges', (from, to) => {
      const c = compile({ ...regionByUnits, layers: [{ mark: 'circle' }], axes: [{ field: f.units, min: 50, max: 100 }], referenceBands: [{ axis: f.units, from, to, edges: { color: '#000' } }] });
      expect(unitsOf(c.spec).map(markOf)).toEqual(['rect', 'rule', 'rule', 'circle']);
      expect(unitsOf(c.spec).every((u) => markProps(u)['clip'] === true)).toBe(true);
    });

    it('does not clip a pane for the bounds of a discrete number', () => {
      const c = compile({ rows: [f.region.discrete], columns: [f.units.discrete], layers: [{ mark: 'circle' }], axes: [{ field: f.units, min: 50, max: 100 }] });
      expect(unitsOf(c.spec).every((u) => !('clip' in markProps(u)))).toBe(true);
    });

    it('clips only the fixed panes in a faceted chart, not the pane dividers', async () => {
      await fitted(
        {
          rows: [f.half.discrete, f.region.discrete],
          columns: [f.units.continuous, f.revenue.continuous],
          layers: [{ mark: 'bar' }],
          axes: [fixed, { field: f.revenue, visible: false, grid: false }],
          dividers: [{ shelf: 'columns', level: 1 }],
        },
        [
          { half: 'H1', region: 'North', units: 40, revenue: 30 },
          { half: 'H2', region: 'South', units: 120, revenue: 50 },
        ],
        (c, view, svg) => {
          const units = unitsOf(c.spec);
          const bars = units.filter((u) => markOf(u) === 'bar');
          const dividers = units.filter((u) => String(u['name']).startsWith('rfm_divider_'));
          expect(bars.map((u) => markProps(u)['clip'])).toEqual([true, undefined]);
          expect(dividers).not.toHaveLength(0);
          expect(dividers.every((u) => !('clip' in markProps(u)))).toBe(true);
          expect(svg).not.toMatch(/class="[^"]*rfm_divider_[^"]*"[^>]*clip-path=/);
          const names = bars.map((unit) => `${String(unit['name'])}_marks`);
          const rectangles = layerMarks(view).filter(({ mark }) => names.includes(mark.name));
          expect(rectangles).toHaveLength(4);
          const fixedBars = rectangles.filter(({ mark }) => mark.clip);
          expect(fixedBars).toHaveLength(2);
          expect(fixedBars.every(({ pane }) => pane.width > 100)).toBe(true);
          expect(fixedBars.some(({ mark }) => mark.items[0]!.bounds.x1 < 0)).toBe(true);
          expect(fixedBars.some(({ mark, pane }) => mark.items[0]!.bounds.x2 > pane.width)).toBe(true);
        },
      );
    });

    it.each([
      { synchronized: true, secondary: false, clips: [true, true] },
      { synchronized: true, secondary: true, clips: [false, false] },
      { synchronized: false, secondary: false, clips: [true, false] },
    ])('clips only the slots governed by a fixed axis ($synchronized, secondary=$secondary)', ({ synchronized, secondary, clips }) => {
      const c = compile({
        rows: [f.region.discrete],
        columns: [dualAxis(f.units.continuous, f.revenue.continuous, { synchronized })],
        layers: [{ mark: 'circle', measure: f.units }, { mark: 'square', measure: f.revenue }],
        axes: [{ ...fixed, field: secondary ? f.revenue : f.units }],
      });
      expect(['circle', 'square'].map((mark) => markProps(firstMarkUnit(c, mark))['clip'] === true)).toEqual(clips);
    });

    /** The centres the evidence states of a chart's marks, as fractions of the pane that draws each, along one axis. */
    async function stated(desc: Omit<ChartDescription, 'id'>, data: readonly Row[], horizontal = true): Promise<number[]> {
      let out: number[] = [];
      await fitted(desc, data, (c, view) => {
        const drawn = drawAllTooltips(c, view, document.createElement('div'));
        drawn.dispose();
        const origin = surfaceOrigin(view)[horizontal ? 0 : 1];
        const { pane } = layerMarks(view)[0]!;
        out = drawn.marks.map((m) => ((horizontal ? m.x : m.y) - origin) / (horizontal ? pane.width : pane.height));
      });
      return out;
    }

    it.each([true, false])('states the centre of the part of a mark its pane shows (horizontal=$0)', async (horizontal) => {
      const bars = (values: readonly number[], axis: Partial<typeof fixed> = {}): Promise<number[]> =>
        stated(
          {
            columns: [horizontal ? f.units.continuous : f.region.discrete],
            rows: [horizontal ? f.region.discrete : f.units.continuous],
            layers: [{ mark: 'bar', tooltip: [f.units.continuous] }],
            axes: [{ ...fixed, ...axis, reversed: !horizontal }],
            headers,
          },
          values.map((units, i) => ({ region: `Region ${i}`, units })),
          horizontal,
        );
      // Cut at the low end, at both ends, and wholly outside: the last has no shown part and keeps its own centre.
      const centres = await bars([75, 120, 40]);
      expect(centres.map((v, i) => v - [0.25, 0.5, -0.6][i]!).every((d) => Math.abs(d) < 0.01)).toBe(true);
      // A range that holds zero clips nothing: the box runs past the pane and its centre is the whole box's.
      expect((await bars([120], { min: 0 }))[0]).toBeCloseTo(0.6, 2);
    });

    it('cuts a box only to a pane that clips it, and never makes one up', () => {
      const group = { width: 100, height: 100 };
      const cut = { x1: -50, y1: 10, x2: 50, y2: 20 };
      const outside = { x1: -50, y1: 10, x2: -1, y2: 20 };
      expect(shownBox({ clip: true, group }, cut)).toEqual({ ...cut, x1: 0 });
      // Past each side of the pane, and touching each side: nothing of the box is shown.
      for (const whole of [
        outside,
        { x1: 101, y1: 10, x2: 150, y2: 20 },
        { x1: 10, y1: -50, x2: 20, y2: -1 },
        { x1: 10, y1: 101, x2: 20, y2: 150 },
        { ...outside, x2: 0 },
        { x1: 100, y1: 10, x2: 150, y2: 20 },
        { x1: 10, y1: -50, x2: 20, y2: 0 },
        { x1: 10, y1: 100, x2: 20, y2: 150 },
      ])
        expect(shownBox({ clip: true, group }, whole)).toEqual(whole);
      expect(shownBox({ clip: true, group }, undefined)).toBeUndefined();
      for (const mark of [{ group }, { clip: () => 'M0,0', group }, { clip: true }, { clip: true, group: {} }]) expect(shownBox(mark, cut)).toEqual(cut);
    });

    it('cuts a mark to its own pane, not to the chart, and leaves the keyboard tooltip where it was', async () => {
      const data = ['East', 'West'].flatMap((region) => [75, 120].map((units, i) => ({ region, fruit: `Fruit ${i}`, units })));
      await fitted(
        { columns: [f.region.discrete, f.units.continuous], rows: [f.fruit.discrete], axes: [fixed], layers: [{ mark: 'bar', tooltip: [f.units.continuous] }] },
        data,
        (c, view) => {
          const { width } = layerMarks(view).find(({ mark }) => mark.marktype === 'rect')!.pane;
          const drawn = drawAllTooltips(c, view, document.createElement('div'));
          drawn.dispose();
          const [a, b, second] = [0, 1, 2].map((i) => drawn.marks[i]!.x) as [number, number, number];
          expect((b - a) / width).toBeCloseTo(0.25, 2);
          expect((drawn.marks[3]!.x - second) / width).toBeCloseTo(0.25, 2);
          const svg = document.createElement('div');
          expect((focusTooltip(c, view, svg, 1)!.x - focusTooltip(c, view, svg, 0)!.x) / width).toBeCloseTo(0.9, 2);
        },
      );
    });

    it('states the centre of a label drawn as runs from the shown part of all its runs', async () => {
      const [big, small] = [textStyle({ fontSize: 20 }), textStyle({ fontSize: 9 })];
      const [centre] = await stated(
        { columns: [f.units.continuous], axes: [fixed], layers: [{ mark: 'text', labelText: text`${big}wide run ${small}x`, tooltipText: text`Units: ${f.units}` }] },
        [{ units: 100 }],
      );
      expect(centre).toBeLessThan(1);
      expect(centre).toBeGreaterThan(0.8);
    });

    it('keeps a negative unstacked bar uncut but clips a negative stack', async () => {
      for (const stack of ['on', 'off'] as const) {
        await fitted(
          { ...regionByUnits, axes: [{ ...fixed, min: -100, max: -50 }], headers, layers: [{ mark: 'bar', stack }] },
          [{ region: 'North', units: -75 }],
          (c, view, svg) => {
            const clipped = stack === 'on';
            expect(markProps(firstMarkUnit(c))['clip']).toBe(clipped ? true : undefined);
            expect((view.scale('x') as { domain: () => number[] }).domain()).toEqual(clipped ? [-100, -50] : [-100, 0]);
            expect(svg.includes('clip-path="url(#')).toBe(clipped);
            const { mark, pane } = layerMarks(view).find(({ mark }) => mark.marktype === 'rect')!;
            expect(pane.width).toBeGreaterThanOrEqual(SIZE.width - 3);
            expect(mark.items[0]!.bounds.x1 / pane.width).toBeCloseTo(clipped ? 0.5 : 0.25);
            expect(mark.items[0]!.bounds.x2 / pane.width).toBeCloseTo(clipped ? 2 : 1);
          },
        );
      }
    });
  });

  it('over no rows, fixes the domain (keeping a fixed end) and hides the axis', () => {
    const none = (axes: ChartDescription['axes']): J => enc(firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'bar' }], axes }, [])), 'x');
    expect(none(undefined)).toMatchObject({ scale: { domain: [0, 1] }, axis: null });
    expect(none([{ field: f.units, max: 50 }])['scale']).toEqual({ domain: [49, 50] });
    expect(none([{ field: f.units, scale: 'log' }])['scale']).toEqual({ type: 'log', domain: [1, 10] });
  });

  it('reverses and uses a log scale (never with zero), dropping overlapping log labels', () => {
    expect(axisOf({ reversed: true })['scale']).toMatchObject({ reverse: true });
    const log = axisOf({ scale: 'log' });
    expect(log['scale']).toEqual({ type: 'log' });
    expect(log['axis']).toMatchObject({ labelOverlap: 'greedy' });
  });

  it('hides the axis, its title or its grid lines', () => {
    expect(axisOf({ visible: false, grid: false })['axis']).toBeNull();
    expect(axisOf({ title: null, grid: false, tickCount: 4, format: formats.currency })['axis']).toEqual({
      title: null,
      format: 'rfm.currency',
      formatType: 'rfmFormat',
      grid: false,
      domain: false,
      tickCount: 4,
    });
  });

  it('keeps the grid lines of a hidden axis at the ticks it would draw, and none along a date axis by default', () => {
    expect(axisOf({ visible: false, grid: { color: '#e6e6e6' }, tickCount: 4 })['axis']).toEqual({
      title: null,
      labels: false,
      ticks: false,
      domain: false,
      grid: true,
      gridColor: '#e6e6e6',
      tickCount: 4,
    });
    const gantt = (axis: Partial<AxisDescription>): J =>
      enc(firstMarkUnit(compile({ rows: [t.task.discrete], columns: [t.start.continuous], layers: [{ mark: 'gantt', size: t.days.continuous }], axes: [{ field: t.start, ...axis }] }, tasks)), 'x');
    expect(gantt({})['axis']).toMatchObject({ grid: false });
    expect(gantt({ visible: false })['axis']).toBeNull();
    expect(gantt({ visible: false, grid: true })['axis']).toMatchObject({ labels: false, grid: true, values: {} });
    expect(gantt({ visible: false, grid: true })['axis']).not.toHaveProperty('labelExpr');
    expect((compile({ ...regionByUnits, layers: [{ mark: 'bar' }] }).spec['config'] as J)['axis']).toMatchObject({ gridColor: '#f2f2f2' });
  });

  it('keeps date ticks at least one unit of the date format apart', () => {
    const u = firstMarkUnit(compile({ rows: [t.task.discrete], columns: [t.start.continuous], layers: [{ mark: 'gantt', size: t.days.continuous }], axes: [{ field: t.start, format: formats.monthYear }] }, tasks));
    const axis = enc(u, 'x')['axis'] as J;
    expect(axis).toMatchObject({ format: 'rfm.month-year' });
    expect(String((axis['values'] as J)['expr'])).toMatch(/, "month"\)$/);
  });

  it('hides or recolors the axis line, the ticks and the grid lines', () => {
    expect(axisOf({ ruler: false, ticks: { color: '#595959' }, grid: { color: '#b4b4b4' } })['axis']).toMatchObject({
      domain: false,
      ticks: true,
      tickColor: '#595959',
      grid: true,
      gridColor: '#b4b4b4',
    });
  });

  it('draws a zero line as a rule at zero, in its own color when given', () => {
    const rule = (zeroLine: AxisDescription['zeroLine']): J => {
      const c = compile({ ...regionByUnits, layers: [{ mark: 'bar' }], axes: [{ field: f.units, zeroLine }] });
      return unitsOf(c.spec).find((u) => markOf(u) === 'rule') as J;
    };
    expect(enc(rule(true), 'x')).toMatchObject({ datum: 0 });
    expect(rule({ color: '#d4d4d4' })['mark']).toMatchObject({ color: '#d4d4d4' });
    expect(rule({ pattern: 'dotted' })['mark']).toMatchObject({ color: '#8c8c8c', strokeDash: [1, 1] });
  });

  it('dashes or dots an axis line in Tableau lengths, and leaves a solid one plain', () => {
    const axis = (a: Partial<AxisDescription>): J => enc(firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'bar' }], axes: [{ field: f.units, ...a }] })), 'x')['axis'] as J;
    expect(axis({ grid: { color: '#d4d4d4', pattern: 'dotted' }, ruler: { pattern: 'dashed' } })).toMatchObject({ grid: true, gridColor: '#d4d4d4', gridDash: [1, 1], domain: true, domainDash: [3, 1] });
    expect(axis({ grid: { pattern: 'solid' } })).not.toHaveProperty('gridDash');
  });

  it('draws a ruler inside the pane, at its width along the bottom, with the labels where they were', () => {
    expect(axisOf({ ruler: true })['axis']).toMatchObject({ domain: true, offset: -1, labelPadding: 3 });
    expect(axisOf({ ruler: true })['axis']).not.toHaveProperty('domainWidth');
    expect(axisOf({ ruler: { color: '#d4d4d4', width: 2 } })['axis']).toMatchObject({ domain: true, domainColor: '#d4d4d4', domainWidth: 2, offset: -1.5, labelPadding: 3.5 });
    expect(axisOf({ ruler: false })['axis']).not.toHaveProperty('offset');
    const topAxis = (ruler: AxisDescription['ruler']): J => {
      const c = compile({ rows: [f.region.discrete], columns: [dualAxis(f.units.continuous, f.revenue.continuous)], layers: [{ mark: 'circle', measure: f.units }, { mark: 'circle', measure: f.revenue }], axes: [{ field: f.revenue, ruler }] });
      return unitsOf(c.spec).map((u) => (u['encoding'] as J | undefined)?.['x'] as J | undefined).find((x) => (x?.['axis'] as J | undefined)?.['orient'] === 'top')?.['axis'] as J;
    };
    expect(topAxis(true)).not.toHaveProperty('offset');
    expect(topAxis({ width: 2 })).toMatchObject({ domainWidth: 2, offset: -0.5, labelPadding: 2.5 });
    const columns = firstMarkUnit(compile({ rows: [f.units.continuous], columns: [f.region.discrete], layers: [{ mark: 'bar' }], axes: [{ field: f.units, ruler: { width: 2 } }] }));
    expect(enc(columns, 'y')['axis']).not.toHaveProperty('offset');
    expect(enc(columns, 'y')['axis']).not.toHaveProperty('domainWidth');
    // The headers' edge takes the axis's ruler, at its width.
    expect(enc(columns, 'x')['axis']).toMatchObject({ domain: true, domainWidth: 2, offset: -1.5, labelPadding: 3.5 });
    expect(enc(firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'bar' }], axes: [{ field: f.units, ruler: true }] })), 'y')['axis']).toMatchObject({ domain: true });
    expect((compile({ ...regionByUnits, layers: [{ mark: 'bar' }] }).spec['config'] as J)['axis']).toMatchObject({ domainColor: '#f5f5f5' });
  });

  it('draws no ruler the workbook does not set, on an axis or on the headers', () => {
    const bars = (ruler: AxisDescription['ruler']): J => firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'bar' }], axes: ruler === undefined ? [] : [{ field: f.units, ruler }] }));
    // Unset: neither the axis nor the headers' edge is ruled.
    expect(enc(bars(undefined), 'x')['axis']).toMatchObject({ domain: false });
    expect(enc(bars(undefined), 'y')['axis']).toMatchObject({ domain: false });
    // Hidden: the same.
    expect(enc(bars(false), 'x')['axis']).toMatchObject({ domain: false });
    expect(enc(bars(false), 'y')['axis']).toMatchObject({ domain: false });
    // Set: the headers' edge takes the axis's ruler.
    expect(enc(bars({ color: '#595959' }), 'x')['axis']).toMatchObject({ domain: true, domainColor: '#595959' });
    expect(enc(bars({ color: '#595959' }), 'y')['axis']).toMatchObject({ domain: true, domainColor: '#595959' });
  });

  it('rules no header of a text table', () => {
    const u = firstMarkUnit(compile({ rows: [f.region.discrete], columns: [f.month.discrete], layers: [{ mark: 'text', label: f.units.continuous }] }, byMonthRegion));
    expect(enc(u, 'x')['axis']).toMatchObject({ domain: false });
    expect(enc(u, 'y')['axis']).toMatchObject({ domain: false });
  });

  it('hides headers or formats and rotates their labels', () => {
    const u = firstMarkUnit(compile({ columns: [f.month.discrete], rows: [f.units.continuous], layers: [{ mark: 'bar' }], headers: [{ field: f.month, format: formats.month, labelAngle: -45, title: null }] }, byMonthRegion));
    expect(enc(u, 'x')['axis']).toMatchObject({ title: null, format: 'rfm.month', labelAngle: -45 });
    const hidden = firstMarkUnit(compile({ ...regionByUnits, layers: [{ mark: 'bar' }], headers: [{ field: f.region, visible: false }] }));
    expect(enc(hidden, 'y')['axis']).toBeNull();
  });
});

describe('dividers', () => {
  const dividers = (c: CompiledGrammar, shelf: string): J[] => unitsOf(c.spec).filter((u) => String(u['name']).startsWith(`rfm_divider_${shelf}_`));
  const halves = { rows: [f.half.discrete, f.region.discrete], columns: [f.units.continuous], layers: [{ mark: 'bar' as const }] };

  it('rules the edges of a table without facets once, half a pixel inside, in the default grey', () => {
    const c = compile({ ...regionByUnits, layers: [{ mark: 'bar' }], dividers: [{ shelf: 'rows', edges: 'both' }] });
    const [start, end] = dividers(c, 'rows');
    expect(start).toMatchObject({ transform: [{ aggregate: [{ op: 'count', as: '__rfm_n' }] }], mark: { type: 'rule', color: '#cbcbcb', strokeWidth: 1, yOffset: 0.5 }, encoding: { y: { value: 0 } } });
    expect(end).toMatchObject({ mark: { yOffset: -0.5 }, encoding: { y: { value: 'height' } } });
    expect(enc(firstMarkUnit(c), 'y')['axis']).toMatchObject({ grid: false });
    const [left, ...others] = dividers(compile({ ...regionByUnits, layers: [{ mark: 'bar' }], dividers: [{ shelf: 'columns', edges: 'start', color: '#e6e6e6' }] }), 'columns');
    expect(others).toEqual([]);
    expect(left).toMatchObject({ mark: { color: '#e6e6e6', xOffset: 0.5 }, encoding: { x: { value: 0 } } });
    expect(start?.['mark']).not.toHaveProperty('strokeDash');
  });

  it('dashes the lines of a divider, across facet cells and along the grid of the band axis', () => {
    const cells = compile({ ...halves, dividers: [{ shelf: 'rows', level: 1, pattern: 'dashed' }] }, orchard);
    expect(dividers(cells, 'rows').map((u) => (u['mark'] as J)['strokeDash'])).toEqual([[3, 1], [3, 1]]);
    const band = compile({ ...halves, dividers: [{ shelf: 'rows', level: 2, color: '#898989', pattern: 'dashed' }] }, orchard);
    expect(enc(firstMarkUnit(band), 'y')['axis']).toMatchObject({ grid: true, gridColor: '#898989', gridDash: [3, 1], tickBand: 'extent' });
  });

  it('rules each facet cell that begins a group of a divided level, and the table edges', () => {
    const c = compile({ ...halves, dividers: [{ shelf: 'rows', level: 1 }] }, orchard);
    // H1: the first cell's start; H2: its start and the last cell's end.
    expect(new Map(rowsOf(c).map((r) => [r['half'], r['__rfm_div_rows']]))).toEqual(new Map([['H1', 1], ['H2', 3]]));
    const [start, end] = dividers(c, 'rows');
    expect(start?.['transform']).toEqual([{ aggregate: [{ op: 'max', field: '__rfm_div_rows', as: '__rfm_div_cell' }] }, { filter: 'datum.__rfm_div_cell % 2 === 1' }]);
    expect(end?.['transform']).toEqual([{ aggregate: [{ op: 'max', field: '__rfm_div_rows', as: '__rfm_div_cell' }] }, { filter: 'datum.__rfm_div_cell >= 2' }]);
    expect(enc(firstMarkUnit(c), 'y')['axis']).toMatchObject({ grid: false });
  });

  it('divides the members of the band axis with its grid, also where its headers are hidden', () => {
    const c = compile({ ...halves, dividers: [{ shelf: 'rows', level: 2 }] }, orchard);
    expect(enc(firstMarkUnit(c), 'y')['axis']).toMatchObject({ grid: true, gridColor: '#cbcbcb', tickBand: 'extent', ticks: false });
    const hidden = compile({ ...halves, dividers: [{ shelf: 'rows', level: 2 }], headers: [{ field: f.region, visible: false }] }, orchard);
    expect(enc(firstMarkUnit(hidden), 'y')['axis']).toEqual({ title: null, labels: false, ticks: false, domain: false, grid: true, gridColor: '#cbcbcb', tickBand: 'extent' });
  });

  it('draws nothing at level 0 without edges', () => {
    expect(dividers(compile({ ...halves, dividers: [{ shelf: 'rows' }] }, orchard), 'rows')).toEqual([]);
  });

  it('divides several axes on a shelf with a line in the pixel between their panes, and their edges outside them', () => {
    const across = { rows: [f.region.discrete], columns: [f.units.continuous, f.revenue.continuous], layers: [{ mark: 'bar' as const }] };
    const c = compile({ ...across, dividers: [{ shelf: 'columns', level: 1 }] });
    expect(spec(c)['spacing']).toBe(1);
    const [first, second] = (spec(c)['hconcat'] as J[]).map((p) => unitsOf(p).filter((u) => String(u['name']).startsWith('rfm_divider_columns_')));
    expect(first?.map((u) => [(u['encoding'] as J)['x'], (u['mark'] as J)['xOffset']])).toEqual([[{ value: 0 }, -0.5]]);
    expect(second?.map((u) => [(u['encoding'] as J)['x'], (u['mark'] as J)['xOffset']])).toEqual([
      [{ value: 0 }, -0.5],
      [{ value: 'width' }, 0.5],
    ]);
    const undivided = compile({ ...across, dividers: [{ shelf: 'columns', edges: 'both' }] });
    expect(spec(undivided)['spacing']).toBe(8);
    expect(dividers(undivided, 'columns').map((u) => (u['mark'] as J)['xOffset'])).toEqual([0.5, -0.5, 0.5, -0.5]);
  });

  it('takes one divider per shelf, at a whole level', () => {
    expect(() => compile({ ...regionByUnits, layers: [{ mark: 'bar' }], dividers: [{ shelf: 'rows' }, { shelf: 'rows', level: 1 }] })).toThrow(/rows: two dividers/);
    expect(() => compile({ ...regionByUnits, layers: [{ mark: 'bar' }], dividers: [{ shelf: 'rows', level: 1.5 }] })).toThrow(/whole number/);
  });
});

describe('reference lines and bands', () => {
  const named = (c: CompiledGrammar): Map<string, J> => new Map(unitsOf(c.spec).flatMap((u) => (typeof u['name'] === 'string' ? [[u['name'], u] as const] : [])));
  const unit = (c: CompiledGrammar, prefix: string): J => [...named(c).entries()].find(([n]) => n.startsWith(prefix) && /_\d+$/.test(n))?.[1] as J;

  it('draws constants, per-pane field values (with formatted labels) and bands', () => {
    const c = compileCase('reference-lines');
    const target = unit(c, 'rfm_ref_line_0_');
    expect(target['transform']).toEqual([{ aggregate: [{ op: 'min', field: 'target', as: '__rfm_ref_line_0_0' }], groupby: [] }]);
    expect(markProps(target)).toMatchObject({ type: 'rule', strokeDash: [3, 1] });
    const constant = unit(c, 'rfm_ref_line_1_');
    expect(constant['transform']).toEqual([{ aggregate: [{ op: 'count', as: '__rfm_n' }], groupby: [] }, { calculate: '100', as: '__rfm_ref_line_1_0' }]);
    expect(enc(constant, 'y')).toMatchObject({ field: '__rfm_ref_line_1_0' });
    const label = named(c).get(`${target['name'] as string}_label`) as J;
    expect((label['transform'] as J[]).at(-1)).toEqual({ calculate: '"Target " + rfmFormat(datum.__rfm_ref_line_0_0, "rfm.integer") + ""', as: '__rfm_ref_line_0_label' });
    const band = unit(c, 'rfm_ref_band_0_');
    expect(markProps(band)).toMatchObject({ type: 'rect', opacity: 0.35 });
    expect(enc(band, 'y2')).toEqual({ field: '__rfm_ref_band_0_1' });
    expect(c.structure.references.map((r) => [r.kind, r.scope, r.mark, r.values.map((v) => v.field ?? v.value)])).toEqual([
      ['line', 'pane', 'rfm_ref_line_0', ['target']],
      ['line', 'pane', 'rfm_ref_line_1', [100]],
      ['band', 'pane', 'rfm_ref_band_0', ['low', 'high']],
    ]);
  });

  it('computes Tableau aggregates over the marks per pane, grouped by the pane header, with styled edges', () => {
    const c = compileCase('reference-lines-computed');
    const avg = unit(c, 'rfm_ref_line_0_');
    expect((avg['transform'] as J[]).at(-1)).toEqual({ aggregate: [{ op: 'mean', field: 'units', as: '__rfm_ref_line_0_0' }], groupby: ['region'] });
    expect(markProps(avg)).toMatchObject({ type: 'rule', color: '#555555', strokeDash: [1, 1] });
    const band = unit(c, 'rfm_ref_band_0_');
    expect(((band['transform'] as J[]).at(-1)?.['aggregate'] as J[]).map((a) => a['op'])).toEqual(['min', 'min']);
    expect(markProps(band)).toMatchObject({ type: 'rect', color: '#f9f9f9', opacity: 1 });
    const edges = [...named(c).keys()].filter((n) => n.startsWith(band['name'] as string) && n !== band['name']);
    expect(edges).toEqual([`${band['name'] as string}_from`, `${band['name'] as string}_to`]);
    expect(markProps(named(c).get(edges[0] as string) as J)).toMatchObject({ type: 'rule', color: '#898989', strokeDash: [3, 1] });
    expect(c.structure.references.map((r) => [r.kind, r.scope, r.values.map((v) => v.aggregate), r.stroke?.pattern ?? null, r.fill])).toEqual([
      ['line', 'pane', ['average'], 'dotted', null],
      ['band', 'table', ['minimum', 'maximum'], 'dashed', { color: '#f9f9f9', opacity: 1 }],
    ]);
  });

  it('computes a per-cell value per header member, spanning its band', () => {
    const c = compileCase('reference-lines-per-cell');
    const ref = unit(c, 'rfm_ref_line_0_');
    expect((ref['transform'] as J[]).at(-1)).toMatchObject({ groupby: ['region'] });
    expect(enc(ref, 'x')).toMatchObject({ field: 'region', bandPosition: 0 });
    expect(enc(ref, 'x2')).toEqual({ field: 'region', bandPosition: 1 });
  });

  it('computes a table-wide value over all rows before the facet splits them', () => {
    const units = byMonthRegion.map((r) => r['units'] as number);
    for (const [value, expected] of [
      [f.units.continuous, Math.min(...units)],
      [sum(f.units.continuous), units.reduce((s, x) => s + x, 0)],
      [maximum(f.units.continuous), Math.max(...units)],
    ] as const) {
      const c = compile({ columns: [f.region.discrete, f.month.continuous], rows: [f.units.continuous], layers: [{ mark: 'line' }], referenceLines: [{ axis: f.units, value, scope: 'table' }] }, byMonthRegion);
      const field = ((unit(c, 'rfm_ref_line_0_')['transform'] as J[]).at(-1)?.['aggregate'] as J[])[0]?.['field'] as string;
      expect(new Set(rowsOf(c).map((r) => r[field]))).toEqual(new Set([expected]));
    }
  });

  it('draws a median as Tableau does: of an even count, the mean of the middle two', () => {
    const rows = [1, 20, 2, 10].map((units, i) => ({ region: `R${i}`, units }));
    const desc = (scope: 'table' | 'pane'): Omit<ChartDescription, 'id'> => ({
      columns: [f.region.discrete],
      rows: [f.units.continuous],
      layers: [{ mark: 'bar' }],
      referenceLines: [{ axis: f.units, value: median(f.units.continuous), scope }],
    });
    const table = compile(desc('table'), rows);
    const field = ((unit(table, 'rfm_ref_line_0_')['transform'] as J[]).at(-1)?.['aggregate'] as J[])[0]?.['field'] as string;
    expect(new Set(rowsOf(table).map((r) => r[field]))).toEqual(new Set([6]));
    const pane = unit(compile(desc('pane'), rows), 'rfm_ref_line_0_');
    expect(((pane['transform'] as J[]).at(-1)?.['aggregate'] as J[])[0]).toMatchObject({ op: 'median', field: 'units' });
  });

  it('reads a parameter value as the reference value the chart draws at', () => {
    expect(inputReference(2.5)).toBe(2.5);
    expect(inputReference(7n)).toBe(7);
    expect(inputReference('2024-03-01')).toEqual(new Date(Date.UTC(2024, 2, 1)));
    // A date and time carries no zone; the chart reads its dates in UTC.
    expect(inputReference('2024-03-01T08:30:00')).toEqual(new Date(Date.UTC(2024, 2, 1, 8, 30)));
  });

  it('keeps the zone a parameter date and time names, and reads a large integer as a number', () => {
    expect(inputReference('2024-03-01T08:30:00Z')).toEqual(new Date(Date.UTC(2024, 2, 1, 8, 30)));
    expect(inputReference('2024-03-01T08:30:00+02:00')).toEqual(new Date(Date.UTC(2024, 2, 1, 6, 30)));
    expect(inputReference('2024-03-01T08:30:00-05:00')).toEqual(new Date(Date.UTC(2024, 2, 1, 13, 30)));
    expect(inputReference(2n ** 53n - 1n)).toBe(Number.MAX_SAFE_INTEGER);
  });

  it('extends a dual axis shared across facet cells to a reference value beyond the marks', () => {
    const c = compile(
      {
        columns: [f.region.discrete, f.month.continuous],
        rows: [dualAxis(f.units.continuous, f.revenue.continuous, { synchronized: true })],
        layers: [
          { mark: 'line', measure: f.units },
          { mark: 'circle', measure: f.revenue },
        ],
        referenceLines: [{ axis: f.units, value: 1e6, scope: 'table' }],
      },
      byMonthRegion,
    );
    const domain = enc(firstMarkUnit(c, 'line'), 'y')['scale'] as J;
    const end = (domain['domain'] as number[])[1] as number;
    expect(end).toBeGreaterThan(1e6);
    expect(end).toBeLessThan(1.06e6);
  });

  it('draws a reference once per pane when a dual axis shows its field on both sides', () => {
    const named = (c: CompiledGrammar, prefix: string): J[] => unitsOf(spec(c)).filter((u) => typeof u['name'] === 'string' && u['name'].startsWith(prefix));
    const twice = compile({
      columns: [f.region.discrete],
      rows: [dualAxis(f.units.continuous, f.units.continuous, { synchronized: true })],
      layers: [
        { mark: 'line', measure: f.units },
        { mark: 'circle', measure: f.units },
      ],
      referenceLines: [{ axis: f.units, value: average(f.units.continuous) }],
      referenceBands: [{ axis: f.units, from: minimum(f.units.continuous), to: maximum(f.units.continuous) }],
    });
    expect(named(twice, 'rfm_ref_line_0_')).toHaveLength(1);
    expect(named(twice, 'rfm_ref_band_0_').filter((u) => markOf(u) === 'rect')).toHaveLength(1);
    const apart = compile({
      columns: [f.region.discrete],
      rows: [dualAxis(f.units.continuous, f.revenue.continuous)],
      layers: [
        { mark: 'bar', measure: f.units },
        { mark: 'circle', measure: f.revenue },
      ],
      referenceLines: [{ axis: f.revenue, value: average(f.revenue.continuous) }],
    });
    expect(named(apart, 'rfm_ref_line_0_')).toHaveLength(1);
    const shared = compile(
      {
        columns: [f.month.continuous],
        rows: [f.region.discrete, dualAxis(f.units.continuous, f.revenue.continuous)],
        layers: [
          { mark: 'line', measure: f.units },
          { mark: 'line', measure: f.revenue },
        ],
        referenceLines: [{ axis: f.month, value: new Date('2024-02-01'), scope: 'pane' }],
        referenceBands: [{ axis: f.month, from: new Date('2024-01-01'), to: new Date('2024-02-01') }],
      },
      byMonthRegion,
    );
    expect(named(shared, 'rfm_ref_line_0_')).toHaveLength(1);
    expect(named(shared, 'rfm_ref_band_0_').filter((u) => markOf(u) === 'rect')).toHaveLength(1);
  });

  it('nests a band whose pairs are not a cross product under a reference per pane or cell, a value per pane computed over the pane', () => {
    const group = field('group', 'string');
    const item = field('item', 'string');
    const value = field('value', 'number');
    const data = [
      { group: 'A', item: 'a1', value: 5 },
      { group: 'B', item: 'b1', value: 3 },
      { group: 'B', item: 'b2', value: 4 },
      { group: 'B', item: 'b3', value: 2 },
    ];
    const chart = (ref: ChartDescription['referenceLines']): CompiledGrammar =>
      compile({ rows: [group.discrete, item.discrete], columns: [value.continuous], layers: [{ mark: 'bar' }], referenceLines: ref }, data);
    const aggregate = (c: CompiledGrammar): J => ((unit(c, 'rfm_ref_line_0_')['transform'] as J[]).at(-1)?.['aggregate'] as J[])[0] as J;

    const constant = chart([{ axis: value, value: 4.5 }]);
    expect(constant.layout.rows).toBe(4);
    expect(unit(constant, 'rfm_ref_line_0_')['transform']).toContainEqual({ calculate: '4.5', as: '__rfm_ref_line_0_0' });

    const pane = chart([{ axis: value, value: average(value.continuous) }]);
    expect(pane.layout.rows).toBe(4);
    const paneValue = aggregate(pane);
    expect(paneValue['op']).toBe('min');
    expect(paneValue['field']).toMatch(/^__rfm_pane_/);
    expect(rowsOf(pane).map((r) => [r['item'], r[paneValue['field'] as string]])).toEqual([
      ['a1', 5],
      ['b1', 3],
      ['b2', 3],
      ['b3', 3],
    ]);

    // Per cell, a nested facet's cell is the pair: Vega-Lite's aggregate per facet cell is the value.
    const cell = chart([{ axis: value, value: average(value.continuous), scope: 'cell' }]);
    expect(cell.layout.rows).toBe(4);
    expect(aggregate(cell)).toMatchObject({ op: 'mean', field: 'value' });
    expect((unit(cell, 'rfm_ref_line_0_')['encoding'] as J)['y']).toBeUndefined();
  });

  it('keeps the shared band across an axis independent per pane, which a cell per pair would make independent per pair', () => {
    const group = field('group', 'string');
    const item = field('item', 'string');
    const value = field('value', 'number');
    const data = [
      { group: 'A', item: 'a1', value: 5 },
      { group: 'B', item: 'b1', value: 3 },
      { group: 'B', item: 'b2', value: 4 },
    ];
    const c = compile({ rows: [group.discrete, item.discrete], columns: [value.continuous], layers: [{ mark: 'bar' }], axes: [{ field: value, independent: true }] }, data);
    expect(c.layout.rows).toBe(2);
    expect(enc(firstMarkUnit(c, 'bar'), 'y')['field']).toBe('item');
  });
});

describe('selection model', () => {
  it('reports the discrete dimensions on shelves and the marks card, and drops band positions for a whole line', () => {
    const c = compile({ columns: [f.month.continuous], rows: [f.units.continuous], layers: [{ mark: 'line', color: f.region.discrete, detail: f.fruit.discrete }] }, orchard);
    expect(c.selection).toEqual({ fields: ['region', 'fruit'], positionFields: [] });
    expect(compileCase('bar-stacked').selection).toEqual({ fields: ['region', 'fruit'], positionFields: ['region'] });
  });

  it('reports the given fields with selectBy', () => {
    expect(compile({ ...regionByUnits, layers: [{ mark: 'bar' }], selectBy: [f.region, f.units] }).selection.fields).toEqual(['region', 'units']);
  });
});

describe('probe structure', () => {
  const unsetStyle = { bold: null, italic: null, underline: null, fontFamily: null, fontSize: null, color: null, align: null };

  it('reports shelves, layers and pane bindings as declared', () => {
    const c = compileCase('bar-stacked');
    expect(c.structure.columns).toEqual([{ field: 'region', kind: 'discrete', role: 'dimension', dualAxis: null }]);
    expect(c.structure.rows).toEqual([{ field: 'units', kind: 'continuous', role: 'measure', dualAxis: null }]);
    expect(c.structure.layers).toEqual([
      {
        mark: 'bar',
        measure: null,
        stack: 'on',
        encodings: [
          { channel: 'color', field: 'fruit', kind: 'discrete' },
          { channel: 'label', field: 'units', kind: 'continuous' },
          { channel: 'tooltip', field: 'fruit', kind: 'discrete' },
          { channel: 'tooltip', field: 'region', kind: 'discrete' },
          { channel: 'tooltip', field: 'units', kind: 'continuous' },
        ],
        label: [{ field: 'units' }],
        labelStyles: [null],
        labelBase: unsetStyle,
        tooltip: [{ field: 'fruit' }, ' in ', { field: 'region' }, ': ', { field: 'units' }, ' units'],
        tooltipStyles: [null, null, null, null, null, null],
      },
    ]);
  });

  it("reports a mixed label's declared styles in part order, apart from the base", () => {
    const large = textStyle({ fontSize: 18, color: '#a6304f' });
    const caption = textStyle({ bold: false, italic: true, underline: true, align: 'right' });
    const c = compile({ ...regionByUnits, layers: [{
      mark: 'bar',
      labelText: text`${large}${f.units}${baseStyle}\n${caption}Crates packed`,
      labelStyle: { fontWeight: 'bold', fontFamily: 'Verdana', fontSize: 11, color: '#39546C' },
    }] });
    const layer = c.structure.layers[0];
    expect(layer?.label).toEqual([{ field: 'units' }, '\n', 'Crates packed']);
    expect(layer?.labelStyles).toEqual([
      { ...unsetStyle, fontSize: 18, color: '#a6304f' },
      null,
      { ...unsetStyle, bold: false, italic: true, underline: true, align: 'right' },
    ]);
    expect(layer?.labelBase).toEqual({ ...unsetStyle, bold: true, fontFamily: 'Verdana', fontSize: 11, color: '#39546C' });
  });

  it("reports a uniform label's run styles as written, even when drawing folds them", () => {
    const large = textStyle({ fontSize: 18 });
    const c = compile({ ...regionByUnits, layers: [{
      mark: 'bar',
      labelText: text`${large}${f.units}\nCrates packed`,
      labelStyle: { fontWeight: 'normal', fontFamily: 'Verdana' },
    }] });
    const layer = c.structure.layers[0];
    const run = { ...unsetStyle, fontSize: 18 };
    expect(layer?.labelStyles).toEqual([run, run]);
    expect(layer?.labelBase).toEqual({ ...unsetStyle, fontFamily: 'Verdana' });
  });

  it('reports null styles for absent and hidden labels without dropping a declared base', () => {
    const c = compile({ ...regionByUnits, layers: [
      { mark: 'bar' },
      { mark: 'bar', labelText: text`Crates packed`, labelStyle: { visible: false, fontSize: 11 } },
    ] });
    const [absent, hidden] = c.structure.layers;
    expect(absent).toMatchObject({ label: null, labelStyles: null, labelBase: null });
    expect(hidden).toMatchObject({ label: null, labelStyles: null, labelBase: { ...unsetStyle, fontSize: 11 } });
  });
});

describe('display order the probe reports', () => {
  const labels = (side: { members: readonly { level: number; parent: number | null; label: string }[] }): string[] =>
    side.members.map((m) => `${m.level}:${m.parent ?? '-'}:${m.label}`);

  it('lists nested header levels depth first, each member under its parent', () => {
    const rows: Row[] = [
      { half: 'H1', region: 'East', units: 1 },
      { half: 'H1', region: 'West', units: 9 },
      { half: 'H2', region: 'East', units: 7 },
      { half: 'H2', region: 'North', units: 4 },
    ];
    const c = compile({ rows: [f.half.discrete, f.region.discrete], columns: [f.units.continuous], layers: [{ mark: 'bar' }], headers: [{ field: f.half, visible: false }, { field: f.region, order: { by: f.units, direction: 'descending', nested: true } }] }, rows);
    expect(c.structure.order.rows.levels).toEqual([{ field: 'half', visible: false }, { field: 'region', visible: true }]);
    expect(labels(c.structure.order.rows)).toEqual(['0:-:H1', '1:0:West', '1:0:East', '0:-:H2', '1:3:East', '1:3:North']);
    expect(c.structure.order.rows.complete).toBe(true);
    expect(c.structure.order.columns).toEqual({ levels: [], members: [], complete: true });
  });

  it('repeats a band the cells share under each member of the header before it', () => {
    const rows: Row[] = ['H1', 'H2'].flatMap((half) => ['West', 'East'].map((region) => ({ half, region, units: 1 })));
    const c = compile({ rows: [f.half.discrete, f.region.discrete], columns: [f.units.continuous], layers: [{ mark: 'bar' }] }, rows);
    expect(enc(firstMarkUnit(c, 'bar'), 'y')['field']).toBe('region');
    expect(labels(c.structure.order.rows)).toEqual(['0:-:H1', '1:0:West', '1:0:East', '0:-:H2', '1:3:West', '1:3:East']);
  });

  it('lists every member of the rows a scrolling table draws only some of, in their order', () => {
    const all: Row[] = [
      { region: 'East', units: 5 },
      { region: 'North', units: 20 },
      { region: 'South', units: 25 },
      { region: 'West', units: 1 },
    ];
    const c = compileGrammar({ id: 'test', ...regionByUnits, layers: [{ mark: 'bar' }], headers: [{ field: f.region, order: { by: f.units, direction: 'descending' } }] }, all.slice(0, 2), { ...SIZE, orderRows: all });
    expect(labels(c.structure.order.rows)).toEqual(['0:-:South', '0:-:North', '0:-:East', '0:-:West']);
  });

  it('lists the members a list names without data only when the header shows empty members', () => {
    const order = (showEmpty: boolean): string[] =>
      labels(compile({ ...regionByUnits, layers: [{ mark: 'bar' }], headers: [{ field: f.region, order: ['West', 'Central', 'East'], showEmpty }] }).structure.order.rows);
    expect(order(false)).not.toContain('0:-:Central');
    expect(order(true).slice(0, 3)).toEqual(['0:-:West', '0:-:Central', '0:-:East']);
  });

  it('stops at its cap and says the list is not complete', () => {
    const rows = Array.from({ length: ORDER_CAP + 1 }, (_, i) => ({ region: `r${i}`, units: i }));
    const side = compile({ ...regionByUnits, layers: [{ mark: 'bar' }] }, rows).structure.order.rows;
    expect(side.members).toHaveLength(ORDER_CAP);
    expect(side.complete).toBe(false);
  });
});

describe('table background', () => {
  it("paints the table's own fill behind the view and leaves the default otherwise", () => {
    const bars = { ...regionByUnits, layers: [{ mark: 'bar' as const }] };
    expect(spec(compile({ ...bars, background: 'transparent' }))['background']).toBe('transparent');
    expect(spec(compile(bars))).not.toHaveProperty('background');
  });

  it('carries the background from the chart props to the description', () => {
    expect(describeChart({ id: 'c', background: '#e5f1e4' }).background).toBe('#e5f1e4');
  });
});

describe('pane border', () => {
  it('strokes each pane 1 px in the given colour, and none by default', () => {
    const bars = { ...regionByUnits, layers: [{ mark: 'bar' as const }] };
    expect((spec(compile({ ...bars, paneBorder: '#d7d7d7' }))['config'] as J)['view']).toEqual({ stroke: '#d7d7d7', strokeWidth: 1 });
    expect((spec(compile(bars))['config'] as J)['view']).toEqual({ stroke: 'transparent' });
    expect(describeChart({ id: 'c', paneBorder: '#d7d7d7' }).paneBorder).toBe('#d7d7d7');
  });
});

describe('determinism', () => {
  it('compiles the same description to the same spec and data', () => {
    for (const c of chartCases) {
      const { desc, data } = caseDesc(c.name);
      const a = compileGrammar(desc, data, SIZE);
      const b = compileGrammar(desc, data, SIZE);
      expect(JSON.stringify(a.spec)).toBe(JSON.stringify(b.spec));
      expect(JSON.stringify(a.data)).toBe(JSON.stringify(b.data));
    }
  });

  it('does not modify the input rows', () => {
    const rows = byRegion.map((r) => ({ ...r }));
    const before = JSON.stringify(rows);
    compile({ ...regionByUnits, layers: [{ mark: 'bar', label: f.units.continuous }] }, rows);
    expect(JSON.stringify(rows)).toBe(before);
  });

  for (const name of ['bar-stacked', 'dual-axis', 'facet-columns', 'reference-lines']) {
    it(`whole spec: ${name}`, () => {
      expect(compileCase(name).spec).toMatchSnapshot();
    });
  }
});

type Node = { marktype?: string; name?: string; role?: string; items?: Node[]; text?: unknown; y?: number; datum?: J };

/** Every text the chart writes, by the name of the mark that writes it (an axis's labels by its role). */
async function writes(c: CompiledGrammar): Promise<{ name: string; text: string; datum?: J }[]> {
  const { view, log } = await createChartView({ spec: c.spec, data: c.data });
  try {
    expect(log.errors).toEqual([]);
    const out: { name: string; text: string; datum?: J }[] = [];
    const walk = (node: Node, name: string): void => {
      const here = node.name ?? (node.role === 'axis-label' ? 'axis-label' : name);
      if (node.marktype === 'text') {
        for (const item of node.items ?? []) out.push({ name: here, text: Array.isArray(item.text) ? item.text.join('\n') : String(item.text), ...(item.datum ? { datum: item.datum } : {}) });
        return;
      }
      for (const child of node.items ?? []) walk(child, here);
    };
    walk((view.scenegraph() as unknown as { root: Node }).root, '');
    return out;
  } finally {
    view.finalize();
  }
}

describe('grand totals', () => {
  const sales = [
    { region: 'North', fruit: 'Apples', units: 3 },
    { region: 'North', fruit: 'Pears', units: 4 },
    { region: 'South', fruit: 'Apples', units: 5 },
  ];
  const byFruit = [
    { fruit: 'Apples', units: 8 },
    { fruit: 'Pears', units: 4 },
  ];

  const rowTotal = (rows: readonly Row[] = byFruit) => totalRows([{ rows, across: [f.region] }], sales, null, ['region']);

  it('draws a row total after the rows, under the header "Grand Total", in units of its own', async () => {
    const c = compileGrammar(
      { id: 'test', rows: [f.region.discrete], columns: [f.fruit.discrete], layers: [{ mark: 'text', label: f.units.continuous }] },
      sales,
      { ...SIZE, totals: rowTotal() },
    );
    expect(unitsOf(c.spec).map((u) => String(u['name']))).toEqual(['rfm_layer_0_0', 'rfm_layer_0_0_total']);
    const texts = await writes(c);
    expect(texts.filter((t) => t.name === 'axis-label').map((t) => t.text)).toEqual(expect.arrayContaining(['North', 'South', 'Grand Total']));
    const regions = texts.filter((t) => t.name === 'axis-label' && ['North', 'South', 'Grand Total'].includes(t.text));
    expect(regions.map((t) => t.text)).toEqual(['North', 'South', 'Grand Total']);
    expect(texts.filter((t) => t.name === 'rfm_layer_0_0_marks').map((t) => t.text)).toEqual(['3', '4', '5']);
    expect(texts.filter((t) => t.name === 'rfm_layer_0_0_total_marks').map((t) => t.text)).toEqual(['8', '4']);
    // Neither selectable nor in the scales' data: the totals are not the chart's rows.
    expect(rowsOf(c).filter((r) => r['__rfm_total'] === 'Grand Total')).toHaveLength(2);
    expect(c.selection.fields).not.toContain('__rfm_total');
  });

  it('writes a total\'s label in the outermost field it is taken across and nothing in the others', async () => {
    const c = compileGrammar(
      { id: 'test', rows: [f.region.discrete, f.fruit.discrete], layers: [{ mark: 'text', label: f.units.continuous }] },
      sales,
      { ...SIZE, totals: totalRows([{ rows: [{ units: 12 }], across: [f.region, f.fruit] }], sales, null, ['region', 'fruit']) },
    );
    const texts = (await writes(c)).map((t) => t.text);
    expect(texts.filter((t) => t === 'Grand Total')).toHaveLength(1);
    expect(texts).not.toContain('__rfm_total__');
    expect(texts).toContain('12');
  });

  it('says "All" in a tooltip for a field the total is taken across', () => {
    const c = compileGrammar(
      { id: 'test', rows: [f.region.discrete], columns: [f.fruit.discrete], layers: [{ mark: 'text', label: f.units.continuous, tooltip: [f.region.discrete, f.fruit.discrete, f.units.continuous] }] },
      sales,
      { ...SIZE, totals: rowTotal() },
    );
    const tips = rowsOf(c).filter((r) => typeof r['__rfm_total'] === 'string').map((r) => String(r['__rfm_tooltip_0']));
    expect(tips).toEqual(['Region:\tAll\nFruit:\tApples\nUnits:\t8', 'Region:\tAll\nFruit:\tPears\nUnits:\t4']);
  });

  const regions = async (c: CompiledGrammar): Promise<string[]> =>
    (await writes(c)).filter((t) => t.name === 'axis-label' && ['North', 'South', 'Grand Total'].includes(t.text)).map((t) => t.text);

  it('draws a total last whatever the order of the headers', async () => {
    const table = (order: HeaderDescription['order']): CompiledGrammar =>
      compileGrammar(
        { id: 'test', rows: [f.region.discrete], columns: [f.fruit.discrete], layers: [{ mark: 'text', label: f.units.continuous }], headers: [{ field: f.region, order }] },
        sales,
        { ...SIZE, totals: rowTotal() },
      );
    expect(await regions(table(['South', 'North']))).toEqual(['South', 'North', 'Grand Total']);
    // The total's value is the largest, and sorts nothing: the order is the rows'.
    expect(await regions(table({ by: f.units, direction: 'descending' }))).toEqual(['North', 'South', 'Grand Total']);
    expect(await regions(table({ by: f.units, direction: 'ascending' }))).toEqual(['South', 'North', 'Grand Total']);
  });

  it('draws one total row on a nested row shelf, its header written once across both levels', async () => {
    const city = field('city', 'string');
    const data = [
      { region: 'North', city: 'n1', units: 3 },
      { region: 'North', city: 'n2', units: 4 },
      { region: 'South', city: 's1', units: 5 },
    ];
    const c = compileGrammar(
      { id: 'test', rows: [f.region.discrete, city.discrete], layers: [{ mark: 'text', label: f.units.continuous }] },
      data,
      { ...SIZE, totals: totalRows([{ rows: [{ units: 12 }], across: [f.region, city] }], data, null, ['region', 'city']) },
    );
    // The pairs present and the one total: never a total per inner member.
    expect(c.layout.rows).toBe(4);
    const texts = await writes(c);
    expect(texts.filter((t) => t.text === 'Grand Total')).toHaveLength(1);
    expect(texts.map((t) => t.text)).not.toContain('__rfm_total__');
    expect(texts.filter((t) => t.name === 'rfm_layer_0_0_total_marks').map((t) => t.text)).toEqual(['12']);
  });

  it('heads a total across a discrete number or date field "Grand Total"', async () => {
    const year = field('year', 'number', { title: 'Year', format: formats.integer });
    const month = field('month', 'date', { title: 'Month', format: formats.monthYear });
    const rows = [
      { year: 2023, month: new Date(Date.UTC(2023, 0, 1)), units: 3 },
      { year: 2024, month: new Date(Date.UTC(2024, 0, 1)), units: 5 },
    ];
    for (const across of [year, month]) {
      const c = compileGrammar(
        { id: 'test', rows: [across.discrete], layers: [{ mark: 'text', label: f.units.continuous }] },
        rows,
        { ...SIZE, totals: totalRows([{ rows: [{ units: 8 }], across: [across] }], rows, null, [across.name]) },
      );
      expect(c.warnings).toEqual([]);
      const labels = (await writes(c)).filter((t) => t.name === 'axis-label').map((t) => t.text);
      expect(labels).toHaveLength(3);
      expect(labels.at(-1)).toBe('Grand Total');
    }
  });

  it("draws no reference in a total's pane", async () => {
    const c = compileGrammar(
      {
        id: 'test',
        columns: [f.region.discrete, f.fruit.discrete],
        rows: [f.units.continuous],
        layers: [{ mark: 'bar' }],
        referenceLines: [{ axis: f.units, value: average(f.units.continuous), scope: 'pane' }],
      },
      sales,
      { ...SIZE, totals: rowTotal() },
    );
    const { view } = await createChartView({ spec: c.spec, data: c.data });
    try {
      const lines: J[] = [];
      const walk = (node: Node): void => {
        if (node.name?.startsWith('rfm_ref_line_') && node.name.endsWith('_marks')) lines.push(...((node.items ?? []) as unknown as J[]));
        else for (const child of node.items ?? []) walk(child);
      };
      walk((view.scenegraph() as unknown as { root: Node }).root);
      // A pane of nested cells draws its line in a piece per cell; the total's pane draws none.
      expect(lines.map((l) => (l['datum'] as J)['region'])).toEqual(['North', 'North', 'South']);
    } finally {
      view.finalize();
    }
  });

  it("draws a total's tooltip for the evidence, reading All in the fields it is taken across, and lists no total mark", async () => {
    const c = compileGrammar(
      {
        id: 'test',
        rows: [f.region.discrete],
        columns: [f.fruit.discrete],
        layers: [{ mark: 'text', label: f.units.continuous, tooltip: [f.region.discrete, f.units.continuous] }],
      },
      sales,
      { ...SIZE, totals: rowTotal() },
    );
    const { view } = await createChartView({ spec: c.spec, data: c.data });
    try {
      const into = document.createElement('div');
      const drawn = drawAllTooltips(c, view, into);
      const text = into.textContent ?? '';
      drawn.dispose();
      expect(text).toContain('All');
      expect(drawn.rows).toBe(5);
      expect(drawn.marks.map((m) => m.values['region'])).toEqual(['North', 'North', 'South']);
    } finally {
      view.finalize();
    }
  });

  it('keeps a row total out of a scrolling window that does not hold the last row', () => {
    const notLast: RowWindow = { by: 'rows', first: 0, shown: 2, total: 3 };
    const last: RowWindow = { by: 'rows', first: 1, shown: 2, total: 3 };
    const total: ChartTotal = { rows: byFruit, across: [f.region] };
    expect(totalRows([total], sales.slice(0, 2), notLast, ['region'])).toEqual([]);
    expect(totalRows([total], sales.slice(1), last, ['region'])).toHaveLength(2);
    // A column total is drawn for the rows in view only.
    const column: ChartTotal = { rows: [{ region: 'North', units: 7 }, { region: 'South', units: 5 }], across: [f.fruit] };
    expect(totalRows([column], sales.slice(0, 2), notLast, ['region']).map((r) => r['region'])).toEqual(['North']);
  });

  it('keeps a column total out of a window whose rows hold each of its members but not the two together', () => {
    // Rows in view: North/Apples and South/Pears; South/Apples is out of view, though both its members are in it.
    const drawn = [
      { region: 'North', fruit: 'Apples', units: 3 },
      { region: 'South', fruit: 'Pears', units: 2 },
    ];
    const window: RowWindow = { by: 'rows', first: 0, shown: 2, total: 3 };
    const byPair = [
      { region: 'North', fruit: 'Apples', units: 7 },
      { region: 'South', fruit: 'Pears', units: 5 },
      { region: 'South', fruit: 'Apples', units: 9 },
    ];
    const column: ChartTotal = { rows: byPair, across: [f.month] };
    expect(totalRows([column], drawn, window, ['region', 'fruit']).map((r) => [r['region'], r['fruit']])).toEqual([
      ['North', 'Apples'],
      ['South', 'Pears'],
    ]);
  });
});

describe('marks to label', () => {
  const month = (m: number): Date => new Date(Date.UTC(2024, m, 1));
  const lines = [
    ...[5, 9, 2, 7].map((units, m) => ({ region: 'North', month: month(m), units })),
    ...[4, 4, 8, 1].map((units, m) => ({ region: 'South', month: month(m), units })),
  ];
  const bars = [
    { region: 'North', fruit: 'apple', units: 3, revenue: 30 },
    { region: 'North', fruit: 'pear', units: 9, revenue: 10 },
    { region: 'North', fruit: 'plum', units: 6, revenue: 60 },
    { region: 'South', fruit: 'apple', units: 7, revenue: 20 },
    { region: 'South', fruit: 'pear', units: 2, revenue: 80 },
    { region: 'South', fruit: 'plum', units: 7, revenue: 40 },
  ];

  /** The label texts the chart writes, in order; a label of no text is none. */
  async function labels(c: CompiledGrammar): Promise<string[]> {
    return (await writes(c)).filter((w) => /_label(_total)?_marks$/.test(w.name) && w.text !== '').map((w) => w.text).sort();
  }

  const line = (labelMarks: LayerDescription['labelMarks']): CompiledGrammar =>
    compile(
      { rows: [f.units.continuous], columns: [f.month.continuous], layers: [{ mark: 'line', color: f.region.discrete, label: f.units.continuous, labelMarks }] },
      lines,
    );
  const bar = (labelMarks: LayerDescription['labelMarks'], layer: Partial<LayerDescription> = {}): CompiledGrammar =>
    compile({ rows: [f.region.discrete, f.units.continuous], columns: [f.fruit.discrete], layers: [{ mark: 'bar', label: f.units.continuous, labelMarks, ...layer }] }, bars);

  it('labels every mark by default', async () => {
    expect(await labels(line(undefined))).toHaveLength(8);
  });

  it('labels the first and last mark of each line, along the axis', async () => {
    expect(await labels(line({ mode: 'lineEnds' }))).toEqual(['1', '4', '5', '7']);
    expect(await labels(line({ mode: 'lineEnds', first: false }))).toEqual(['1', '7']);
  });

  it('labels the extremes of the measure in each pane, every mark at a tied extreme', async () => {
    expect(await labels(bar({ mode: 'range' }))).toEqual(['2', '3', '7', '7', '9']);
    expect(await labels(bar({ mode: 'range', min: false }))).toEqual(['7', '7', '9']);
  });

  it('labels the extremes over the table, or in each cell', async () => {
    expect(await labels(bar({ mode: 'range', scope: 'table' }))).toEqual(['2', '9']);
    expect(await labels(bar({ mode: 'range', scope: 'cell' }))).toHaveLength(6);
  });

  it('labels the extremes of another field when one is named', async () => {
    expect(await labels(bar({ mode: 'range', scope: 'table', field: f.revenue.continuous }))).toEqual(['2', '9']);
    expect(await labels(bar({ mode: 'range', field: f.revenue.continuous }))).toEqual(['2', '6', '7', '9']);
  });

  it('labels the extremes of the measure on Label where no measure is on an axis', async () => {
    const grid = (label: LayerDescription['label']): CompiledGrammar =>
      compile({ rows: [f.region.discrete], columns: [f.fruit.discrete], layers: [{ mark: 'shape', label, labelMarks: { mode: 'range' } }] }, bars);
    const c = grid(f.units.continuous);
    expect(await labels(c)).toEqual(['2', '9']);
    expect(c.warnings).toEqual([]);
    const none = grid(f.region.discrete);
    expect(await labels(none)).toHaveLength(6);
    expect(none.warnings).toEqual(['layer 0: labels on the range of a measure on no axis are drawn on every mark']);
  });

  it('keeps a stacked label where it sits when every mark is labelled', async () => {
    const stacked = (labelMarks: LayerDescription['labelMarks']): CompiledGrammar =>
      compile({ rows: [f.units.continuous], columns: [f.fruit.discrete], layers: [{ mark: 'bar', color: f.region.discrete, label: f.units.continuous, labelMarks }] }, bars);
    /** Each label written, by its text, at its place in the plot. */
    async function placed(c: CompiledGrammar): Promise<Map<string, { x: number; y: number }>> {
      const { view, log } = await createChartView({ spec: c.spec, data: c.data });
      try {
        expect(log.errors).toEqual([]);
        const out = new Map<string, { x: number; y: number }>();
        const walk = (node: Node & { x?: number }, label: boolean): void => {
          const here = label || /_label_marks$/.test(node.name ?? '');
          if (node.marktype === 'text' && here) {
            for (const item of (node.items ?? []) as (Node & { x?: number })[]) if (item.text !== '') out.set(`${String(item.datum?.['region'])} ${String(item.text)}`, { x: item.x ?? 0, y: item.y ?? 0 });
            return;
          }
          for (const child of node.items ?? []) walk(child, here);
        };
        walk((view.scenegraph() as unknown as { root: Node }).root, false);
        return out;
      } finally {
        view.finalize();
      }
    }
    const all = await placed(stacked(undefined));
    // The pears' most revenue is South's, which stacks on North's.
    const kept = await placed(stacked({ mode: 'range', scope: 'table', min: false, field: f.revenue.continuous }));
    expect([...kept.keys()]).toEqual(['South 2']);
    expect(kept.get('South 2')).toEqual(all.get('South 2'));
  });
  it('draws the text of text marks whatever the mode', async () => {
    const c = compile({ rows: [f.region.discrete], columns: [f.fruit.discrete], layers: [{ mark: 'text', label: f.units.continuous, labelMarks: { mode: 'range', scope: 'table' } }] }, bars);
    expect((await writes(c)).filter((w) => w.name === 'rfm_layer_0_0_marks')).toHaveLength(6);
  });

  it('takes the extremes of a total apart from those of the rows', async () => {
    const c = compileGrammar(
      { id: 'test', rows: [f.units.continuous], columns: [f.region.discrete], layers: [{ mark: 'bar', label: f.units.continuous, labelMarks: { mode: 'range', scope: 'table', min: false } }] },
      lines.filter((r) => r.month.getTime() === month(0).getTime()),
      { ...SIZE, totals: totalRows([{ rows: [{ units: 12 }], across: [f.region] }], lines, null, ['region']) },
    );
    expect(await labels(c)).toEqual(['12', '5']);
  });
});