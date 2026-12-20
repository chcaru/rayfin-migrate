import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import * as vega from 'vega';
import { describe, expect, it } from 'vitest';
import { field } from '../fields.js';
import { matchRows } from '../grammar/Chart.js';
import { DIM_FACTOR, SELECTED_SIGNAL } from '../grammar/compile.js';
import { colorScale } from '../grammar/scales.js';
import { judgeByLabels, KEEPER_MARK, type ProbeChart, type ProbeHidden, type ProbeItem, type ProbeValue } from '../probe.js';
import { createChartView } from '../render.js';
import { BASEMAP_COLORS, compileMap, MAP_MARKS, mapSelectionFields, washedOut, type MapDescription, type MapGeography, type MapLines } from './compile.js';

const geo = (file: string): MapGeography => JSON.parse(readFileSync(join(import.meta.dirname, '..', '..', 'geo', file), 'utf8')) as MapGeography;
const lines = (file: string): MapLines => JSON.parse(readFileSync(join(import.meta.dirname, '..', '..', 'geo', file), 'utf8')) as MapLines;

/** The radius Vega's own circle symbol draws at `size` (exported by Vega at run time, not in its types). */
function drawnRadius(size: number): number {
  let radius = Number.NaN;
  const symbols = (vega as unknown as { pathSymbols: (shape: string) => { draw: (context: object, size: number) => void } }).pathSymbols;
  symbols('circle').draw({ moveTo: () => undefined, arc: (_x: number, _y: number, r: number) => (radius = r), closePath: () => undefined }, size);
  return radius;
}

const country = field('country', 'string');
const region = field('region', 'string');
const lat = field('lat', 'number');
const lon = field('lon', 'number');
const sales = field('sales', 'number', { title: 'Sales' });

describe('compileMap', () => {
  it('places symbols by coordinates and skips rows without them', async () => {
    const rows = [
      { country: 'France', lat: 46.6, lon: 2.4, sales: 10 },
      { country: 'Japan', lat: 36.2, lon: 138.3, sales: 30 },
      { country: 'Atlantis', lat: null, lon: null, sales: 5 },
    ];
    const c = compileMap(
      {
        kind: 'symbol',
        location: country,
        latitude: lat,
        longitude: lon,
        size: sales.continuous,
        color: sales.continuous,
        tooltip: [country.discrete, sales.continuous],
        background: geo('countries.json'),
      },
      rows,
      400,
      300,
    );
    expect([c.placed, c.unplaced]).toEqual([2, 1]);
    // The land is a view of its own under the marks, on the same projection: never counted as marks.
    expect((c.spec['layer'] as unknown[]).length).toBe(1);
    expect(c.land?.spec['projection']).toEqual(c.spec['projection']);
    const chart = await createChartView({
      spec: c.spec as never,
      data: c.data,
    });
    const names: string[] = [];
    const visit = (mark: { marktype: string; name?: string; items?: { items?: unknown[] }[] }): void => {
      if (mark.marktype !== 'group') names.push(`${mark.name ?? ''}:${mark.items?.length ?? 0}`);
      else for (const item of mark.items ?? []) for (const m of item.items ?? []) visit(m as never);
    };
    visit((chart.view.scenegraph() as unknown as { root: never }).root);
    expect(names).toEqual(['rfm_layer_0_0_marks:2']);
    expect(chart.log.errors).toEqual([]);
    chart.view.finalize();
    const land = await createChartView({ spec: c.land?.spec as never, data: c.land?.data });
    expect((await land.view.toSVG()).match(/<path/g)?.length ?? 0).toBeGreaterThan(100);
    land.view.finalize();
  });

  describe('basemap', () => {
    const cities = [
      { country: 'Seattle', lat: 47.6, lon: -122.3 },
      { country: 'Boston', lat: 42.4, lon: -71.1 },
    ];
    const world = [...cities, { country: 'Tokyo', lat: 35.7, lon: 139.7 }, { country: 'Paris', lat: 48.9, lon: 2.4 }];
    const mapOf = (basemap: { style: 'light' | 'normal' | 'dark' | 'streets'; washout?: number; water?: boolean } | undefined) => ({
      kind: 'symbol' as const,
      location: country,
      latitude: lat,
      longitude: lon,
      background: geo('countries.json'),
      basemap,
      borders: [lines('borders.json'), lines('borders/840.json')],
    });
    const layerNames = (land: { spec: Record<string, unknown> } | null): string[] => ((land?.spec['layer'] ?? []) as { name: string }[]).map((l) => l.name);

    it("draws the style's sea, land and borders, the regions' only at less than a continent's span", async () => {
      const near = compileMap(mapOf({ style: 'normal' }), cities, 400, 300);
      expect(near.land?.spec['background']).toBe(BASEMAP_COLORS.normal.water);
      expect(layerNames(near.land)).toEqual(['rfm_map_land', 'rfm_map_states', 'rfm_map_countries']);
      expect((near.land?.spec['layer'] as { mark: { fill?: string } }[])[0]?.mark.fill).toBe(BASEMAP_COLORS.normal.land);
      const drawn = await createChartView({ spec: near.land?.spec as never, data: near.land?.data });
      expect(drawn.log.errors).toEqual([]);
      drawn.view.finalize();
      const far = compileMap(mapOf({ style: 'normal' }), world, 400, 300);
      expect(layerNames(far.land)).toEqual(['rfm_map_land', 'rfm_map_countries']);
    });

    it('washes the colours out toward white, and draws nothing washed out fully', () => {
      const pale = compileMap(mapOf({ style: 'normal', washout: 0.5, water: false }), cities, 400, 300);
      expect(washedOut('#000000', 0.5)).toBe('#808080');
      expect(pale.land?.spec['background']).toBe(washedOut(BASEMAP_COLORS.normal.noWater, 0.5));
      expect(compileMap(mapOf({ style: 'light', washout: 1 }), cities, 400, 300).land).toBeNull();
    });

    it("keeps the library's default land without one", () => {
      const plain = compileMap(mapOf(undefined), cities, 400, 300);
      expect(plain.land?.spec['background']).toBeNull();
      expect(layerNames(plain.land)).toEqual(['rfm_map_land']);
      expect((plain.land?.spec['layer'] as { mark: unknown }[])[0]?.mark).toEqual({ type: 'geoshape', fill: '#e6e6e6', stroke: '#ffffff', strokeWidth: 0.5 });
    });
  });
  it('fills areas by area id, else by a member name only one outline has', () => {
    const us = geo('regions/840.json');
    const rows = [
      { region: 'Texas', sales: 1 },
      { region: 'ca', sales: 2 },
      { region: ' new york ', sales: 3 },
      { region: 'Nowhere', sales: 4 },
    ];
    const c = compileMap(
      {
        kind: 'filled',
        location: region,
        areas: [us],
        color: sales.continuous,
      },
      rows,
      400,
      300,
    );
    expect([c.placed, c.unplaced]).toEqual([3, 1]);
    const byArea = compileMap({ kind: 'filled', area: field('area', 'string'), areas: [us] }, [{ area: 'US-TX' }, { area: 'XX' }], 400, 300);
    expect([byArea.placed, byArea.unplaced]).toEqual([1, 1]);
    // Tableau's automatic outline round each area: grey, about 1 px, not the land's white border.
    const unit = (c.spec['layer'] as { mark: Record<string, unknown> }[])[0]!;
    expect(unit.mark).toMatchObject({ type: 'geoshape', stroke: '#707070', strokeWidth: 1 });
    // The border the worksheet sets wins: its colour, or none at all.
    const outlined = (outline: string) =>
      (compileMap({ kind: 'filled', location: region, areas: [us], outline }, rows, 400, 300).spec['layer'] as { mark: Record<string, unknown> }[])[0]!.mark;
    expect(outlined('#b4b4b4')).toMatchObject({ stroke: '#b4b4b4', strokeWidth: 1 });
    expect(outlined('none')).toMatchObject({ strokeWidth: 0 });
    expect(outlined('none')).not.toHaveProperty('stroke');
    // Tableau's areas are 80% opaque where the workbook writes no opacity; a written one is drawn as written.
    // The opacity is the fill's: the outline stays opaque.
    type Encoding = Record<'fillOpacity' | 'strokeOpacity', { condition: { value: number } }> & { opacity?: unknown };
    const encoding = (desc: Partial<MapDescription>) =>
      (compileMap({ kind: 'filled', location: region, areas: [us], ...desc }, rows, 400, 300).spec['layer'] as { encoding: Encoding }[])[0]!.encoding;
    const opacity = (desc: Partial<MapDescription>) => encoding(desc).fillOpacity.condition.value;
    expect(opacity({})).toBe(0.8);
    expect(opacity({ opacity: 1 })).toBe(1);
    expect(opacity({ opacity: 0.71 })).toBe(0.71);
    expect(encoding({}).strokeOpacity.condition.value).toBe(1);
    expect(encoding({})).not.toHaveProperty('opacity');
  });

  it("draws an area's outline opaque over its 80% fill, and dims both for the rows a selection leaves out", async () => {
    const rows = [{ region: 'Texas' }, { region: 'Ohio' }];
    const c = compileMap({ kind: 'filled', location: region, areas: [geo('regions/840.json')] }, rows, 400, 300);
    const chart = await createChartView({ spec: c.spec as never, data: c.data });
    const items = () =>
      (chart.view.scenegraph() as unknown as { root: { items: { items: { name?: string; items: { fillOpacity: number; strokeOpacity: number; opacity?: number; datum: Record<string, unknown> }[] }[] }[] } }).root.items[0]?.items
        .find((m) => m.name === MAP_MARKS)
        ?.items.map((i) => [i.datum['region'], i.fillOpacity, i.strokeOpacity, i.opacity ?? 1]);
    expect(items()).toEqual([
      ['Texas', 0.8, 1, 1],
      ['Ohio', 0.8, 1, 1],
    ]);
    chart.view.signal(SELECTED_SIGNAL, matchRows(rows, [{ region: 'Ohio' }]));
    await chart.view.runAsync();
    expect(items()).toEqual([
      ['Texas', 0.8 * DIM_FACTOR, DIM_FACTOR, 1],
      ['Ohio', 0.8, 1, 1],
    ]);
    chart.view.finalize();
  });

  it("fills each area with the colour the workbook assigns to its member, as a chart's scale does", async () => {
    const band = field('band', 'string');
    const rows = [
      { region: 'Texas', band: 'high' },
      { region: 'Ohio', band: 'low' },
    ];
    const color = colorScale.categorical(band.discrete, { assign: { low: '#bce4d8', high: '#2c5985' } });
    const c = compileMap({ kind: 'filled', location: region, areas: [geo('regions/840.json')], color }, rows, 400, 300);
    const chart = await createChartView({ spec: c.spec as never, data: c.data });
    const fills = (chart.view.scenegraph() as unknown as { root: { items: { items: { name?: string; items: { fill: string; datum: Record<string, unknown> }[] }[] }[] } }).root.items[0]?.items
      .find((m) => m.name === MAP_MARKS)
      ?.items.map((i) => [i.datum['region'], i.fill]);
    expect(fills).toEqual([
      ['Texas', '#2c5985'],
      ['Ohio', '#bce4d8'],
    ]);
    chart.view.finalize();
  });

  it('centres a map whose marks cross the antimeridian on them, and leaves other maps unrotated', async () => {
    const us = geo('regions/840.json');
    const rotate = (c: { spec: unknown }): unknown => (c.spec as { projection: { rotate?: unknown } }).projection.rotate;
    const alaska = compileMap({ kind: 'filled', location: region, areas: [us] }, [{ region: 'Alaska' }], 400, 300);
    const [lambda] = rotate(alaska) as [number];
    expect(-lambda).toBeGreaterThan(-180);
    expect(-lambda).toBeLessThan(-140);
    const chart = await createChartView({ spec: alaska.spec as never, data: alaska.data });
    const bounds = (chart.view.scenegraph() as unknown as { root: { items: { items: { name?: string; bounds: { y1: number; y2: number } }[] }[] } }).root.items[0]?.items.find((m) => m.name === MAP_MARKS)?.bounds;
    // Fitted to the state, not to a band round the world.
    expect((bounds?.y2 ?? 0) - (bounds?.y1 ?? 0)).toBeGreaterThan(150);
    chart.view.finalize();
    expect(rotate(compileMap({ kind: 'filled', location: region, areas: [us] }, [{ region: 'Texas' }], 400, 300))).toBeUndefined();
    const wrapped = compileMap({ kind: 'symbol', location: country, latitude: lat, longitude: lon, extent: [170, -50, -170, -30] }, [], 400, 300);
    expect(rotate(wrapped)).toEqual([180, 0, 0]);
  });

  it('pads fitted symbols by 6% and their largest radius, and areas or a saved view by no radius', () => {
    const rows = [{ country: 'France', region: 'Bretagne', lat: 46.6, lon: 2.4, sales: 10 }];
    const pad = (c: { spec: unknown }): unknown => (c.spec as { padding: unknown }).padding;
    const symbols = { kind: 'symbol' as const, location: country, latitude: lat, longitude: lon };
    // 18 px is 6% of 300; a default symbol's radius is 4 px, a sized one's 10 px, whatever the slider.
    expect(pad(compileMap(symbols, rows, 400, 300))).toBe(22);
    expect(pad(compileMap({ ...symbols, size: sales.continuous }, rows, 400, 300))).toBe(28);
    expect(pad(compileMap({ ...symbols, markSize: 2 }, rows, 400, 300))).toBe(22);
    expect(pad(compileMap({ ...symbols, size: sales.continuous, markSize: 4 }, rows, 400, 300))).toBe(28);
    expect(pad(compileMap({ ...symbols, extent: [-10, 35, 30, 60] }, rows, 400, 300))).toBe(0);
    const filled = compileMap({ kind: 'filled', location: region, areas: [geo('regions/840.json')] }, [{ region: 'Texas' }], 400, 300);
    expect(pad(filled)).toBe(18);
  });

  it("draws a symbol with no halo round its fill, as Tableau draws its circles, and the worksheet's border when it sets one", () => {
    const desc = { kind: 'symbol' as const, location: country, latitude: lat, longitude: lon };
    const circle = (c: { spec: Record<string, unknown> }): Record<string, unknown> | undefined =>
      (c.spec['layer'] as { mark: Record<string, unknown> }[]).find((l) => l.mark['type'] === 'circle')?.mark;
    const rows = [{ country: 'France', lat: 46.6, lon: 2.4 }];
    expect(circle(compileMap(desc, rows, 400, 300))).toBeDefined();
    expect(circle(compileMap(desc, rows, 400, 300))?.['stroke']).toBeUndefined();
    expect(circle(compileMap({ ...desc, outline: 'none' }, rows, 400, 300))?.['stroke']).toBeUndefined();
    expect(circle(compileMap({ ...desc, outline: '#595d62' }, rows, 400, 300))).toMatchObject({ stroke: '#595d62', strokeWidth: 1 });
  });

  it("draws Tableau's halo as a ring outside each symbol, under the layer's marks and not reported as marks", async () => {
    const rows = [
      { country: 'France', lat: 46.6, lon: 2.4, sales: 10 },
      { country: 'Japan', lat: 36.2, lon: 138.3, sales: 30 },
    ];
    const desc = { kind: 'symbol' as const, location: country, latitude: lat, longitude: lon, size: sales.continuous };
    const names = (c: { spec: Record<string, unknown> }): string[] => (c.spec['layer'] as { name: string }[]).map((l) => l.name);
    expect(names(compileMap(desc, rows, 400, 300)).some((n) => n.startsWith(KEEPER_MARK))).toBe(false);
    const c = compileMap({ ...desc, halo: '#f0f0f0' }, rows, 400, 300);
    expect(names(c).slice(0, 2)).toEqual([`${KEEPER_MARK}_halo_0`, MAP_MARKS.replace(/_marks$/, '')]);
    const [halo, mark] = c.spec['layer'] as { mark: Record<string, unknown>; encoding: Record<string, unknown> }[];
    expect(halo?.mark).toMatchObject({ type: 'circle', filled: false, stroke: '#f0f0f0', strokeWidth: 3 });
    expect(halo?.encoding['size']).toEqual(mark?.encoding['size']);
    const chart = await createChartView({ spec: c.spec as never, data: c.data });
    const marks = (chart.view.scenegraph() as unknown as { root: { items: { items: { name?: string; items: { size: number }[] }[] }[] } }).root.items[0]?.items ?? [];
    const sizes = (name: string): number[] => marks.find((m) => m.name === name)?.items.map((i) => i.size) ?? [];
    expect(sizes(`${KEEPER_MARK}_halo_0_marks`)).toEqual(sizes(MAP_MARKS));
    expect(sizes(MAP_MARKS)).toHaveLength(2);
    chart.view.finalize();
  });

  it('reports a mark by its member and dims the rows a selection leaves out, as a chart does', async () => {
    const rows = [
      { country: 'France', lat: 46.6, lon: 2.4, sales: 10 },
      { country: 'Japan', lat: 36.2, lon: 138.3, sales: 30 },
    ];
    const desc = { kind: 'symbol' as const, location: country, latitude: lat, longitude: lon, color: sales.continuous, detail: [region.discrete] };
    expect(mapSelectionFields(desc)).toEqual(['country', 'region']);
    expect(mapSelectionFields({ ...desc, selectBy: [region] })).toEqual(['region']);
    const c = compileMap(desc, rows, 400, 300);
    const chart = await createChartView({ spec: c.spec as never, data: c.data });
    chart.view.signal(SELECTED_SIGNAL, matchRows(rows, [{ country: 'Japan' }]));
    await chart.view.runAsync();
    const opacity = (chart.view.scenegraph() as unknown as { root: { items: { items: { name?: string; items: { opacity: number; datum: Record<string, unknown> }[] }[] }[] } }).root.items[0]?.items
      .find((m) => m.name === MAP_MARKS)
      ?.items.map((i) => [i.datum['country'], i.opacity]);
    expect(opacity).toEqual([
      ['France', DIM_FACTOR],
      ['Japan', 1],
    ]);
    chart.view.finalize();
  });

  it('notes the streets Tableau shows only when the view is at street scale', () => {
    const city = (name: string, la: number, lo: number) => ({ country: name, lat: la, lon: lo, sales: 1 });
    const town = [city('a', 47.6, -122.33), city('b', 47.62, -122.3)];
    const desc = { kind: 'symbol' as const, location: country, latitude: lat, longitude: lon };
    expect(compileMap({ ...desc, streets: true }, town, 400, 300).streetScale).toBe(true);
    expect(compileMap(desc, town, 400, 300).streetScale).toBe(false);
    const world = [city('France', 46.6, 2.4), city('Japan', 36.2, 138.3)];
    expect(compileMap({ ...desc, streets: true }, world, 400, 300).streetScale).toBe(false);
    expect(compileMap({ ...desc, streets: true, extent: [-10, 35, 30, 60] }, town, 400, 300).streetScale).toBe(false);
  });

  it('labels each placed row at its coordinates as a chart labels its marks, and reports the label', async () => {
    const us = geo('regions/840.json');
    const rows = [
      { region: 'Texas', lat: 31.5, lon: -99.3, sales: 1 },
      { region: 'Ohio', lat: 40.3, lon: -82.8, sales: 2 },
      { region: 'Nowhere', lat: null, lon: null, sales: 4 },
    ];
    const desc = { kind: 'filled' as const, location: region, latitude: lat, longitude: lon, areas: [us], label: region.discrete, detail: [region.discrete] };
    const c = compileMap(desc, rows, 400, 300);
    expect(c.structure?.layers[0]?.encodings[0]).toEqual({ channel: 'label', field: 'region', kind: 'discrete' });
    expect(c.structure?.layers[0]?.label).toEqual([{ field: 'region' }]);
    const chart = await createChartView({ spec: c.spec as never, data: c.data });
    const labels = (chart.view.scenegraph() as unknown as { root: { items: { items: { name?: string; items: { text: string }[] }[] }[] } }).root.items[0]?.items
      .find((m) => m.name === `${MAP_MARKS.replace(/_marks$/, '')}_label_marks`)
      ?.items.map((i) => i.text);
    expect(labels).toEqual(['Texas', 'Ohio']);
    chart.view.finalize();
    const hidden = compileMap({ ...desc, labelStyle: { visible: false } }, rows, 400, 300);
    expect((hidden.spec['layer'] as unknown[]).length).toBe(1);
    expect(hidden.structure?.layers[0]?.label).toBeNull();
  });

  it("draws a symbol's label below it in black, or on it in black or white by the mark's colour", async () => {
    const rows = [
      { region: 'Dark', lat: 40, lon: -100, sales: 100 },
      { region: 'Light', lat: 35, lon: -90, sales: 1 },
    ];
    const ramp = colorScale.sequential(sales.continuous, { colors: ['#fbe3e3', '#c00000'] });
    const desc = { kind: 'symbol' as const, location: region, latitude: lat, longitude: lon, size: sales.continuous, color: ramp, label: region.discrete };
    const items = async (d: typeof desc & { labelPosition?: 'mark' | 'below' }): Promise<{ marks: { y: number; size: number }[]; labels: { text: string; y: number; dy?: number; fill: string; baseline: string }[] }> => {
      const c = compileMap(d, rows, 400, 300);
      const chart = await createChartView({ spec: c.spec as never, data: c.data });
      const marks = (chart.view.scenegraph() as unknown as { root: { items: { items: { name?: string; items: never[] }[] }[] } }).root.items[0]?.items ?? [];
      const out = {
        marks: marks.find((m) => m.name === MAP_MARKS)?.items ?? [],
        labels: marks.find((m) => m.name === `${MAP_MARKS.replace(/_marks$/, '')}_label_marks`)?.items ?? [],
      };
      expect(chart.log.errors).toEqual([]);
      chart.view.finalize();
      return out;
    };
    const below = await items(desc);
    for (const [i, label] of below.labels.entries()) {
      const mark = below.marks[i];
      expect(label.fill).toBe('#000000');
      expect(label.baseline).toBe('top');
      expect(label.y).toBeCloseTo(mark?.y ?? 0, 3);
      // The label's top sits 3 px below the edge of the circle Vega draws.
      expect(label.dy).toBeCloseTo(drawnRadius(mark?.size ?? 0) + 3, 3);
    }
    const unsized = await items({ ...desc, size: undefined } as never);
    expect(unsized.labels.map((l) => l.dy)).toEqual(unsized.marks.map((m) => drawnRadius(m.size) + 3));
    const on = await items({ ...desc, labelPosition: 'mark' });
    expect(on.labels.map((l) => [l.text, l.fill, l.baseline])).toEqual([
      ['Dark', '#ffffff', 'middle'],
      ['Light', '#000000', 'middle'],
    ]);
    expect(on.labels.map((l) => l.y)).toEqual(on.marks.map((m) => m.y));
    const set = await items({ ...desc, labelPosition: 'mark', labelStyle: { color: '#123456', fontSize: 9 } } as never);
    expect(set.labels.map((l) => [l.fill, (l as { fontSize?: number }).fontSize])).toEqual([['#123456', 12], ['#123456', 12]]);
    // The worksheet's text colour replaces black, below a mark and on a light one; white stays.
    const text = await items({ ...desc, labelInk: '#001a24' } as never);
    expect(text.labels.map((l) => l.fill)).toEqual(['#001a24', '#001a24']);
    const textOn = await items({ ...desc, labelPosition: 'mark', labelInk: '#001a24' } as never);
    expect(textOn.labels.map((l) => l.fill)).toEqual(['#ffffff', '#001a24']);
    const textSet = await items({ ...desc, labelInk: '#001a24', labelStyle: { color: '#123456' } } as never);
    expect(textSet.labels.map((l) => l.fill)).toEqual(['#123456', '#123456']);
  });

  it('draws each layer of a map of several by its own grain and kind, with its own tooltip and selection', async () => {
    const grain = field('__rfm_grain', 'number');
    const city = field('city', 'string');
    const rows = [
      { __rfm_grain: 1, region: 'Texas', city: null, lat: 31.5, lon: -99.3, sales: 30 },
      { __rfm_grain: 1, region: 'Nowhere', city: null, lat: null, lon: null, sales: 5 },
      { __rfm_grain: 0, region: 'Texas', city: 'Austin', lat: 30.27, lon: -97.74, sales: 10 },
      { __rfm_grain: 0, region: 'Texas', city: 'Dallas', lat: 32.78, lon: -96.8, sales: 20 },
      { __rfm_grain: 0, region: 'Texas', city: 'Atlantis', lat: null, lon: null, sales: 1 },
    ];
    const layers = [
      { kind: 'filled' as const, location: region, areas: [geo('regions/840.json')], color: sales.continuous, tooltip: [region.discrete, sales.continuous], grain: 1 },
      { kind: 'symbol' as const, location: city, size: sales.continuous, color: '#e15759', tooltip: [city.discrete], detail: [region.discrete], grain: 0 },
    ];
    const c = compileMap({ kind: 'symbol', latitude: lat, longitude: lon, grain, layers }, rows, 400, 300);
    // A state the outlines lack and a city without coordinates are the "N unknown"; the rest are drawn.
    expect([c.placed, c.unplaced]).toEqual([3, 2]);
    expect(c.structure?.layers.map((l) => l.mark)).toEqual(['map', 'circle']);
    expect(c.tooltips.map((t) => t?.parts.length ?? 0).every((n) => n > 0)).toBe(true);
    expect(mapSelectionFields(layers[1] ?? layers[0]!)).toEqual(['city', 'region']);
    const chart = await createChartView({ spec: c.spec as never, data: c.data });
    const marks = new Map<string, { datum: Record<string, unknown>; fill: string }[]>();
    const visit = (mark: { marktype: string; name?: string; items?: { items?: unknown[] }[] }): void => {
      if (mark.marktype !== 'group') marks.set(mark.name ?? '', (mark.items ?? []) as never);
      else for (const item of mark.items ?? []) for (const m of item.items ?? []) visit(m as never);
    };
    visit((chart.view.scenegraph() as unknown as { root: never }).root);
    expect([...marks.keys()]).toEqual(['rfm_layer_0_0_marks', 'rfm_layer_1_0_marks']);
    // The state is an outline under the cities; each city is a circle of the city layer's colour.
    expect(marks.get('rfm_layer_0_0_marks')?.map((i) => i.datum['region'])).toEqual(['Texas']);
    expect(marks.get('rfm_layer_1_0_marks')?.map((i) => [i.datum['city'], i.fill])).toEqual([
      ['Austin', '#e15759'],
      ['Dallas', '#e15759'],
    ]);
    expect(chart.log.errors).toEqual([]);
    chart.view.finalize();
    const tips = (c.data['rfm_map_rows'] ?? []).map((r) => r['__rfm_map_tooltip']);
    expect(tips[0]).toMatch(/Texas/);
    expect(tips[0]).toMatch(/30/);
    expect(tips.slice(1)).toEqual(['city:\tAustin', 'city:\tDallas']);
  });

  it('without a grain column, draws each member of a coarser layer once, not once per finer row', () => {
    const city = field('city', 'string');
    const rows = [
      { region: 'Texas', city: 'Austin', lat: 30.27, lon: -97.74 },
      { region: 'Texas', city: 'Dallas', lat: 32.78, lon: -96.8 },
      { region: 'Texas', city: 'Houston', lat: 29.76, lon: -95.37 },
    ];
    const layers = [
      { kind: 'symbol' as const, location: city, detail: [region.discrete, city.discrete] },
      { kind: 'filled' as const, location: region, areas: [geo('regions/840.json')], color: '#7bd1f9', opacity: 0.15, detail: [region.discrete] },
    ];
    const c = compileMap({ kind: 'symbol', latitude: lat, longitude: lon, layers }, rows, 400, 300);
    const drawn = (c.data['rfm_map_rows'] ?? []).map((r) => [r['__rfm_map_layer'], r['city']]);
    expect(drawn).toEqual([
      [0, 'Austin'],
      [0, 'Dallas'],
      [0, 'Houston'],
      [1, 'Austin'],
    ]);
    expect([c.placed, c.unplaced]).toEqual([4, 0]);
  });

  it("lists a coordinate on a dual axis twice in its description, as Tableau's does, and only then", () => {
    const city = field('city', 'string');
    const rows = [{ region: 'Texas', city: 'Austin', lat: 30.27, lon: -97.74 }];
    const layers = [
      { kind: 'filled' as const, location: region, areas: [geo('regions/840.json')], detail: [region.discrete] },
      { kind: 'symbol' as const, location: city, detail: [region.discrete, city.discrete] },
    ];
    const desc = { kind: 'symbol' as const, latitude: lat, longitude: lon, layers };
    const shelf = (s: { field: string; dualAxis: unknown }[] | undefined) => s?.map((f) => [f.field, f.dualAxis]);
    const dual = compileMap({ ...desc, dualAxis: { shelf: 'rows', synchronized: true } }, rows, 400, 300).structure;
    expect(shelf(dual?.rows)).toEqual([
      ['lat', { axis: 'primary', synchronized: true }],
      ['lat', { axis: 'secondary', synchronized: true }],
    ]);
    expect(shelf(dual?.columns)).toEqual([['lon', null]]);
    expect(dual?.layers.length).toBe(2);
    const single = compileMap(desc, rows, 400, 300).structure;
    expect(shelf(single?.rows)).toEqual([['lat', null]]);
  });

  it('draws an empty map without warnings: no rows, no colour or size scale', async () => {
    const desc = { kind: 'symbol' as const, location: country, latitude: lat, longitude: lon, color: sales.continuous, size: sales.continuous };
    const c = compileMap(desc, [], 400, 300);
    const chart = await createChartView({ spec: c.spec as never, data: c.data });
    expect([chart.log.errors, chart.log.warnings]).toEqual([[], []]);
    chart.view.finalize();
  });

  it("sizes symbols from zero up to Tableau's largest, 20.7 px across by the mark size slider, and an unsized one 64 px in area by it", async () => {
    const rows = [
      { country: 'France', lat: 46.6, lon: 2.4, sales: 100 },
      { country: 'Japan', lat: 36.2, lon: 138.3, sales: 10 },
    ];
    const drawn = async (desc: Partial<MapDescription>): Promise<number[]> => {
      const c = compileMap({ kind: 'symbol', location: country, latitude: lat, longitude: lon, ...desc }, rows, 400, 300);
      const chart = await createChartView({ spec: c.spec as never, data: c.data });
      const sizes: number[] = [];
      const visit = (mark: { marktype: string; items?: { size?: number; items?: unknown[] }[] }): void => {
        if (mark.marktype === 'symbol') for (const item of mark.items ?? []) sizes.push(item.size ?? 0);
        else if (mark.marktype === 'group') for (const item of mark.items ?? []) for (const m of item.items ?? []) visit(m as never);
      };
      visit((chart.view.scenegraph() as unknown as { root: never }).root);
      chart.view.finalize();
      return [...sizes].sort((a, b) => b - a);
    };
    // A tenth of the largest value is a tenth of the way up the range.
    const largest = 20.7 * 20.7;
    expect(await drawn({ size: sales.continuous })).toEqual([expect.closeTo(largest, 6), expect.closeTo(4 + (largest - 4) * 0.1, 6)]);
    const slid = 20.7 * 1.351 * (20.7 * 1.351);
    expect(await drawn({ size: sales.continuous, markSize: 1.351 })).toEqual([expect.closeTo(slid, 6), expect.closeTo(4 + (slid - 4) * 0.1, 6)]);
    expect(await drawn({})).toEqual([64, 64]);
    expect(await drawn({ markSize: 0.538 })).toEqual([expect.closeTo(64 * 0.538, 6), expect.closeTo(64 * 0.538, 6)]);
  });
  it("strokes a line layer from each row's spatial value, beside a layer of points, and fits the view to both", async () => {
    const city = field('city', 'string');
    const route = field('route', 'string');
    const days = field('days', 'number', { title: 'Days' });
    const rows = [
      { city: 'Paris', lat: 48.86, lon: 2.35, route: null, days: null },
      { city: 'Berlin', lat: 52.52, lon: 13.4, route: null, days: null },
      { city: null, lat: 50.69, lon: 7.88, route: "GEOGRAPHY('LINESTRING(2.35 48.86, 13.4 52.52)')", days: 3 },
      { city: null, lat: 47, lon: 30, route: "GEOGRAPHY('LINESTRING(13.4 52.52, 30.52 50.45)')", days: 6 },
    ];
    const layers = [
      { kind: 'symbol' as const, location: city, tooltip: [city.discrete] },
      { kind: 'line' as const, geometry: route, size: days.continuous, tooltip: [days.continuous] },
    ];
    const c = compileMap({ kind: 'symbol', latitude: lat, longitude: lon, layers }, rows, 400, 300);
    // The route rows are not points (no city) and the cities no lines: four marks, nothing unknown.
    expect([c.placed, c.unplaced]).toEqual([4, 0]);
    expect(c.structure?.layers.map((l) => l.mark)).toEqual(['circle', 'map']);
    const chart = await createChartView({ spec: c.spec as never, data: c.data });
    expect(chart.log.errors).toEqual([]);
    type Item = { bounds?: { x1: number; x2: number; y1: number; y2: number }; strokeWidth?: number; items?: unknown[] };
    const marks: Record<string, Item[]> = {};
    const visit = (mark: { marktype: string; name?: string; items?: Item[] }): void => {
      if (mark.marktype !== 'group') marks[`${mark.marktype}:${mark.name ?? ''}`] = mark.items ?? [];
      else for (const item of mark.items ?? []) for (const m of item.items ?? []) visit(m as never);
    };
    visit((chart.view.scenegraph() as unknown as { root: never }).root);
    chart.view.finalize();
    const strokes = marks['shape:rfm_layer_1_0_marks'] ?? [];
    expect([marks['symbol:rfm_layer_0_0_marks']?.length, strokes.length]).toEqual([2, 2]);
    // Width by the field from zero, as symbols are sized, over 1 to 8 px.
    expect(strokes.map((s) => s.strokeWidth).sort()).toEqual([expect.closeTo(4.5, 6), 8]);
    // The second line reaches far past the cities, and the fit keeps it on the canvas (its margin of 18 px included).
    const right = (items: Item[]): number => Math.max(...items.map((i) => i.bounds!.x2));
    expect(right(strokes)).toBeGreaterThan(right(marks['symbol:rfm_layer_0_0_marks'] ?? []) + 100);
    for (const s of strokes) {
      expect(s.bounds!.x1).toBeGreaterThanOrEqual(-18);
      expect(s.bounds!.x2).toBeLessThanOrEqual(382);
      expect(s.bounds!.y1).toBeGreaterThanOrEqual(-18);
      expect(s.bounds!.y2).toBeLessThanOrEqual(282);
    }
  });

  it('draws a line of one fixed width and colour, and counts an unreadable spatial value as unknown', () => {
    const route = field('route', 'string');
    const rows = [{ route: 'LINESTRING(0 0, 1 1)' }, { route: 'not a shape' }];
    const c = compileMap({ kind: 'line', geometry: route, color: '#929292' }, rows, 400, 300);
    expect([c.placed, c.unplaced]).toEqual([1, 1]);
    const unit = (c.spec['layer'] as { mark: Record<string, unknown>; encoding: Record<string, unknown> }[])[0]!;
    expect(unit.mark).toMatchObject({ type: 'geoshape', filled: false, stroke: '#929292' });
    expect(unit.encoding['strokeWidth']).toEqual({ value: 2.6 });
  });

  describe("a map's text, line and invisible marks", () => {
    type Item = { datum?: Record<string, unknown>; x?: number; y?: number; fill?: string; stroke?: string; text?: string; baseline?: string; size?: number; strokeWidth?: number };
    const scene = async (desc: MapDescription, rows: Record<string, unknown>[]): Promise<Record<string, Item[]>> => {
      const c = compileMap(desc, rows, 400, 300);
      const chart = await createChartView({ spec: c.spec as never, data: c.data });
      expect([chart.log.errors, chart.log.warnings]).toEqual([[], []]);
      const marks: Record<string, Item[]> = {};
      const visit = (mark: { marktype: string; name?: string; items?: Item[] }): void => {
        if (mark.marktype !== 'group') marks[`${mark.marktype}:${mark.name ?? ''}`] = mark.items ?? [];
        else for (const item of mark.items ?? []) for (const m of (item as { items?: unknown[] }).items ?? []) visit(m as never);
      };
      visit((chart.view.scenegraph() as unknown as { root: never }).root);
      chart.view.finalize();
      return marks;
    };
    const rows = [
      { country: 'France', lat: 46.6, lon: 2.4, sales: 3 },
      { country: 'Japan', lat: 36.2, lon: 138.3, sales: 1 },
      { country: 'Brazil', lat: -14.2, lon: -51.9, sales: 2 },
    ];

    it('draws a text mark as its label centred on the point, in the mark colour, over a transparent hit area', async () => {
      const desc: MapDescription = { kind: 'text', location: country, latitude: lat, longitude: lon, color: '#e15759', label: country.discrete, tooltip: [country.discrete] };
      const c = compileMap(desc, rows, 400, 300);
      expect(c.structure?.layers.map((l) => l.mark)).toEqual(['text']);
      const marks = await scene(desc, rows);
      const hits = marks['symbol:rfm_layer_0_0_marks'] ?? [];
      const text = marks['text:rfm_layer_0_0_label_marks'] ?? [];
      expect(hits.map((h) => [h.fill, h.strokeWidth ?? 0])).toEqual([['transparent', 0], ['transparent', 0], ['transparent', 0]]);
      expect(text.map((t) => [t.text, t.fill, t.baseline])).toEqual([
        ['France', '#e15759', 'middle'],
        ['Japan', '#e15759', 'middle'],
        ['Brazil', '#e15759', 'middle'],
      ]);
      // Centred: each text sits on its hit area's centre.
      text.forEach((t, i) => expect([t.x, t.y]).toEqual([hits[i]?.x, hits[i]?.y]));
    });

    it("draws nothing for a blank shape but keeps its hit area, tooltip and label, and names the mark Tableau's shape", async () => {
      const desc: MapDescription = { kind: 'symbol', shape: 'none', location: country, latitude: lat, longitude: lon, color: sales.continuous, halo: '#ffffff', label: country.discrete, tooltip: [country.discrete] };
      const c = compileMap(desc, rows, 400, 300);
      expect(c.structure?.layers.map((l) => l.mark)).toEqual(['shape']);
      const marks = await scene(desc, rows);
      expect(Object.keys(marks)).toEqual(['symbol:rfm_layer_0_0_marks', 'text:rfm_layer_0_0_label_marks']);
      expect(marks['symbol:rfm_layer_0_0_marks']?.map((h) => [h.fill, h.size])).toEqual([['transparent', 64], ['transparent', 64], ['transparent', 64]]);
      expect((c.data['rfm_map_rows'] ?? []).every((r) => typeof r['__rfm_map_tooltip'] === 'string' && r['__rfm_map_tooltip'] !== '')).toBe(true);
      // Today's circles are unchanged: a filled circle, named a circle.
      expect(compileMap({ ...desc, shape: undefined }, rows, 400, 300).structure?.layers.map((l) => l.mark)).toEqual(['circle']);
    });

    it("has the probe judge a blank shape's mark by its label: drawn when the label is in view, hidden when it is clipped", async () => {
      const desc: MapDescription = { kind: 'symbol', shape: 'none', location: country, latitude: lat, longitude: lon, label: country.discrete };
      const c = compileMap(desc, rows.slice(0, 1), 400, 300);
      expect(c.judgedByLabel).toEqual({ marks: ['rfm_layer_0_0_marks'], row: '__rfm_map_row' });
      expect(compileMap({ ...desc, shape: undefined }, rows, 400, 300).judgedByLabel.marks).toEqual([]);
      const marks = await scene(desc, rows.slice(0, 1));
      const item = (it: Item, hidden: ProbeHidden | null): ProbeItem => ({
        datum: it.datum as ProbeValue,
        bounds: { x: it.x ?? 0, y: it.y ?? 0, width: 1, height: 1 },
        hidden,
      });
      // As the probe reads it: the hit area is transparent, the label seen at its own place.
      const probed = (labelAt: { x: number; y: number } | null): { rendered: number; hidden: number } => {
        const label = item(marks['text:rfm_layer_0_0_label_marks']![0]!, null);
        if (labelAt) label.bounds = { ...label.bounds, ...labelAt };
        const chart = {
          rect: { x: 0, y: 0, width: 400, height: 300 },
          layers: [
            { name: 'rfm_layer_0_0_marks', markType: 'symbol', items: [item(marks['symbol:rfm_layer_0_0_marks']![0]!, 'transparent')] },
            { name: 'rfm_layer_0_0_label_marks', markType: 'text', items: [label] },
          ],
        } as unknown as ProbeChart;
        judgeByLabels(chart, c.judgedByLabel);
        const hits = chart.layers[0]!.items;
        return { rendered: hits.filter((h) => h.hidden == null).length, hidden: hits.filter((h) => h.hidden != null).length };
      };
      expect(probed(null)).toEqual({ rendered: 1, hidden: 0 });
      expect(probed({ x: 420, y: 10 })).toEqual({ rendered: 0, hidden: 1 });
    });

    it('draws a line through the points in path order, straight in the projection, with a point per row for the probe', async () => {
      const step = field('step', 'number');
      const ordered = rows.map((r, i) => ({ ...r, step: [2, 0, 1][i] }));
      const desc: MapDescription = { kind: 'path', location: country, latitude: lat, longitude: lon, path: step.continuous, color: '#4e79a7', tooltip: [country.discrete] };
      const c = compileMap(desc, ordered, 400, 300);
      expect(c.structure?.layers.map((l) => l.mark)).toEqual(['line']);
      expect(c.structure?.layers[0]?.encodings.map((e) => e.channel)).toContain('path');
      const marks = await scene(desc, ordered);
      const line = marks['line:rfm_layer_0_0_line_marks'] ?? [];
      const points = marks['symbol:rfm_layer_0_0_marks'] ?? [];
      // Japan (0), Brazil (1), France (2): the line's vertices in that order, at the points' centres.
      expect(line.map((v) => v.datum?.['country'])).toEqual(['Japan', 'Brazil', 'France']);
      for (const v of line) {
        const p = points.find((q) => q.datum?.['country'] === v.datum?.['country']);
        expect([v.x, v.y]).toEqual([p?.x, p?.y]);
      }
      expect([line[0]?.stroke, line[0]?.strokeWidth]).toEqual(['#4e79a7', 2.6]);
      expect(points.map((p) => p.fill)).toEqual(['transparent', 'transparent', 'transparent']);
      // No markers unless the worksheet draws them all; then a filled point at each vertex.
      expect(Object.keys(marks).some((k) => k.endsWith('_point_marks'))).toBe(false);
      const marked = await scene({ ...desc, markers: true, lineWidth: 1 }, ordered);
      expect(marked['line:rfm_layer_0_0_line_marks']?.[0]?.strokeWidth).toBe(1);
      expect(marked['symbol:rfm_layer_0_0_point_marks']?.map((p) => [p.fill, p.size])).toEqual([['#4e79a7', 16], ['#4e79a7', 16], ['#4e79a7', 16]]);
    });

    it("splits a line by a dimension on Detail but not by a measure there, as the chart grammar's line does", () => {
      const step = field('step', 'number');
      const route = field('route', 'string');
      const stop = field('stop', 'string', { role: 'measure' });
      const ordered = rows.map((r, i) => ({ ...r, step: i, route: ['a', 'a', 'b'][i], stop: `s${i}` }));
      const splitBy = (detail: MapDescription['detail']): unknown => {
        const desc: MapDescription = { kind: 'path', location: country, latitude: lat, longitude: lon, path: step.continuous, detail };
        const find = (node: unknown): Record<string, unknown> | undefined => {
          if (Array.isArray(node)) return node.map(find).find((n) => n !== undefined);
          if (node === null || typeof node !== 'object') return undefined;
          const o = node as Record<string, unknown>;
          if (o['name'] === 'rfm_layer_0_0_line') return o;
          return Object.values(o).map(find).find((n) => n !== undefined);
        };
        return (find(compileMap(desc, ordered, 400, 300).spec)?.['encoding'] as Record<string, unknown>)['detail'];
      };
      // An ATTR on Detail and the Path's own field split no line; a dimension does.
      expect(splitBy([stop.discrete, step.discrete])).toBeUndefined();
      expect(splitBy([route.discrete, stop.discrete])).toEqual([{ field: 'route', type: 'nominal' }]);
    });

    it('without a path, runs a line by longitude (an assumption: a chart line runs along its x)', async () => {
      const marks = await scene({ kind: 'path', location: country, latitude: lat, longitude: lon }, rows);
      expect(marks['line:rfm_layer_0_0_line_marks']?.map((v) => v.datum?.['country'])).toEqual(['Brazil', 'France', 'Japan']);
    });

    it('pads a fit of text or blank shapes as symbols, and of a line by none', () => {
      const padding = (desc: Partial<MapDescription>): unknown => compileMap({ kind: 'symbol', location: country, latitude: lat, longitude: lon, ...desc }, rows, 400, 300).spec['padding'];
      // 6% of 300 is 18, and a 64 px² symbol's radius 4.
      expect([padding({}), padding({ shape: 'none' }), padding({ kind: 'text' }), padding({ kind: 'path' })]).toEqual([22, 22, 22, 18]);
    });
  });
});