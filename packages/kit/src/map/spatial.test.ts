import { describe, expect, it } from 'vitest';
import { parseSpatial } from './spatial.js';

describe('parseSpatial', () => {
  it("reads Tableau's GEOGRAPHY('…') text, longitude first", () => {
    expect(parseSpatial("GEOGRAPHY('LINESTRING(2.35 48.86, 13.4 52.52)')")).toEqual({
      type: 'LineString',
      coordinates: [
        [2.35, 48.86],
        [13.4, 52.52],
      ],
    });
  });

  it('reads bare text, an SRID prefix, and drops a third ordinate', () => {
    expect(parseSpatial('SRID=4326;POINT Z (1 2 3)')).toEqual({ type: 'Point', coordinates: [1, 2] });
    expect(parseSpatial('MULTILINESTRING((0 0, 1 1), (2 2, 3 3))')).toEqual({
      type: 'MultiLineString',
      coordinates: [
        [
          [0, 0],
          [1, 1],
        ],
        [
          [2, 2],
          [3, 3],
        ],
      ],
    });
  });

  it('reads a MULTIPOINT with its points bare or in parentheses', () => {
    const both = { type: 'MultiPoint', coordinates: [[1, 2], [3, 4]] };
    expect(parseSpatial('MULTIPOINT(1 2, 3 4)')).toEqual(both);
    expect(parseSpatial('MULTIPOINT((1 2), (3 4))')).toEqual(both);
  });

  it('reads polygons and takes a GeoJSON geometry as it is', () => {
    expect(parseSpatial('POLYGON((0 0, 1 0, 1 1, 0 0))')?.type).toBe('Polygon');
    expect(parseSpatial('MULTIPOLYGON(((0 0, 1 0, 1 1, 0 0)))')?.type).toBe('MultiPolygon');
    expect(parseSpatial({ type: 'LineString', coordinates: [[0, 0], [1, 1]] })?.type).toBe('LineString');
  });

  it('is null for an empty, unknown or malformed value', () => {
    for (const v of ['LINESTRING EMPTY', 'CIRCLE(0 0, 1)', 'LINESTRING(0 0, 1', 'POINT(a b)', 'POINT(1 2, 3 4)', '', null, 3, { type: 'Point' }]) {
      expect(parseSpatial(v)).toBeNull();
    }
  });
});
