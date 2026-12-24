import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { act, useState } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { field } from '../fields.js';
import type { SelectedMark, Selection } from '../grammar/Chart.js';
import { Dashboard, Zone } from '../layout.js';
import { disableProbe, enableProbe } from '../probe.js';
import { compileMap, featureOf, indexFeatures, mapMarkFields, type MapFeature, type MapGeography } from './compile.js';
import { GEONAMES_CREDIT } from './credit.js';
import { MapChart } from './MapChart.js';
import { areaLoader } from './regions.js';

// The tooltip drawers the maps register, by chart id: the drawn marks as the map reports them.
const drawers = vi.hoisted(() => new Map<string, (into: HTMLElement) => { marks?: readonly Record<string, unknown>[] }>());
vi.mock('../probe.js', async (original) => {
  const probe = await original<typeof import('../probe.js')>();
  return {
    ...probe,
    registerChart: (...args: Parameters<typeof probe.registerChart>) => {
      const tooltips = args[2]?.tooltips;
      if (tooltips) drawers.set(args[0], tooltips as never);
      return probe.registerChart(...args);
    },
  };
});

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
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

const city = field('city', 'string');
const lat = field('lat', 'number');
const lon = field('lon', 'number');
const rows = [
  { city: 'A', lat: 45.5, lon: -73.6 },
  { city: 'B', lat: 52.5, lon: 13.4 },
];

async function draw(credit?: string): Promise<HTMLElement> {
  await act(async () => {
    root.render(<MapChart id="m" kind="symbol" data={rows} location={city} latitude={lat} longitude={lon} width={300} height={200} credit={credit} />);
    await Promise.resolve();
  });
  const map = host.querySelector<HTMLElement>('[data-rfm-chart="m"]');
  if (!map) throw new Error('no map');
  return map;
}

describe('a map\'s credit', () => {
  it('is the licence file\'s line, word for word', () => {
    const licence = readFileSync(join(import.meta.dirname, '..', '..', '..', '..', 'crates', 'geo', 'data', 'LICENSE-geonames.md'), 'utf8');
    expect(licence.split(/\r?\n/)).toContain(`    ${GEONAMES_CREDIT}`);
  });

  it('is drawn in the corner of a map that may place a city by GeoNames, as a note the oracle skips', async () => {
    const map = await draw(GEONAMES_CREDIT);
    const credit = map.querySelector<HTMLElement>('[data-rfm-map-credit]');
    expect(credit?.textContent).toBe(GEONAMES_CREDIT);
    expect(credit?.hasAttribute('data-rfm-map-note')).toBe(true);
    expect(credit?.style.right).toBe('4px');
  });

  it('is not drawn on a map placed by public-domain data only', async () => {
    const map = await draw();
    expect(map.querySelector('[data-rfm-map-credit]')).toBeNull();
  });
});

describe('a map\'s drawn marks', () => {
  const grain = field('__rfm_grain', 'number');
  const region = field('region', 'string');
  const sales = field('sales', 'number', { title: 'Sales' });
  const day = field('day', 'date');
  const area = field('area', 'string');
  const north: MapGeography = {
    type: 'FeatureCollection',
    features: [
      {
        type: 'Feature',
        id: 'X1',
        properties: { name: 'North', keys: ['north'] },
        geometry: { type: 'Polygon', coordinates: [[[-100, 40], [-90, 40], [-90, 30], [-100, 30], [-100, 40]]] },
      },
    ],
  };
  const layers = [
    { kind: 'filled' as const, location: region, area, areas: [north], color: sales.continuous, tooltip: [region.discrete, sales.continuous], grain: 1 },
    { kind: 'symbol' as const, location: city, tooltip: [city.discrete, day.discrete], detail: [region.discrete], grain: 0 },
  ];

  it('are each layer\'s own fields, never the coordinates, area id or grain that place them', () => {
    expect(layers.map((l) => mapMarkFields(l))).toEqual([
      ['region', 'sales'],
      ['city', 'region', 'day'],
    ]);
    expect(mapMarkFields({ kind: 'symbol', location: city, tooltip: [lat.continuous] })).toEqual(['city', 'lat']);
  });

  it('are reported to the evidence per layer, with their values, their tooltip and a centre on the marks', async () => {
    enableProbe();
    try {
      const data = [
        { __rfm_grain: 1, region: 'North', area: 'X1', city: null, lat: 35, lon: -95, sales: 30, day: null },
        { __rfm_grain: 0, region: 'North', area: null, city: 'A', lat: 34, lon: -96, sales: 10, day: new Date('2024-03-01T00:00:00Z') },
        { __rfm_grain: 0, region: 'North', area: null, city: 'B', lat: 36, lon: -94, sales: 20, day: new Date('2024-03-02T00:00:00Z') },
      ];
      await act(async () => {
        root.render(
          <Dashboard id="d" width={300} height={200}>
            <Zone id="z" rect={[0, 0, 300, 200]}>
              <MapChart id="m" kind="symbol" data={data} latitude={lat} longitude={lon} grain={grain} layers={layers} width={300} height={200} />
            </Zone>
          </Dashboard>,
        );
        await Promise.resolve();
      });
      await vi.waitFor(() => {
        expect(globalThis.__rfmProbe?.snapshot().charts.every((c) => c.status !== 'pending')).toBe(true);
      });
      const tooltips = globalThis.__rfmProbe?.evidence('[data-rfm-dashboard]').tooltips[0];
      expect(tooltips?.rows).toBe(3);
      expect(tooltips?.marksComplete).toBe(true);
      expect(tooltips?.fields).toEqual(['city', 'day', 'region', 'sales']);
      expect(tooltips?.marks?.map((m) => [m.layer, m.values, m.tooltip])).toEqual([
        [0, [null, null, 'North', 30], 0],
        [1, ['A', '2024-03-01T00:00:00.000Z', 'North', null], 1],
        [1, ['B', '2024-03-02T00:00:00.000Z', 'North', null], 2],
      ]);
      // Centres lie on the marks' surface: a hit there is the map's, and each city lies where its coordinates put it.
      const svg = host.querySelector('[data-rfm-chart="m"] svg.marks');
      expect(svg).not.toBeNull();
      const hits: [number, number][] = [];
      document.elementFromPoint = (x: number, y: number) => {
        hits.push([x, y]);
        return svg;
      };
      let reached;
      try {
        reached = globalThis.__rfmProbe?.evidence('[data-rfm-dashboard]').tooltips[0];
      } finally {
        Reflect.deleteProperty(document, 'elementFromPoint');
      }
      expect(reached?.marks?.map((m) => m.reach)).toEqual([true, true, true]);
      const [shape, a, b] = hits.slice(-3);
      for (const [x, y] of hits.slice(-3)) {
        expect(x).toBeGreaterThan(0);
        expect(x).toBeLessThan(300);
        expect(y).toBeGreaterThan(0);
        expect(y).toBeLessThan(200);
      }
      expect(a && b && a[0] < b[0] && a[1] > b[1]).toBe(true);
      expect(shape && a && b && shape[0] > a[0] && shape[0] < b[0]).toBe(true);
    } finally {
      disableProbe();
    }
  });
});

describe('filled maps with mixed outlines and returned rows', () => {
  const place = field('place', 'string');
  const area = field('area', 'string');
  const amount = field('amount', 'number');
  const outline = (id: string, name: string, x: number): MapFeature => ({
    type: 'Feature',
    id,
    properties: { name, keys: [name.toLowerCase()] },
    geometry: { type: 'Polygon', coordinates: [[[x, 5], [x, 7], [x + 2, 7], [x + 2, 5], [x, 5]]] },
  });
  const pack = (...features: MapFeature[]): MapGeography => ({ type: 'FeatureCollection', features });
  const sun = outline('XX-1', 'Sun Meadow', 5);
  const moon = outline('XX-2', 'Moon Bank', 12);
  const star = outline('XX-3', 'Star Hill', 16);
  const desc = { kind: 'filled' as const, area, location: place, areas: [pack(sun, moon, star)] };
  const marks = (layer: number): SVGElement[] => [...host.querySelectorAll<SVGElement>(`.rfm_layer_${layer}_0_marks path`)];
  const omissions = (): (string | null)[] => [...host.querySelectorAll('details li')].map((e) => e.textContent);
  const toggle = async (open: boolean): Promise<void> => {
    await vi.waitFor(() => expect(host.querySelector('summary')).not.toBeNull());
    await act(async () => {
      host.querySelector<HTMLElement>('summary')?.click();
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(host.querySelector('details')?.open).toBe(open);
  };

  it('paints a mixed ID and fallback answer once per row when inline and fetched outline files overlap', async () => {
    const loadAreas = areaLoader({
      'one.json': () => Promise.resolve(JSON.stringify(pack(sun, {...sun}, moon))),
      'two.json': () => Promise.resolve(JSON.stringify(pack(moon, star))),
    }, { XX: ['one.json', 'two.json'] });
    const answer = [{ place: 'Sun Meadow' }, { place: 'Moon Bank', area: 'XX-2' }, { place: 'Star Hill', area: 'XX-3' }];
    await act(async () => {
      root.render(<MapChart id="m" {...desc} areas={[pack(sun, moon)]} data={answer} loadAreas={loadAreas} width={300} height={200} />);
      await Promise.resolve();
    });
    expect(marks(0)).toHaveLength(3);
    expect(host.querySelector('[data-rfm-unknown]')).toBeNull();
    expect(omissions()).toEqual([]);
  });

  it('keeps distinct shared keys ambiguous and resolves unique IDs and complete territory unions', () => {
    const namesake = outline('XX-4', 'Sun Meadow', 21);
    const idx = indexFeatures([pack(sun, moon), pack({...sun}, namesake)]);
    expect(featureOf({ place: 'Sun Meadow' }, desc, idx)).toBeUndefined();
    expect(featureOf({ place: 'Sun Meadow', area: 'XX-4' }, desc, idx)).toBe(namesake);
    expect(featureOf({ area: 'XX-1|XX-2' }, desc, idx)?.geometry).toMatchObject({
      type: 'MultiPolygon', coordinates: [expect.any(Array), expect.any(Array)],
    });
  });

  it('never draws either candidate for a conflicting ID, including as part of a union', () => {
    const conflict = outline('XX-1', 'Another Meadow', 23);
    const idx = indexFeatures([pack(sun, moon), pack(conflict)]);
    expect(featureOf({ area: 'XX-1' }, desc, idx)).toBeUndefined();
    expect(featureOf({ place: 'Sun Meadow' }, desc, idx)).toBeUndefined();
    expect(featureOf({ place: 'Another Meadow' }, desc, idx)).toBeUndefined();
    expect(featureOf({ area: 'XX-1|XX-2' }, desc, idx)).toBeUndefined();
    expect(featureOf({ place: 'Moon Bank' }, desc, idx)).toBe(moon);
  });

  it('keeps drawable territory members and names missing boundaries without calling them unknown', async () => {
    const areas = [pack(sun, moon, { ...outline('XX-4', 'Hollow', 25), geometry: null })];
    const data = [{ place: 'West Territory', area: 'XX-1|XX-4' }, { place: 'Hollow', area: 'XX-4' }];
    await act(() => {
      root.render(<MapChart id="m" {...desc} areas={areas} data={data} width={300} height={200} />);
      return Promise.resolve();
    });
    expect(marks(0)).toHaveLength(1);
    expect(marks(0)[0]?.getAttribute('d')).toMatch(/^M/);
    expect(host.querySelector('[data-rfm-unknown]')).toBeNull();
    await toggle(true);
    expect(omissions()).toEqual(['West Territory: No boundary for Hollow', 'Hollow: No boundary to draw']);
  });

  it('opens above the marks without clearing a selection, and follows selection and clear', async () => {
    const sunRow = { place: 'Sun Meadow' };
    const selectionAnswer = [sunRow, { place: 'Filtered Ridge' }];
    const all = [sunRow, { place: 'Lost Ridge' }];
    const changes = vi.fn<(selection: Selection) => void>();
    function Selectable(): React.JSX.Element {
      const [data, setData] = useState(all);
      return <MapChart id="m" {...desc} data={data} width={300} height={200} onSelect={(next) => {
        changes(next);
        setData(next.length ? selectionAnswer : all);
      }} />;
    }
    await act(() => {
      root.render(<Selectable />);
      return Promise.resolve();
    });
    const map = host.querySelector('[data-rfm-chart="m"]');
    const marksContainer = [...(map?.children ?? [])].find((el): el is HTMLElement => el instanceof HTMLElement && el.querySelector('svg.marks') !== null);
    const note = host.querySelector('details')?.parentElement;
    expect(note?.style.zIndex).toBe('2');
    expect(Number(note?.style.zIndex)).toBeGreaterThan(Number(marksContainer?.style.zIndex));
    await act(() => {
      marks(0)[0]?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
      return Promise.resolve();
    });
    expect(changes).toHaveBeenLastCalledWith([{ place: 'Sun Meadow' }]);
    await toggle(true);
    expect(changes).toHaveBeenCalledTimes(1);
    expect(omissions()).toEqual(['Filtered Ridge: No matching outline']);
    await act(() => {
      host.querySelector('svg.marks')?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
      return Promise.resolve();
    });
    expect(changes).toHaveBeenLastCalledWith([]);
    await vi.waitFor(() => expect(omissions()).toEqual(['Lost Ridge: No matching outline']));
  });

  it('only mounts the complete list while open, with answer-row numbers and plain conflict and colour reasons', async () => {
    const areas = [pack(sun, moon, star), pack(outline('XX-1', 'Elsewhere', 23))];
    const data = [{ place: 'Sun Meadow' }, { place: 'Sun Meadow' }, { place: 'Moon Bank', amount: Infinity }, { place: 'Star Hill', amount: 10 }];
    await act(() => {
      root.render(<MapChart id="m" {...desc} areas={areas} data={data} color={amount.continuous} width={300} height={200} />);
      return Promise.resolve();
    });
    expect(marks(0)).toHaveLength(1);
    expect(host.querySelector('details ul')).toBeNull();
    await toggle(true);
    expect(omissions()).toEqual([
      'Sun Meadow (row 1): Conflicting outlines for this place',
      'Sun Meadow (row 2): Conflicting outlines for this place',
      'Moon Bank: Missing or invalid colour value',
    ]);
    expect(host.querySelector('details p')?.textContent).toBe('Row numbers refer to the current results.');
    await toggle(false);
    expect(host.querySelector('details ul')).toBeNull();
  });

  it('reports the served fill omissions separately from geographic unknowns and non-fill layers', async () => {
    const layers = [
      { ...desc, grain: 1, color: amount.continuous, tooltip: [place.discrete, amount.continuous],
        areas: [pack(sun, moon, star, outline('XX-4', 'Shore', 20), outline('XX-5', 'Shore', 25),
          { ...outline('XX-6', 'Hollow', 30), geometry: null })] },
      { kind: 'symbol' as const, location: city, color: amount.continuous, grain: 0 },
    ];
    const numeric = [{ group: 1, place: 'Sun Meadow', amount: 10 }, { group: 1, place: 'Moon Bank', amount: 40 }];
    const nullFill = { group: 1, place: 'Star Hill', amount: null };
    const answer = [...numeric, nullFill, { group: 1, place: 'Shore' }, { group: 1, place: 'Hollow', area: 'XX-6' },
      { group: 1, place: 'Lost Ridge', area: 'XX-9' }, { group: 1, place: null },
      { group: 0, city: 'Dot', lat: 6, lon: 9, amount: 4 }, { group: 0, city: 'Null Dot', lat: 6, lon: 11, amount: null }];
    const group = field('group', 'number');
    const render = async (data: typeof answer): Promise<void> => act(async () => {
      root.render(<MapChart id="m" kind="filled" data={data} layers={layers} grain={group} latitude={lat} longitude={lon} width={300} height={200} />);
      await Promise.resolve();
    });
    await render(answer);
    await toggle(true);
    expect(omissions()).toEqual([
      'Star Hill (layer 1): Missing or invalid colour value',
      'Shore (layer 1): Ambiguous place name',
      'Hollow (layer 1): No boundary to draw',
      'Lost Ridge (layer 1): No outline for this place',
      '(Blank place) (layer 1): No matching outline',
    ]);
    expect(host.querySelector('summary')?.textContent).toBe('5 filled-map rows with missing fills');
    expect(host.querySelector('[data-rfm-unknown]')?.textContent).toBe('3 unknown');
    expect(marks(0)).toHaveLength(2);
    expect(marks(1)).toHaveLength(1);
    const fills = (): (string | null)[] => marks(0).map((mark) => mark.getAttribute('fill'));
    const withNull = fills();
    const compiled = compileMap({ ...desc, color: amount.continuous, tooltip: [place.discrete, amount.continuous] }, [nullFill], 300, 200);
    const nullRow = compiled.data['rfm_map_rows']?.[0];
    expect(nullRow).toMatchObject({ place: 'Star Hill', amount: null });
    expect(nullRow?.['__rfm_map_tooltip']).toContain('Star Hill');
    await render(numeric);
    expect(omissions()).toEqual([]);
    expect(host.querySelector('[data-rfm-unknown]')).toBeNull();
    expect(fills()).toEqual(withNull);
    await render(answer);
    await vi.waitFor(() => expect(host.querySelector('details')?.open).toBe(true));
    expect(omissions()).toHaveLength(5);
  });
});

describe('a map\'s selection', () => {
  type OnSelect = (s: Selection, marks: readonly SelectedMark[]) => unknown;
  const symbols = (): SVGElement[] => [...host.querySelectorAll<SVGElement>('[data-rfm-chart="m"] .mark-symbol path')];
  const click = (el: Element | undefined, init: MouseEventInit = {}): void =>
    act(() => {
      el?.dispatchEvent(new MouseEvent('click', { bubbles: true, ...init }));
    });
  const last = (onSelect: { mock: { lastCall?: Parameters<OnSelect> | undefined } }): [Selection, readonly SelectedMark[]] => onSelect.mock.lastCall ?? [[], []];

  async function drawSelectable(onSelect: OnSelect): Promise<HTMLElement> {
    await act(async () => {
      root.render(<MapChart id="m" kind="symbol" data={rows} location={city} latitude={lat} longitude={lon} width={300} height={200} onSelect={onSelect} />);
      await Promise.resolve();
    });
    await vi.waitFor(() => expect(symbols()).toHaveLength(2));
    const map = host.querySelector<HTMLElement>('[data-rfm-chart="m"]');
    if (!map) throw new Error('no map');
    return map;
  }

  it('hands the actions each selected mark with its layer and its query row, adding marks with a modifier key', async () => {
    const onSelect = vi.fn<OnSelect>();
    await drawSelectable(onSelect);
    const [a, b] = symbols();
    click(a);
    expect(last(onSelect)).toEqual([[{ city: 'A' }], [{ layer: 0, values: { city: 'A', lat: 45.5, lon: -73.6 } }]]);
    click(b, { shiftKey: true });
    expect(last(onSelect)).toEqual([
      [{ city: 'A' }, { city: 'B' }],
      [
        { layer: 0, values: { city: 'A', lat: 45.5, lon: -73.6 } },
        { layer: 0, values: { city: 'B', lat: 52.5, lon: 13.4 } },
      ],
    ]);
    click(a, { ctrlKey: true });
    expect(last(onSelect)).toEqual([[{ city: 'B' }], [{ layer: 0, values: { city: 'B', lat: 52.5, lon: 13.4 } }]]);
  });

  it('clears on a click off the marks and on Escape', async () => {
    const onSelect = vi.fn<OnSelect>();
    const map = await drawSelectable(onSelect);
    click(symbols()[0]);
    click(map.querySelector('svg.marks') ?? undefined);
    expect(last(onSelect)).toEqual([[], []]);
    click(symbols()[1]);
    expect(map.tabIndex).toBe(0);
    act(() => {
      map.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    });
    expect(last(onSelect)).toEqual([[], []]);
  });

  it('keeps its selection and states the refusal when the actions refuse one', async () => {
    const refusal = 'actionField: the chart has no field of the result column';
    const onSelect = vi.fn<OnSelect>((_s, marks) => (marks.some((m) => m.values['city'] === 'B') ? refusal : undefined));
    const map = await drawSelectable(onSelect);
    const [a, b] = symbols();
    click(a);
    expect(map.querySelector('[data-rfm-refusal]')).toBeNull();
    click(b, { shiftKey: true });
    expect(map.querySelector('[data-rfm-refusal]')?.getAttribute('data-rfm-refusal')).toBe(refusal);
    // The refused mark was not added: removing A empties the selection.
    click(a, { shiftKey: true });
    expect(last(onSelect)).toEqual([[], []]);
    expect(map.querySelector('[data-rfm-refusal]')).toBeNull();
  });

  it('reports the layer that draws the clicked mark on a map of several layers', async () => {
    const region = field('region', 'string');
    const grain = field('__rfm_grain', 'number');
    const data = [
      { __rfm_grain: 1, region: 'North', city: null, lat: 35, lon: -95 },
      { __rfm_grain: 0, region: 'North', city: 'A', lat: 34, lon: -96 },
    ];
    const layers = [
      { kind: 'symbol' as const, location: region, grain: 1 },
      { kind: 'symbol' as const, location: city, detail: [region.discrete], grain: 0 },
    ];
    const onSelect = vi.fn<OnSelect>();
    await act(async () => {
      root.render(<MapChart id="m" kind="symbol" data={data} latitude={lat} longitude={lon} grain={grain} layers={layers} width={300} height={200} onSelect={onSelect} />);
      await Promise.resolve();
    });
    await vi.waitFor(() => expect(symbols()).toHaveLength(2));
    const target = symbols().find((el) => (el as unknown as { __data__?: { datum?: { city?: unknown } } }).__data__?.datum?.city === 'A');
    click(target);
    expect(last(onSelect)).toEqual([[{ city: 'A', region: 'North' }], [{ layer: 1, values: data[1] }]]);
  });
});

describe('a map\'s frame', () => {
  const area = field('area', 'string');
  const square: MapGeography = {
    type: 'FeatureCollection',
    features: [
      {
        type: 'Feature',
        id: 'S1',
        properties: { name: 'Square', keys: ['square'] },
        geometry: { type: 'Polygon', coordinates: [[[-100, 40], [-90, 40], [-90, 30], [-100, 30], [-100, 40]]] },
      },
    ],
  };
  const frameOf = (map: HTMLElement): number[] => (map.getAttribute('data-rfm-map-extent') ?? '').split(',').map(Number);

  it('states its projection, the extent in degrees of its whole surface and the ground metres per px at its centre', async () => {
    await act(async () => {
      root.render(<MapChart id="m" kind="symbol" data={rows} location={city} latitude={lat} longitude={lon} extent={[-100, 30, -90, 40]} width={300} height={200} />);
      await Promise.resolve();
    });
    const map = host.querySelector<HTMLElement>('[data-rfm-chart="m"]');
    await vi.waitFor(() => expect(map?.getAttribute('data-rfm-map-extent')).toBeTruthy());
    expect(map?.getAttribute('data-rfm-map-projection')).toBe('mercator');
    const [w = NaN, s = NaN, e = NaN, n = NaN] = frameOf(map as HTMLElement);
    // The saved extent fills the whole 300 by 200 px surface with no margin, as Tableau shows a map's
    // fixed axes: its height spans it exactly, and its width is widened to the surface's shape.
    const y = (deg: number): number => Math.asinh(Math.tan((deg * Math.PI) / 180));
    expect(s).toBeCloseTo(30, 3);
    expect(n).toBeCloseTo(40, 3);
    expect(w).toBeLessThan(-100);
    expect(e).toBeGreaterThan(-90);
    expect(w + e).toBeCloseTo(-190, 3);
    // Mercator draws as many px per radian across as down: the surface is 300 by 200 px.
    expect((((e - w) * Math.PI) / 180) / (y(n) - y(s))).toBeCloseTo(300 / 200, 4);
    // Along the centre's parallel, the surface's 300 px span the extent's degrees of longitude.
    const centre = (Math.atan(Math.sinh((y(s) + y(n)) / 2)) * 180) / Math.PI;
    const metres = ((((e - w) * Math.PI) / 180) * 6378137 * Math.cos((centre * Math.PI) / 180)) / 300;
    expect(Number(map?.getAttribute('data-rfm-metres-per-pixel'))).toBeCloseTo(metres, 0);
  });

  it('frames its plot with a 1 px grey stroke only when asked, drawn in SVG so the marks render keeps it', async () => {
    await act(async () => {
      root.render(<MapChart id="m" kind="symbol" data={rows} location={city} latitude={lat} longitude={lon} width={300} height={200} framed />);
      await Promise.resolve();
    });
    const rect = host.querySelector('svg[data-rfm-map-frame] rect');
    expect([rect?.getAttribute('width'), rect?.getAttribute('height'), rect?.getAttribute('stroke')]).toEqual(['299', '199', '#d7d7d7']);
    await act(async () => {
      root.render(<MapChart id="m" kind="symbol" data={rows} location={city} latitude={lat} longitude={lon} width={300} height={200} />);
      await Promise.resolve();
    });
    expect(host.querySelector('[data-rfm-map-frame]')).toBeNull();
  });

  it('reports each drawn point\'s radius without its stroke and its coordinates, and neither for a filled area', async () => {
    enableProbe();
    try {
      await act(async () => {
        root.render(<MapChart id="m" kind="symbol" data={rows} location={city} latitude={lat} longitude={lon} size={100} width={300} height={200} />);
        await Promise.resolve();
      });
      await vi.waitFor(() => expect(host.querySelector('[data-rfm-chart="m"]')?.getAttribute('data-rfm-map-extent')).toBeTruthy());
      const points = drawers.get('m')?.(document.createElement('div')).marks;
      expect(points?.map((m) => [m['r'], m['lat'], m['lon']])).toEqual([
        [5, 45.5, -73.6],
        [5, 52.5, 13.4],
      ]);
      await act(async () => {
        root.render(<MapChart id="f" kind="filled" data={[{ area: 'S1', lat: 35, lon: -95 }]} location={area} area={area} areas={[square]} latitude={lat} longitude={lon} width={300} height={200} />);
        await Promise.resolve();
      });
      await vi.waitFor(() => expect(host.querySelector('[data-rfm-chart="f"]')?.getAttribute('data-rfm-map-extent')).toBeTruthy());
      const filled = drawers.get('f')?.(document.createElement('div')).marks;
      expect(filled).toHaveLength(1);
      expect(Object.keys(filled?.[0] ?? {}).filter((k) => ['r', 'lat', 'lon'].includes(k))).toEqual([]);
      const [w = NaN, s = NaN, e = NaN, n = NaN] = frameOf(host.querySelector<HTMLElement>('[data-rfm-chart="f"]') as HTMLElement);
      expect(w <= -100 && e >= -90 && s <= 30 && n >= 40).toBe(true);
    } finally {
      disableProbe();
    }
  });

  it("reports a blank shape's marks as shape none, and a line's points each with its coordinates", async () => {
    enableProbe();
    try {
      await act(async () => {
        root.render(<MapChart id="n" kind="symbol" shape="none" data={rows} location={city} latitude={lat} longitude={lon} width={300} height={200} />);
        await Promise.resolve();
      });
      await vi.waitFor(() => expect(host.querySelector('[data-rfm-chart="n"]')?.getAttribute('data-rfm-map-extent')).toBeTruthy());
      const blank = drawers.get('n')?.(document.createElement('div')).marks;
      expect(blank?.map((m) => [m['shape'], m['r'], m['lat']])).toEqual([
        ['none', 4, 45.5],
        ['none', 4, 52.5],
      ]);
      await act(async () => {
        root.render(<MapChart id="p" kind="path" data={rows} location={city} latitude={lat} longitude={lon} width={300} height={200} />);
        await Promise.resolve();
      });
      await vi.waitFor(() => expect(host.querySelector('[data-rfm-chart="p"]')?.getAttribute('data-rfm-map-extent')).toBeTruthy());
      const path = drawers.get('p')?.(document.createElement('div')).marks;
      expect(path?.map((m) => [m['shape'], m['lat'], m['lon']])).toEqual([
        [undefined, 45.5, -73.6],
        [undefined, 52.5, 13.4],
      ]);
    } finally {
      disableProbe();
    }
  });
});