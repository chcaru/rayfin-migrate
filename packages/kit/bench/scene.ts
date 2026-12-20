// Structural scenegraph summary and comparison for the fidelity diff. Runs in the browser and in
// Node; it only reads the public scenegraph of a Vega View.

/** One rendered item; bounds are in the coordinates of the enclosing group, as Vega stores them. */
export interface SceneItem {
  x: number;
  y: number;
  w: number;
  h: number;
  text?: string;
  fill?: string;
  stroke?: string;
  strokeWidth?: number;
  opacity?: number;
  fillOpacity?: number;
  size?: number;
  shape?: string;
  font?: string;
  fontSize?: number;
  fontWeight?: string | number;
  angle?: number;
  cornerRadius?: number;
  /** For path-like marks (line, area): number of path commands, a cheap shape fingerprint. */
  pathLen?: number;
}

/** One mark (a scenegraph node with items), keyed by its position in the tree. */
export interface SceneMark {
  key: string;
  marktype: string;
  role: string;
  name: string;
  items: SceneItem[];
}

interface SgItem {
  x?: number;
  y?: number;
  bounds?: { x1: number; y1: number; x2: number; y2: number };
  items?: SgMark[];
  text?: unknown;
  fill?: unknown;
  stroke?: unknown;
  strokeWidth?: number;
  opacity?: number;
  fillOpacity?: number;
  size?: number;
  shape?: string;
  font?: string;
  fontSize?: number;
  fontWeight?: string | number;
  angle?: number;
  cornerRadius?: number;
  path?: unknown;
  mark?: SgMark;
}

interface SgMark {
  marktype: string;
  role?: string;
  name?: string;
  items?: SgItem[];
}

function str(v: unknown): string | undefined {
  if (v === undefined || v === null) return undefined;
  if (typeof v === 'string') return v;
  if (Array.isArray(v)) return v.map(String).join('\n');
  return typeof v === 'number' || typeof v === 'boolean' ? String(v) : '[object]';
}

function round(n: number): number {
  return Math.round(n * 100) / 100;
}

/** Flattens a scenegraph root into marks in drawing order. */
export function summarizeScene(root: unknown): SceneMark[] {
  const out: SceneMark[] = [];
  const counts = new Map<string, number>();
  const visit = (mark: SgMark, path: string): void => {
    const role = mark.role ?? '';
    const name = mark.name ?? '';
    const base = `${path}/${mark.marktype}:${role}:${name}`;
    const n = counts.get(base) ?? 0;
    counts.set(base, n + 1);
    const key = `${base}#${n}`;
    const items: SceneItem[] = [];
    for (const it of mark.items ?? []) {
      const b = it.bounds;
      const item: SceneItem = {
        x: round(b ? b.x1 : (it.x ?? 0)),
        y: round(b ? b.y1 : (it.y ?? 0)),
        w: round(b ? b.x2 - b.x1 : 0),
        h: round(b ? b.y2 - b.y1 : 0),
      };
      const text = str(it.text);
      if (text !== undefined) item.text = text;
      const fill = str(it.fill);
      if (fill !== undefined) item.fill = fill;
      const stroke = str(it.stroke);
      if (stroke !== undefined) item.stroke = stroke;
      // Vega treats null and undefined alike (property unset), so both are recorded as absent.
      if (it.strokeWidth != null) item.strokeWidth = it.strokeWidth;
      if (it.opacity != null) item.opacity = it.opacity;
      if (it.fillOpacity != null) item.fillOpacity = it.fillOpacity;
      if (it.size != null) item.size = round(it.size);
      if (it.shape != null) item.shape = it.shape;
      if (it.font != null) item.font = it.font;
      if (it.fontSize != null) item.fontSize = it.fontSize;
      if (it.fontWeight != null) item.fontWeight = it.fontWeight;
      // Vega draws an unset angle as 0, so only a non-zero angle is a visible property.
      if (it.angle != null && it.angle !== 0) item.angle = it.angle;
      if (it.cornerRadius != null) item.cornerRadius = it.cornerRadius;
      if (typeof it.path === 'string') item.pathLen = (it.path.match(/[MLCQAZHVST]/gi) ?? []).length;
      items.push(item);
    }
    out.push({ key, marktype: mark.marktype, role, name, items });
    (mark.items ?? []).forEach((it, i) => {
      for (const child of it.items ?? []) visit(child, `${key}[${i}]`);
    });
  };
  visit(root as SgMark, '');
  return out;
}

/** One difference between two summaries. */
export interface SceneDiff {
  kind: 'mark-missing' | 'mark-extra' | 'count' | 'geometry' | 'text' | 'style';
  key: string;
  detail: string;
}

const STYLE_KEYS = [
  'fill',
  'stroke',
  'strokeWidth',
  'opacity',
  'fillOpacity',
  'size',
  'shape',
  'font',
  'fontSize',
  'fontWeight',
  'angle',
  'cornerRadius',
  'pathLen',
] as const;

/**
 * Compares `actual` (wrapper) with `expected` (direct Vega). Geometry within `tol` pixels is equal.
 * Differences are capped per mark so a systematic shift is reported once with its extent.
 */
export function compareScenes(expected: SceneMark[], actual: SceneMark[], tol = 0.5): SceneDiff[] {
  const diffs: SceneDiff[] = [];
  const byKey = new Map(actual.map((m) => [m.key, m]));
  const seen = new Set<string>();
  for (const e of expected) {
    const a = byKey.get(e.key);
    if (!a) {
      diffs.push({ kind: 'mark-missing', key: e.key, detail: `${e.items.length} items` });
      continue;
    }
    seen.add(e.key);
    if (a.items.length !== e.items.length) {
      diffs.push({ kind: 'count', key: e.key, detail: `${e.items.length} -> ${a.items.length}` });
    }
    const n = Math.min(a.items.length, e.items.length);
    let maxGeo = 0;
    let geoCount = 0;
    let firstGeo = '';
    const texts: string[] = [];
    const styles = new Map<string, string>();
    for (let i = 0; i < n; i++) {
      const ei = e.items[i];
      const ai = a.items[i];
      if (!ei || !ai) continue;
      const d = Math.max(Math.abs(ei.x - ai.x), Math.abs(ei.y - ai.y), Math.abs(ei.w - ai.w), Math.abs(ei.h - ai.h));
      if (d > tol) {
        geoCount++;
        if (d > maxGeo) maxGeo = d;
        if (!firstGeo) firstGeo = `item ${i}: (${ei.x},${ei.y},${ei.w}x${ei.h}) -> (${ai.x},${ai.y},${ai.w}x${ai.h})`;
      }
      if (ei.text !== ai.text && texts.length < 3) texts.push(`${JSON.stringify(ei.text)} -> ${JSON.stringify(ai.text)}`);
      for (const k of STYLE_KEYS) {
        if (ei[k] !== ai[k] && !styles.has(k)) styles.set(k, `${k}: ${JSON.stringify(ei[k])} -> ${JSON.stringify(ai[k])}`);
      }
    }
    if (geoCount) diffs.push({ kind: 'geometry', key: e.key, detail: `${geoCount}/${n} items moved, max ${round(maxGeo)}px; ${firstGeo}` });
    if (texts.length) diffs.push({ kind: 'text', key: e.key, detail: texts.join('; ') });
    if (styles.size) diffs.push({ kind: 'style', key: e.key, detail: [...styles.values()].join('; ') });
  }
  for (const a of actual) {
    if (!seen.has(a.key)) diffs.push({ kind: 'mark-extra', key: a.key, detail: `${a.items.length} items` });
  }
  return diffs;
}
