/**
 * A spatial value of a row as a GeoJSON geometry: what a map's `line` layer draws. Tableau's summary
 * data writes a spatial value as well-known text in its `GEOGRAPHY('…')` wrapper
 * (`GEOGRAPHY('LINESTRING(2.35 48.86, 13.4 52.52)')`), longitude first; a query may return the
 * bare text, and a GeoJSON geometry object is taken as it is. Points, lines and polygons, single or
 * multiple, in two dimensions (a third or fourth ordinate is dropped); anything else is `null`.
 */

/** A GeoJSON geometry, as `parseSpatial` returns it. */
export interface SpatialGeometry {
  readonly type: 'Point' | 'MultiPoint' | 'LineString' | 'MultiLineString' | 'Polygon' | 'MultiPolygon';
  readonly coordinates: unknown;
}

const TYPES: Readonly<Record<string, SpatialGeometry['type']>> = {
  POINT: 'Point',
  MULTIPOINT: 'MultiPoint',
  LINESTRING: 'LineString',
  MULTILINESTRING: 'MultiLineString',
  POLYGON: 'Polygon',
  MULTIPOLYGON: 'MultiPolygon',
};

/** How deep each type nests its positions: 0 a position, 1 a list of them, and so on. */
const DEPTH: Readonly<Record<SpatialGeometry['type'], number>> = {
  Point: 0,
  MultiPoint: 1,
  LineString: 1,
  MultiLineString: 2,
  Polygon: 2,
  MultiPolygon: 3,
};

/** The geometry of a spatial value; `null` when it is none, or not one this reads. */
export function parseSpatial(value: unknown): SpatialGeometry | null {
  if (value !== null && typeof value === 'object') return geoJson(value);
  if (typeof value !== 'string') return null;
  return wkt(unwrap(value.trim()));
}

/** The text inside `GEOGRAPHY('…')` or `GEOMETRY('…')`, and without an `SRID=…;` prefix. */
function unwrap(text: string): string {
  const wrapped = /^(?:GEOGRAPHY|GEOMETRY)\s*\(\s*'([\s\S]*)'\s*\)$/i.exec(text);
  const inner = (wrapped?.[1] ?? text).trim();
  return inner.replace(/^SRID=\d+;/i, '').trim();
}

function wkt(text: string): SpatialGeometry | null {
  const head = /^([A-Za-z]+)\s*(?:ZM|Z|M)?\s*/.exec(text);
  const type = head ? TYPES[head[1]!.toUpperCase()] : undefined;
  if (!head || !type) return null;
  const body = text.slice(head[0].length).trim();
  if (/^EMPTY$/i.test(body)) return null;
  const tree = nested(body);
  if (tree === null) return null;
  // A MULTIPOINT may list its points bare (`MULTIPOINT(1 2, 3 4)`) or each in parentheses.
  const points = type === 'MultiPoint' ? tree.map((t) => (Array.isArray(t) && t.length === 1 && typeof t[0] === 'string' ? t[0] : t)) : tree;
  const coordinates = positions(points, Math.max(1, DEPTH[type]));
  if (coordinates === null) return null;
  if (type === 'Point') return coordinates.length === 1 ? { type, coordinates: coordinates[0] } : null;
  return { type, coordinates };
}

type Tree = (string | Tree)[];

/** `( a, (b, c) )` as `['a', ['b', 'c']]`: the parenthesised lists of a well-known text. */
function nested(body: string): Tree | null {
  let i = 0;
  const list = (): Tree | null => {
    if (body[i] !== '(') return null;
    i += 1;
    const out: Tree = [];
    let token = '';
    while (i < body.length) {
      const c = body[i]!;
      if (c === '(') {
        const inner = list();
        if (inner === null) return null;
        out.push(inner);
        continue;
      }
      i += 1;
      if (c === ',' || c === ')') {
        if (token.trim() !== '') out.push(token.trim());
        token = '';
        if (c === ')') return out;
      } else token += c;
    }
    return null;
  };
  const tree = list();
  return tree !== null && body.slice(i).trim() === '' ? tree : null;
}

/** The positions of a tree `depth` lists deep, as numbers; `null` when one is not a position. */
function positions(tree: Tree, depth: number): unknown[] | null {
  const out: unknown[] = [];
  for (const t of tree) {
    if (depth === 1) {
      if (typeof t !== 'string') return null;
      const p = position(t);
      if (p === null) return null;
      out.push(p);
    } else {
      if (typeof t === 'string') return null;
      const inner = positions(t, depth - 1);
      if (inner === null) return null;
      out.push(inner);
    }
  }
  return out.length > 0 ? out : null;
}

function position(text: string): [number, number] | null {
  const parts = text.trim().split(/\s+/).map(Number);
  const [x, y] = parts;
  if (parts.length < 2 || x === undefined || y === undefined || !Number.isFinite(x) || !Number.isFinite(y)) return null;
  return [x, y];
}

function geoJson(value: object): SpatialGeometry | null {
  const v = value as { type?: unknown; coordinates?: unknown };
  const type = Object.values(TYPES).find((t) => t === v.type);
  return type !== undefined && Array.isArray(v.coordinates) ? { type, coordinates: v.coordinates } : null;
}
