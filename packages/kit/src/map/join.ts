import type { MapFeature } from './compile.js';

type Point = readonly [number, number];

/** The separator of the area ids of a territory's members in one value (`US-WA|US-OR`). */
export const AREA_SEPARATOR = '|';

/** The rings of a GeoJSON Polygon or MultiPolygon; none for any other geometry. */
function ringsOf(geometry: unknown): Point[][] {
  const g = geometry as { type?: unknown; coordinates?: unknown } | null;
  if (!g || !Array.isArray(g.coordinates)) return [];
  const polygons = g.type === 'Polygon' ? [g.coordinates] : g.type === 'MultiPolygon' ? g.coordinates : [];
  const out: Point[][] = [];
  for (const polygon of polygons as unknown[]) {
    if (!Array.isArray(polygon)) continue;
    for (const ring of polygon as unknown[]) {
      if (!Array.isArray(ring)) continue;
      const points = (ring as unknown[]).filter(
        (p): p is Point => Array.isArray(p) && typeof p[0] === 'number' && typeof p[1] === 'number',
      );
      if (points.length >= 4) out.push(points);
    }
  }
  return out;
}

const key = (p: Point): string => `${p[0]},${p[1]}`;

/** Twice the signed area of a ring on the plane of longitude and latitude (negative: clockwise). */
function signedArea(ring: readonly Point[]): number {
  let sum = 0;
  for (let i = 0; i + 1 < ring.length; i += 1) sum += ring[i]![0] * ring[i + 1]![1] - ring[i + 1]![0] * ring[i]![1];
  return sum;
}

function contains(ring: readonly Point[], [x, y]: Point): boolean {
  let inside = false;
  for (let i = 0, j = ring.length - 1; i < ring.length; j = i, i += 1) {
    const [xi, yi] = ring[i]!;
    const [xj, yj] = ring[j]!;
    if (yi > y !== yj > y && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) inside = !inside;
  }
  return inside;
}

/**
 * The rings of the union of `parts`' outlines: each part's directed edges, less every edge another
 * part runs the other way (the border two members share), chained back into rings. The bundled
 * outlines are simplified together, so neighbours share their border's vertices; what remains is
 * the joined shape's outer edge, as Tableau draws a custom territory (one outline per member of
 * the territory, none between the areas it joins). The parts' winding is kept: an outer ring
 * clockwise, a hole (an area of no member that members surround) anticlockwise.
 */
export function joinedRings(parts: readonly unknown[]): Point[][] {
  const edges = new Map<string, Point[]>();
  const add = (a: Point, b: Point): void => {
    const reverse = `${key(b)}>${key(a)}`;
    const back = edges.get(reverse);
    if (back && back.length > 0) {
      back.pop();
      if (back.length === 0) edges.delete(reverse);
      return;
    }
    const forward = `${key(a)}>${key(b)}`;
    const list = edges.get(forward) ?? [];
    list.push(b);
    edges.set(forward, list);
  };
  for (const geometry of parts) {
    for (const ring of ringsOf(geometry)) {
      for (let i = 0; i + 1 < ring.length; i += 1) {
        if (key(ring[i]!) !== key(ring[i + 1]!)) add(ring[i]!, ring[i + 1]!);
      }
    }
  }
  const from = new Map<string, Point[]>();
  for (const [edge, ends] of edges) {
    const start = edge.slice(0, edge.indexOf('>'));
    for (const end of ends) {
      const list = from.get(start) ?? [];
      list.push(end);
      from.set(start, list);
    }
  }
  const pointOf = (k: string): Point => k.split(',').map(Number) as unknown as Point;
  const rings: Point[][] = [];
  for (const start of [...from.keys()].sort()) {
    while ((from.get(start)?.length ?? 0) > 0) {
      const ring: Point[] = [pointOf(start)];
      let at = start;
      for (;;) {
        const next = from.get(at)?.pop();
        if (next === undefined) break;
        ring.push(next);
        at = key(next);
        if (at === start) break;
      }
      if (ring.length >= 4 && at === start) rings.push(ring);
    }
  }
  return rings;
}

/** The planar, area-weighted centroid of rings as [`joinedRings`] returns them (holes subtract). */
export function ringsCentroid(rings: readonly (readonly Point[])[]): Point | null {
  let area = 0;
  let cx = 0;
  let cy = 0;
  for (const ring of rings) {
    for (let i = 0; i + 1 < ring.length; i += 1) {
      const [x0, y0] = ring[i]!;
      const [x1, y1] = ring[i + 1]!;
      const cross = x0 * y1 - x1 * y0;
      area += cross;
      cx += (x0 + x1) * cross;
      cy += (y0 + y1) * cross;
    }
  }
  if (area === 0) return null;
  return [cx / (3 * area), cy / (3 * area)];
}

/** A territory's outline: one feature of the union of its members' outlines; `undefined` when none of them is bundled. */
export function joinFeatures(id: string, members: readonly (MapFeature | undefined)[]): MapFeature | undefined {
  const found = members.filter((m): m is MapFeature => m !== undefined);
  if (found.length === 0) return undefined;
  const rings = joinedRings(found.map((m) => m.geometry));
  const outers = rings.filter((r) => signedArea(r) < 0);
  const holes = rings.filter((r) => signedArea(r) >= 0);
  const polygons: Point[][][] = outers.map((r) => [r]);
  for (const hole of holes) {
    // A hole belongs to the smallest outer ring around it.
    let best = -1;
    for (let i = 0; i < outers.length; i += 1) {
      if (!contains(outers[i]!, hole[0]!)) continue;
      if (best < 0 || Math.abs(signedArea(outers[i]!)) < Math.abs(signedArea(outers[best]!))) best = i;
    }
    if (best >= 0) polygons[best]!.push(hole);
  }
  return {
    type: 'Feature',
    id,
    properties: { name: found.map((m) => m.properties.name).join(', '), keys: [] },
    geometry: { type: 'MultiPolygon', coordinates: polygons },
  };
}
