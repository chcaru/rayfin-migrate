import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { field } from '../fields.js';
import { Dashboard, Zone } from '../layout.js';
import { disableProbe, enableProbe } from '../probe.js';
import { MapChart } from './MapChart.js';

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
  disableProbe();
  act(() => root.unmount());
  host.remove();
});

it('reports a map\'s plot as its whole surface, past the margin its projection fits inside', async () => {
  const city = field('city', 'string');
  const lat = field('lat', 'number');
  const lon = field('lon', 'number');
  const rows = [
    { city: 'A', lat: 45.5, lon: -73.6 },
    { city: 'B', lat: 52.5, lon: 13.4 },
  ];
  await act(async () => {
    root.render(
      <Dashboard id="d" width={300} height={200}>
        <Zone id="z" rect={[0, 0, 300, 200]}>
          <MapChart id="m" kind="symbol" data={rows} location={city} latitude={lat} longitude={lon} width={300} height={200} />
        </Zone>
      </Dashboard>,
    );
    await Promise.resolve();
  });
  await vi.waitFor(() => {
    expect(globalThis.__rfmProbe?.snapshot().charts.every((c) => c.status !== 'pending')).toBe(true);
  });
  // jsdom lays nothing out, so the rectangle is relative to the map's own surface.
  const plot = globalThis.__rfmProbe?.evidence('[data-rfm-dashboard]').plots.find((p) => p.zone === 'z');
  expect(plot?.rect).toEqual({ x: 0, y: 0, width: 300, height: 200 });
});
