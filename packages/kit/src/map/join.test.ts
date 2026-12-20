import { describe, expect, it } from 'vitest';
import { featureOf, indexFeatures, type MapFeature } from './compile.js';
import { joinedRings, joinFeatures, ringsCentroid } from './join.js';

// A unit square at (x, y), wound clockwise as the bundled outlines are, with a vertex at the
// middle of each side so that neighbours share their border's vertices.
function square(id: string, x: number, y: number): MapFeature {
  const ring = [
    [x, y],
    [x, y + 0.5],
    [x, y + 1],
    [x + 0.5, y + 1],
    [x + 1, y + 1],
    [x + 1, y + 0.5],
    [x + 1, y],
    [x + 0.5, y],
    [x, y],
  ];
  return { type: 'Feature', id, properties: { name: id, keys: [] }, geometry: { type: 'MultiPolygon', coordinates: [[ring]] } };
}

const onLine = (rings: readonly (readonly (readonly number[])[])[], x: number): number =>
  rings.flat().filter((p) => p[0] === x && p[1]! > 0 && p[1]! < 1).length;

describe('a territory joins its members outlines', () => {
  it('draws the outer edge only, none of the border its members share', () => {
    const rings = joinedRings([square('A', 0, 0).geometry, square('B', 1, 0).geometry]);
    expect(rings).toHaveLength(1);
    expect(onLine(rings, 1)).toBe(0);
    expect(ringsCentroid(rings)).toEqual([1, 0.5]);
  });

  it('keeps an area of no member that members surround as a hole of the joined shape', () => {
    const ring: MapFeature[] = [];
    for (let x = 0; x < 3; x += 1) for (let y = 0; y < 3; y += 1) if (x !== 1 || y !== 1) ring.push(square(`${x}${y}`, x, y));
    const joined = joinFeatures('ring', ring);
    const polygons = (joined?.geometry as { coordinates: number[][][][] }).coordinates;
    expect(polygons).toHaveLength(1);
    expect(polygons[0]).toHaveLength(2);
    expect(ringsCentroid(polygons[0]!.map((r) => r.map((p) => [p[0]!, p[1]!] as const)))).toEqual([1.5, 1.5]);
  });

  it('is the outline of a row whose area lists its members, and leaves a single area as it was', () => {
    const idx = indexFeatures([{ type: 'FeatureCollection', features: [square('A', 0, 0), square('B', 1, 0), square('C', 5, 5)] }]);
    const desc = { area: { name: 'area', title: 'area' } } as Parameters<typeof featureOf>[1];
    const joined = featureOf({ area: 'A|B' }, desc, idx);
    expect(joined?.id).toBe('A|B');
    expect((joined?.geometry as { coordinates: unknown[] }).coordinates).toHaveLength(1);
    expect(featureOf({ area: 'C' }, desc, idx)?.id).toBe('C');
    // A member that is not bundled is left out; a territory of none draws nothing.
    expect(featureOf({ area: 'A|Z' }, desc, idx)?.properties.name).toBe('A');
    expect(featureOf({ area: 'Y|Z' }, desc, idx)).toBeUndefined();
  });
});
