import type { View } from 'vega';

/** The projection a map draws with: a d3-geo projection, as Vega holds it under the spec's name. */
export interface MapProjection {
  (point: [number, number]): [number, number] | null;
  invert?(point: [number, number]): [number, number] | null;
  scale(): number;
}

/** What a drawn map states about its frame, on its root, for the probe and the oracle. */
export interface MapFrame {
  /** The plot rectangle as drawn, in degrees: west below east, unwrapped across the antimeridian. */
  readonly extent: readonly [west: number, south: number, east: number, north: number];
  /** Ground metres per CSS pixel along the parallel at the plot's centre. */
  readonly metresPerPixel: number;
}

/** The radius Web Mercator projects the sphere at, in metres (WGS 84's semi-major axis). */
const EARTH_RADIUS = 6378137;

/** The projection a view built from a compiled spec draws with, or `null` when it has none. */
export function viewProjection(view: View, spec: unknown): MapProjection | null {
  const name = (spec as { projections?: readonly { name?: unknown }[] } | null)?.projections?.[0]?.name;
  if (typeof name !== 'string') return null;
  try {
    const p = view.scale(name) as unknown as MapProjection | null;
    return typeof p === 'function' && typeof p.invert === 'function' ? p : null;
  } catch {
    return null;
  }
}

/** A longitude in [-180, 180). */
function normalLon(lon: number): number {
  return ((((lon + 180) % 360) + 360) % 360) - 180;
}

/** The padding round a view's plot, in px, as Vega reports it. */
export interface FramePadding {
  readonly top?: number | undefined;
  readonly left?: number | undefined;
  readonly right?: number | undefined;
  readonly bottom?: number | undefined;
}

/**
 * The frame of a plot `width` by `height` px drawn by a Mercator projection, over the whole surface
 * the map draws on: the plot and the `padding` round it, where the land and the marks also draw
 * (Tableau's pane is the whole zone). `null` when the projection cannot be inverted.
 */
export function mapFrame(projection: MapProjection, width: number, height: number, padding: FramePadding = {}): MapFrame | null {
  const invert = projection.invert?.bind(projection);
  if (!invert || width <= 0 || height <= 0) return null;
  const { top = 0, left = 0, right = 0, bottom = 0 } = padding;
  const sw = invert([-left, height + bottom]);
  const ne = invert([width + right, -top]);
  const centre = invert([(width + right - left) / 2, (height + bottom - top) / 2]);
  if (!sw || !ne || !centre || ![...sw, ...ne, ...centre].every(Number.isFinite)) return null;
  // A Mercator projection draws `scale` px per radian of longitude, at every latitude, so the
  // edges are the centre's longitude less and plus half the surface's width: unwrapped (west below
  // east), as Tableau states a view that crosses the antimeridian or is wider than a turn.
  const halfSpan = ((width + left + right) / 2 / projection.scale()) * (180 / Math.PI);
  const middle = normalLon(centre[0]);
  const metresPerPixel = (EARTH_RADIUS * Math.cos((centre[1] * Math.PI) / 180)) / projection.scale();
  if (!Number.isFinite(metresPerPixel) || metresPerPixel <= 0 || !Number.isFinite(halfSpan)) return null;
  return { extent: [middle - halfSpan, sw[1], middle + halfSpan, ne[1]], metresPerPixel };
}

/** The attribute value of an extent: `west,south,east,north`, in degrees to 6 places. */
export function extentAttribute(extent: MapFrame['extent']): string {
  return extent.map((v) => String(Math.round(v * 1e6) / 1e6)).join(',');
}
