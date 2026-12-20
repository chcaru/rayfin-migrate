import { describe, expect, it } from 'vitest';
import { mapFrame, type MapProjection } from './frame.js';

/** A Mercator projection centred at `lon`, `scale` px a radian, whose inverse wraps longitudes into [-180, 180) as d3's does. */
function mercator(lon: number, scale: number, width: number, height: number): MapProjection {
  const rad = Math.PI / 180;
  const wrap = (l: number): number => ((((l + 180) % 360) + 360) % 360) - 180;
  const p = ((point: [number, number]) => [width / 2 + (point[0] - lon) * rad * scale, height / 2 - Math.log(Math.tan(Math.PI / 4 + (point[1] * rad) / 2)) * scale]) as MapProjection;
  p.invert = ([x, y]: [number, number]): [number, number] => [wrap(lon + (x - width / 2) / scale / rad), (2 * Math.atan(Math.exp((height / 2 - y) / scale)) - Math.PI / 2) / rad];
  p.scale = () => scale;
  return p;
}

describe('mapFrame', () => {
  it('states a view wider than a turn, and one across the antimeridian, unwrapped with west below east', () => {
    const wide = mapFrame(mercator(0, 800 / ((406 * Math.PI) / 180), 800, 400), 800, 400);
    expect(wide?.extent[0]).toBeCloseTo(-203, 6);
    expect(wide?.extent[2]).toBeCloseTo(203, 6);
    const pacific = mapFrame(mercator(180, 400 / ((40 * Math.PI) / 180), 400, 300), 400, 300);
    expect(pacific?.extent[0]).toBeCloseTo(-200, 6);
    expect(pacific?.extent[2]).toBeCloseTo(-160, 6);
  });

  it('includes the padding round the plot', () => {
    const scale = 300 / ((30 * Math.PI) / 180);
    const frame = mapFrame(mercator(-100, scale, 300, 200), 300, 200, { left: 30, right: 30 });
    expect(frame?.extent[0]).toBeCloseTo(-118, 6);
    expect(frame?.extent[2]).toBeCloseTo(-82, 6);
  });
});
