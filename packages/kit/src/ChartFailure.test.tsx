import { act, type ReactElement } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import type { TopLevelSpec } from 'vega-lite';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { byRegion, f } from '../bench/gallery-cases.js';
import { field } from './fields.js';
import { Chart, Layer } from './grammar/Chart.js';
import { text } from './grammar/template.js';
import type { MapFeature } from './map/compile.js';
import { MapChart } from './map/MapChart.js';
import { areaLoader } from './map/regions.js';
import { disableProbe, enableProbe, type ProbeChart } from './probe.js';
import { ScrollingTable } from './ScrollingTable.js';
import { VegaChart } from './VegaChart.js';

// A draw that fails after Vega has painted: by an error it logs while the run resolves, or by a throw.
const fault = vi.hoisted(() => ({ how: null as 'logged' | 'thrown' | null, message: '' }));
vi.mock('./render.js', async (original) => {
  const render = await original<typeof import('./render.js')>();
  return {
    ...render,
    createChartView: async (...args: Parameters<typeof render.createChartView>) => {
      const made = await render.createChartView(...args);
      if (!args[1]?.container) return made;
      args[1].logger?.warn('a warning is no error');
      if (fault.how === null) return made;
      if (fault.how === 'logged') {
        args[1].logger?.error(fault.message);
        args[1].logger?.error('the first error says why');
        return made;
      }
      made.view.finalize();
      throw new Error(fault.message);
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
  fault.how = null;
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

/** The chart's state once its draw has ended and React has shown it. */
async function draw(element: ReactElement): Promise<ProbeChart> {
  await act(async () => {
    root.render(element);
    await Promise.resolve();
  });
  await vi.waitFor(() => expect(globalThis.__rfmProbe?.snapshot().charts.map((c) => c.status)).not.toContain('pending'));
  await act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));
  const chart = globalThis.__rfmProbe?.snapshot().charts[0];
  if (!chart) throw new Error('no chart');
  return chart;
}

const alerts = (): HTMLElement[] => [...host.querySelectorAll<HTMLElement>('[role="alert"]')];
const stated = (): string | null | undefined => host.querySelector('[data-rfm-chart]')?.getAttribute('data-rfm-error');
const press = (key: string): void => act(() => {
  host.querySelector('[data-rfm-chart]')?.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }));
});
/** What Vega painted that a viewer sees. */
const seen = (): Element[] => [...host.querySelectorAll('svg.marks')].filter((svg) => !svg.closest('[style*="visibility: hidden"]'));
/** What a chart shows beside its plot: statements, a map's credit, frame and land, a mark's tooltip. */
const beside = (): number =>
  host.querySelectorAll('[data-rfm-omission], [data-rfm-map-note], [data-rfm-map-frame], [data-rfm-map-background]:not([style*="visibility: hidden"])').length +
  document.querySelectorAll('[data-rfm-tooltip]').length;

/** The screen, the root's attribute and the probe say the same, once. */
function expectFailure(chart: ProbeChart): void {
  expect(chart.status).toBe('error');
  expect(alerts().map((e) => e.textContent)).toEqual([`This chart could not be drawn. ${chart.error}`]);
  expect(stated()).toBe(chart.error);
  expect(seen()).toEqual([]);
  expect(beside()).toBe(0);
}

function expectDrawn(chart: ProbeChart): void {
  expect([chart.status, chart.error]).toEqual(['rendered', null]);
  expect(alerts()).toEqual([]);
  expect(stated()).toBeNull();
  expect(seen()).not.toEqual([]);
}

const unlabelled = <Chart id="c" data={byRegion} rows={[f.region.discrete]}><Layer mark="text" /></Chart>;
const gantt = <Chart id="c" data={byRegion} rows={[f.region.discrete]}><Layer mark="gantt" /></Chart>;
const bars = (data = byRegion, onSelect?: () => void): ReactElement => (
  <Chart id="c" data={data} rows={[f.region.discrete]} columns={[f.units.continuous]} width={300} height={200} omission="A line is missing" onSelect={onSelect}>
    <Layer mark="bar" tooltipText={text`${f.units}`} />
  </Chart>
);

describe('a chart whose draw fails says so in its place', () => {
  it('states an invalid description, then another, and goes on the next good draw', async () => {
    const first = await draw(unlabelled);
    expect(first.error).toMatch(/needs a label/);
    expectFailure(first);
    const second = await draw(gantt);
    expect(second.error).toMatch(/needs a continuous field/);
    expectFailure(second);
    const child = await draw(<Chart id="c" data={byRegion} rows={[f.region.discrete]}><span /></Chart>);
    expect(child.error).toMatch(/unexpected child/);
    expectFailure(child);
    const good = bars();
    act(() => root.render(good));
    // Until this draw has ended, the error of the last one stands.
    expect(alerts().map((e) => e.textContent)).toEqual([`This chart could not be drawn. ${child.error}`]);
    expectDrawn(await draw(good));
  });

  it('says nothing of a valid chart without rows', async () => {
    expectDrawn(await draw(bars([])));
  });

  it('is announced once while the same failure repeats', async () => {
    await draw(unlabelled);
    const [alert] = alerts();
    if (!alert) throw new Error('no alert');
    const changed = vi.fn();
    const observer = new MutationObserver(changed);
    observer.observe(alert, { attributes: true, childList: true, characterData: true, subtree: true });
    await draw(<Chart id="c" data={[...byRegion]} rows={[f.region.discrete]}><Layer mark="text" /></Chart>);
    observer.disconnect();
    expect(alerts()).toHaveLength(1);
    expect(alerts()[0]).toBe(alert);
    expect(changed).not.toHaveBeenCalled();
  });

  it('is stated once inside a table that scrolls', async () => {
    const table = <ScrollingTable id="c" data={byRegion} rows={[f.region.discrete]} width={200} height={60}><Layer mark="text" /></ScrollingTable>;
    expectFailure(await draw(table));
    expect(host.querySelector('[data-rfm-scroll] [role="alert"]')).not.toBeNull();
  });

  it('states outlines that do not load, and goes when they do', async () => {
    const sun: MapFeature = {
      type: 'Feature',
      id: 'XX-1',
      properties: { name: 'Sun Meadow', keys: ['sun meadow'] },
      geometry: { type: 'Polygon', coordinates: [[[5, 5], [5, 7], [7, 7], [7, 5], [5, 5]]] },
    };
    const map = (file: () => Promise<string>): ReactElement => (
      <MapChart
        id="c"
        kind="filled"
        area={field('area', 'string')}
        location={field('place', 'string')}
        areas={[]}
        data={[{ place: 'Sun Meadow', area: 'XX-1' }]}
        loadAreas={areaLoader({ 'one.json': file }, { XX: ['one.json'] })}
        width={300}
        height={200}
      />
    );
    expectFailure(await draw(map(() => Promise.reject(new Error('one.json: 404')))));
    expectDrawn(await draw(map(() => Promise.resolve(JSON.stringify({ type: 'FeatureCollection', features: [sun] })))));
  });

  const spec: TopLevelSpec = { data: { name: 'table' }, mark: 'bar', encoding: { x: { field: 'region', type: 'nominal' }, y: { field: 'units', type: 'quantitative' } } };
  const places = [{ city: 'A', lat: 45.5, lon: -73.6 }, { city: 'B', lat: 52.5, lon: 13.4 }];
  // The number is of what each shows beside its plot when drawn.
  const kinds: [string, number, () => ReactElement][] = [
    ['Chart', 1, () => bars([...byRegion])],
    ['MapChart', 3, () => <MapChart id="c" kind="symbol" data={[...places]} location={field('city', 'string')} latitude={field('lat', 'number')} longitude={field('lon', 'number')} width={300} height={200} credit="Land: a map" framed />],
    ['VegaChart', 0, () => <VegaChart id="c" spec={spec} data={{ table: byRegion }} />],
  ];
  it.each(kinds)('%s: hides what a failed draw painted, whether it logged or threw, and shows the next good draw', async (_kind, notes, chart) => {
    for (const [how, message] of [['logged', 'no <b>scale</b> named "units"'], ['thrown', 'no view'], ['thrown', '']] as const) {
      Object.assign(fault, { how, message });
      const failed = await draw(chart());
      expect(failed.error).toBe(fault.message);
      expectFailure(failed);
      expect(host.querySelectorAll('svg.marks').length).toBeGreaterThan(0);
    }
    fault.how = null;
    expectDrawn(await draw(chart()));
    expect(beside()).toBe(notes);
  });

  it('takes no key but Escape, and tells of no mark', async () => {
    const onSelect = vi.fn();
    const told = (): string | null | undefined => host.querySelector('[aria-live]')?.textContent;
    await draw(bars(byRegion, onSelect));
    press('ArrowRight');
    press('Enter');
    const first = told();
    expect([first, beside(), onSelect.mock.calls.length]).toEqual([expect.stringMatching(/\d/), 2, 1]);
    Object.assign(fault, { how: 'logged', message: 'no scale' });
    expectFailure(await draw(bars([...byRegion], onSelect)));
    expect(told()).toBe('');
    press('ArrowRight');
    press('Enter');
    expect(onSelect).toHaveBeenCalledOnce();
    press('Escape');
    expect(onSelect).toHaveBeenLastCalledWith([], []);
    fault.how = null;
    expectDrawn(await draw(bars([...byRegion], onSelect)));
    expect(told()).toBe(first);
  });

  it('VegaChart: states an error that Vega itself logs, in the size the chart had', async () => {
    const broken: TopLevelSpec = { data: { values: [{ payload: null }] }, transform: [{ calculate: 'datum.payload.missing', as: 'text' }], mark: 'text', encoding: { text: { field: 'text', type: 'nominal' } } };
    const failed = await draw(<VegaChart id="c" spec={broken} width={300} height={200} />);
    expect(failed.error).toMatch(/Cannot read properties of null/);
    expectFailure(failed);
    const [chart, alert] = [...host.children].map((e) => (e as HTMLElement).style);
    expect([chart?.height, alert?.width, alert?.height]).toEqual(['0px', '300px', '200px']);
  });

  /** How many of its other lines and boxes a chart shows. */
  const lines = (): number =>
    host.querySelectorAll('[data-rfm-omission], [data-rfm-refusal], [data-rfm-tooltip], [data-rfm-map-frame], [data-rfm-map-note], [data-rfm-unknown]').length;
  const spoken = (): string => [...host.querySelectorAll('[aria-live]')].map((e) => e.textContent).join('');
  const point = (type: string): void => act(() => {
    host.querySelector('svg.marks .role-mark path')?.dispatchEvent(new MouseEvent(type, { bubbles: true, clientX: 40, clientY: 50 }));
  });
  const land: MapFeature = {
    type: 'Feature',
    id: 'L',
    properties: { name: 'Land', keys: ['land'] },
    geometry: { type: 'Polygon', coordinates: [[[0, 0], [0, 9], [9, 9], [9, 0], [0, 0]]] },
  };
  const near = [{ city: 'A', lat: 5, lon: 5 }, { city: 'B', lat: 5.2, lon: 5.2 }, { city: 'C', lat: null, lon: null }];
  const refuse = vi.fn(() => 'refused');
  const talkative: [string, number, () => ReactElement][] = [
    ['Chart', 3, () => (
      <Chart id="c" data={[...byRegion]} rows={[f.region.discrete]} columns={[f.units.continuous]} title="A title" omission="A line is missing" onSelect={refuse} width={300} height={200}>
        <Layer mark="bar" tooltip={[f.region.discrete]} />
      </Chart>
    )],
    ['MapChart', 6, () => (
      <MapChart
        id="c"
        kind="symbol"
        data={[...near]}
        location={field('city', 'string')}
        latitude={field('lat', 'number')}
        longitude={field('lon', 'number')}
        tooltip={[field('city', 'string').discrete]}
        background={{ type: 'FeatureCollection', features: [land] }}
        title="A title"
        credit="(c) somebody"
        framed
        streets
        onSelect={refuse}
        width={300}
        height={200}
      />
    )],
  ];
  it.each(talkative)('%s: shows the notice below the title and none of its other lines, and shows them again after', async (_kind, all, chart) => {
    const box = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 300, 25));
    try {
      const use = (): void => { press('ArrowDown'); press('Enter'); point('click'); point('pointermove'); };
      await draw(chart());
      use();
      expect(lines()).toBe(all);
      Object.assign(fault, { how: 'logged', message: 'no scale' });
      expectFailure(await draw(chart()));
      point('pointermove');
      expect([lines(), spoken()]).toEqual([0, '']);
      expect(alerts()[0]?.style.top).toBe('min(25px, max(0px, 100% - 2.25rem))');
      refuse.mockClear();
      press('Enter');
      expect(refuse).not.toHaveBeenCalled();
      fault.how = null;
      expectDrawn(await draw(chart()));
      use();
      expect(lines()).toBe(all);
    } finally {
      box.mockRestore();
    }
  });

  it('VegaChart: the notice has the chart\'s size, is white and scrolls, and the chart\'s element closes up', async () => {
    Object.assign(fault, { how: 'logged', message: 'x'.repeat(500) });
    await draw(<VegaChart id="c" spec={spec} data={{ table: byRegion }} width={240} height={120} />);
    const { width, height, backgroundColor, overflow, overflowWrap } = alerts()[0]?.style ?? {};
    expect({ width, height, backgroundColor, overflow, overflowWrap })
      .toEqual({ width: '240px', height: '120px', backgroundColor: 'rgb(255, 255, 255)', overflow: 'auto', overflowWrap: 'anywhere' });
    const closed = host.querySelector<HTMLElement>('[data-rfm-chart]')?.style;
    expect([closed?.height, closed?.overflow]).toEqual(['0px', 'hidden']);
  });

  it('is left out of the render a chart\'s mark colours are counted on', async () => {
    await draw(gantt);
    const shown = (): string[] => alerts().map((e) => getComputedStyle(e).visibility);
    expect(shown()).toEqual(['visible']);
    globalThis.__rfmProbe?.isolateMarks(true);
    expect(shown()).toEqual(['hidden']);
    globalThis.__rfmProbe?.isolateMarks(false);
  });
});
