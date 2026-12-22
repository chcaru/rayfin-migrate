/**
 * Scale descriptions for color, size and shape. One description serves both the chart (it compiles
 * to an explicit Vega-Lite scale) and the separate legend components, so the two always agree.
 * Nothing is left to a library default: domains, member orders and ranges are resolved here.
 */

import type { Field, FieldUse, MeasureValues } from '../fields.js';
import { automaticNumberFormat, defaultFormat, type Formatter } from '../format.js';
import type { Row } from '../render.js';

/**
 * Tableau 10, Tableau's default categorical palette since Tableau 10.0, in Tableau's order: what a field takes when
 * the workbook names no palette. Source: the colors Tableau itself writes into workbooks when a member's default color
 * is fixed (all ten occur in the corpus, and no other color does for such members). d3-scale-chromatic publishes the
 * palette as `schemeTableau10`, "authored by Tableau as part of Tableau 10", one unit off in four channels
 * (`f28e2c`, `edc949`, `af7aa1`, `bab0ab`); Tableau's own files are taken over it. A workbook that names the palette
 * `tableau-10` means the older Tableau 10 Classic, which is not this one.
 */
export const TABLEAU_10 = [
  '#4e79a7',
  '#f28e2b',
  '#e15759',
  '#76b7b2',
  '#59a14f',
  '#edc948',
  '#b07aa1',
  '#ff9da7',
  '#9c755f',
  '#bab0ac',
] as const;

/** Default sequential ramp (light to dark blue). */
export const DEFAULT_SEQUENTIAL = ['#c4dcef', '#2a5783'] as const;
/** Default diverging ramp (orange, light grey, blue). */
export const DEFAULT_DIVERGING = ['#c25b1b', '#ececec', '#2b6aa6'] as const;
/** Default color of a mark whose value on a sequential or diverging ramp is null. */
export const DEFAULT_NULL_COLOR = '#d4d4d4';
/** Default shape palette, in Vega symbol names. */
export const DEFAULT_SHAPES = ['circle', 'square', 'cross', 'diamond', 'triangle-up', 'triangle-down', 'triangle-left', 'triangle-right'] as const;

/** A discrete member. Dates are matched by time value. */
export type Member = string | number | boolean | Date | null;

/** Member-to-value assignments, keyed by {@link memberKey} (the string, the number as a string, or the ISO timestamp). */
export type Assignments<V> = Readonly<Record<string, V>>;

interface ScaleCommon {
  /** Legend title; default the field's title. */
  readonly title?: string | undefined;
  /** Format of legend labels; default the field's format, then the type's. */
  readonly format?: Formatter | undefined;
}

export interface CategoricalColorScale extends ScaleCommon {
  readonly channel: 'color';
  readonly type: 'categorical';
  readonly use: FieldUse;
  /** Member order; default: first appearance in the data. Listed members absent from the data are kept. */
  readonly members?: readonly Member[] | undefined;
  /**
   * Colors by member key ({@link memberKey}). A member with no key of its own takes the color of the one
   * stored key that differs from it only by case (both lower-cased by Unicode's default mapping, without
   * a locale), unless another stored key also does or another member has that key exactly. One captured
   * worksheet shows Tableau drawing the stored color there; this is not Tableau's collation.
   */
  readonly assign?: Assignments<string> | undefined;
  /** Colors for unassigned members, in member order (cycled). Default {@link TABLEAU_10}. */
  readonly palette?: readonly string[] | undefined;
}

export interface SequentialColorScale extends ScaleCommon {
  readonly channel: 'color';
  readonly type: 'sequential';
  readonly use: FieldUse;
  /** Two or more colors spread evenly over the domain. Default {@link DEFAULT_SEQUENTIAL}. */
  readonly colors?: readonly string[] | undefined;
  /** Color of a mark whose value is null: the mark is drawn, as in Tableau. Default {@link DEFAULT_NULL_COLOR}. */
  readonly nullColor?: string | undefined;
  /** Fixed ends; default the data's minimum and maximum. */
  readonly min?: number | undefined;
  readonly max?: number | undefined;
  /** Uniform bins over the range, each one color; default a smooth ramp. See {@link resolveScale}. */
  readonly steps?: number | undefined;
}

export interface DivergingColorScale extends ScaleCommon {
  readonly channel: 'color';
  readonly type: 'diverging';
  readonly use: FieldUse;
  /** An odd number (three or more) of colors; the middle one sits at `center`. Default {@link DEFAULT_DIVERGING}. */
  readonly colors?: readonly string[] | undefined;
  /** Color of a mark whose value is null: the mark is drawn, as in Tableau. Default {@link DEFAULT_NULL_COLOR}. */
  readonly nullColor?: string | undefined;
  /** Default 0 when the range reaches both sides of 0, else the middle of the range (Tableau's default). */
  readonly center?: number | undefined;
  /** Fixed ends; default the data's minimum and maximum. */
  readonly min?: number | undefined;
  readonly max?: number | undefined;
  /**
   * Tableau's "Use Full Color Range": each side of the center spans its own distance to the end. Default false: both
   * sides span the larger distance, so a shade means the same distance from the center on either side.
   */
  readonly fullRange?: boolean | undefined;
  /** Uniform bins over the range, each one color; default a smooth ramp. See {@link resolveScale}. */
  readonly steps?: number | undefined;
}

export type ColorScale = CategoricalColorScale | SequentialColorScale | DivergingColorScale;

export interface ContinuousSizeScale extends ScaleCommon {
  readonly channel: 'size';
  readonly type: 'continuous';
  readonly use: FieldUse;
  /**
   * Smallest and largest size: area in px² for circles, squares and shapes; thickness in px for bars and lines;
   * font size for text. A mark whose value is null is drawn at the smallest size.
   */
  readonly range: readonly [number, number];
  readonly min?: number | undefined;
  readonly max?: number | undefined;
  /** The domain includes zero. Default true. */
  readonly zero?: boolean | undefined;
}

export interface DiscreteSizeScale extends ScaleCommon {
  readonly channel: 'size';
  readonly type: 'discrete';
  readonly use: FieldUse;
  readonly members?: readonly Member[] | undefined;
  /** Sizes in member order; members beyond the list take the last size. */
  readonly sizes: readonly number[];
}

export type SizeScale = ContinuousSizeScale | DiscreteSizeScale;

export interface ShapeScale extends ScaleCommon {
  readonly channel: 'shape';
  readonly type: 'categorical';
  readonly use: FieldUse;
  readonly members?: readonly Member[] | undefined;
  /** Vega symbol names (`circle`, `square`, `cross`, `diamond`, `triangle-up` …) or SVG path data in a unit square centred on 0. */
  readonly assign?: Assignments<string> | undefined;
  /** Shapes for unassigned members, in member order (cycled). Default {@link DEFAULT_SHAPES}. */
  readonly palette?: readonly string[] | undefined;
}

export type AnyScale = ColorScale | SizeScale | ShapeScale;

type Opts<S> = Omit<S, 'channel' | 'type' | 'use'>;

export const colorScale = {
  categorical(use: FieldUse, options: Opts<CategoricalColorScale> = {}): CategoricalColorScale {
    requireKind(use, 'discrete', 'categorical color');
    return Object.freeze({ channel: 'color', type: 'categorical', use, ...options });
  },
  sequential(use: FieldUse, options: Opts<SequentialColorScale> = {}): SequentialColorScale {
    requireKind(use, 'continuous', 'sequential color');
    if (options.colors && options.colors.length < 2) throw new Error('a sequential ramp needs at least two colors');
    requireRamp(options.colors, options.steps);
    return Object.freeze({ channel: 'color', type: 'sequential', use, ...options });
  },
  diverging(use: FieldUse, options: Opts<DivergingColorScale> = {}): DivergingColorScale {
    requireKind(use, 'continuous', 'diverging color');
    if (options.colors && (options.colors.length < 3 || options.colors.length % 2 === 0)) {
      throw new Error('a diverging ramp needs an odd number (three or more) of colors');
    }
    requireRamp(options.colors, options.steps);
    return Object.freeze({ channel: 'color', type: 'diverging', use, ...options });
  },
} as const;

export const sizeScale = {
  continuous(use: FieldUse, options: Opts<ContinuousSizeScale>): ContinuousSizeScale {
    requireKind(use, 'continuous', 'continuous size');
    return Object.freeze({ channel: 'size', type: 'continuous', use, ...options });
  },
  discrete(use: FieldUse, options: Opts<DiscreteSizeScale>): DiscreteSizeScale {
    requireKind(use, 'discrete', 'discrete size');
    if (options.sizes.length === 0) throw new Error('a discrete size scale needs at least one size');
    return Object.freeze({ channel: 'size', type: 'discrete', use, ...options });
  },
} as const;

export const shapeScale = {
  categorical(use: FieldUse, options: Opts<ShapeScale> = {}): ShapeScale {
    requireKind(use, 'discrete', 'shape');
    return Object.freeze({ channel: 'shape', type: 'categorical', use, ...options });
  },
} as const;

function requireRamp(colors: readonly string[] | undefined, steps: number | undefined): void {
  for (const color of colors ?? []) rgb(color);
  if (steps !== undefined && !(Number.isInteger(steps) && steps >= 2)) throw new Error(`a stepped ramp needs two or more steps; got ${steps}`);
}

function requireKind(use: FieldUse, kind: 'discrete' | 'continuous', what: string): void {
  if (use.kind !== kind) throw new Error(`a ${what} scale takes a ${kind} field; got ${use.field.name} as ${use.kind}`);
}

/** The key members are matched by: ISO timestamp for dates, the string form otherwise. */
export function memberKey(value: unknown): string {
  if (value instanceof Date) return value.toISOString();
  if (value === null || value === undefined) return '';
  if (typeof value === 'string') return value;
  return typeof value === 'number' || typeof value === 'boolean' || typeof value === 'bigint' ? String(value) : (JSON.stringify(value) ?? '');
}

/** The member of a \combine\d field in a row: its fields' member keys, joined by a newline. */
export function combinationKey(fields: readonly Field[], row: Readonly<Record<string, unknown>>): string {
  return fields.map((f) => memberKey(row[f.name])).join('\n');
}

/** A key folded for the fallback of {@link CategoricalColorScale.assign}: Unicode's default lower-case mapping, no locale. */
function caseFold(key: string): string {
  return key.toLowerCase();
}

/** The stored keys of `assign` by their folded form, leaving out those a member has exactly; a folded form two keys share maps to `null`. */
function caselessKeys(assign: Assignments<string> | undefined, members: readonly Member[]): Map<string, string | null> | undefined {
  if (assign === undefined) return undefined;
  const exact = new Set(members.map(memberKey));
  const keys = new Map<string, string | null>();
  for (const key of Object.keys(assign)) {
    const folded = caseFold(key);
    keys.set(folded, keys.has(folded) || exact.has(key) ? null : key);
  }
  return keys;
}

/** What `assign` gives the one stored key that differs from `key` only by case, if exactly one does. */
function caselessAssigned(assign: Assignments<string> | undefined, keys: Map<string, string | null> | undefined, key: string): string | undefined {
  const stored = keys?.get(caseFold(key));
  return stored === undefined || stored === null ? undefined : assign?.[stored];
}

/** Members of a field in first-appearance order. */
export function membersInData(rows: readonly Row[], name: string): Member[] {
  const seen = new Set<string>();
  const out: Member[] = [];
  for (const row of rows) {
    const v = row[name] as Member | undefined;
    if (v === undefined) continue;
    const k = memberKey(v);
    if (seen.has(k)) continue;
    seen.add(k);
    out.push(v);
  }
  return out;
}

/**
 * The rows that draw a mark: those where at least one of `measures` has a value. A row whose measures are
 * all null draws nothing in Tableau, so its members appear in no legend, series or path. No measures: all rows.
 */
export function drawnRows<R extends Row>(rows: readonly R[], measures: readonly string[]): readonly R[] {
  if (measures.length === 0) return rows;
  return rows.filter((r) => measures.some((m) => r[m] !== null && r[m] !== undefined));
}

/** `members` (if given) followed by any data members not in it, in data order. */
export function orderedMembers(rows: readonly Row[], name: string, members: readonly Member[] | undefined): Member[] {
  const data = membersInData(rows, name);
  if (!members) return data;
  const listed = new Set(members.map(memberKey));
  return [...members, ...data.filter((m) => !listed.has(memberKey(m)))];
}

/** A member as Vega compares it in a scale domain: Dates become their time value. */
export function domainValue(value: Member): string | number | boolean | null {
  return value instanceof Date ? value.getTime() : value;
}

export interface LegendEntry {
  readonly value: Member;
  readonly label: string;
  readonly color?: string;
  readonly size?: number;
  readonly shape?: string;
}

export interface ResolvedDiscreteScale {
  readonly kind: 'discrete';
  readonly channel: 'color' | 'size' | 'shape';
  readonly field: string;
  readonly title: string;
  readonly entries: readonly LegendEntry[];
  readonly vegaLite: { readonly type: 'ordinal'; readonly domain: (string | number | boolean | null)[]; readonly range: (string | number)[] };
}

export interface RampStop {
  readonly value: number;
  readonly color: string;
}

export interface ResolvedContinuousScale {
  readonly kind: 'continuous';
  readonly channel: 'color' | 'size';
  readonly field: string;
  readonly title: string;
  readonly min: number;
  readonly max: number;
  readonly minLabel: string;
  readonly maxLabel: string;
  /** Color stops at their values, ascending (color scales only). */
  readonly stops: readonly RampStop[];
  /** Size range (size scales only). */
  readonly range: readonly [number, number] | null;
  readonly vegaLite: Readonly<Record<string, unknown>>;
}

export type ResolvedScale = ResolvedDiscreteScale | ResolvedContinuousScale;

/** The unpivoted Measure Values group, when `f` is its Measure Names field. */
export function unpivotedMeasureNames(f: Field): MeasureValues | undefined {
  const mv = f.measureValues;
  return mv?.unpivoted && f.name === mv.names.name ? mv : undefined;
}

/**
 * The rows as a chart folds them, when the field is Measure Names or Values of an unpivoted result
 * and the rows are the query's own (as a legend reads them).
 */
function folded(f: Field, input: readonly Row[]): readonly Row[] {
  const mv = f.measureValues;
  const columns = mv?.unpivoted;
  if (mv === undefined || columns === undefined || input.every((r) => f.name in r)) return input;
  const titles = new Map(mv.measures.map((m) => [m.name, m.title]));
  return input.map((r) => {
    const key = r[columns.names.name];
    const title = typeof key === 'string' ? (titles.get(key) ?? null) : null;
    const value = title === null || columns.values === undefined ? null : (r[columns.values.name] ?? null);
    return { ...r, [mv.names.name]: title, [mv.values.name]: value };
  });
}

/** Resolves a scale against rows: member order, assignments, numeric domain. Deterministic. */
export function resolveScale(scale: AnyScale, input: readonly Row[]): ResolvedScale {
  return resolveScaleWithKeptMeasureNames(scale, input, undefined);
}

/** Resolves the scale, then masks an explicit Measure Names scale to its control's kept titles. */
export function resolveScaleWithKeptMeasureNames(scale: AnyScale, input: readonly Row[], kept: ReadonlySet<string> | undefined): ResolvedScale {
  const f = scale.use.field;
  const parts = f.combination;
  const rows = parts ? input.map((r) => (f.name in r ? r : { ...r, [f.name]: combinationKey(parts, r) })) : folded(f, input);
  const fmt = scale.format ?? f.format ?? defaultFormat(f.type);
  const title = scale.title ?? f.title;
  if (scale.channel === 'shape' || scale.type === 'categorical' || scale.type === 'discrete') {
    const members = orderedMembers(rows, f.name, scale.members);
    const entries: LegendEntry[] = [];
    const range: (string | number)[] = [];
    let unassigned = 0;
    const assign = scale.channel === 'size' ? undefined : scale.assign;
    const caseless = scale.channel === 'color' ? caselessKeys(assign, members) : undefined;
    members.forEach((m, i) => {
      const label = fmt.format(m);
      if (scale.channel === 'size') {
        const size = scale.type === 'discrete' ? (scale.sizes[Math.min(i, scale.sizes.length - 1)] ?? 0) : 0;
        entries.push({ value: m, label, size });
        range.push(size);
        return;
      }
      const palette = (scale.channel === 'color' ? (scale).palette : scale.palette) ?? (scale.channel === 'color' ? TABLEAU_10 : DEFAULT_SHAPES);
      const key = memberKey(m);
      const assigned = assign?.[key] ?? caselessAssigned(assign, caseless, key);
      const value = assigned ?? palette[unassigned++ % palette.length] ?? '';
      entries.push(scale.channel === 'color' ? { value: m, label, color: value } : { value: m, label, shape: value });
      range.push(value);
    });
    const resolved: ResolvedDiscreteScale = {
      kind: 'discrete', channel: scale.channel, field: f.name, title, entries,
      vegaLite: { type: 'ordinal', domain: members.map(domainValue), range },
    };
    if (kept === undefined || scale.members === undefined || unpivotedMeasureNames(f) === undefined) return resolved;
    const mask = members.map((m) => typeof m === 'string' && kept.has(m));
    const keep = (_: unknown, i: number): boolean => mask[i] === true;
    return { ...resolved, entries: entries.filter(keep), vegaLite: { type: 'ordinal', domain: resolved.vegaLite.domain.filter(keep), range: range.filter(keep) } };
  }
  const values = rows.map((r) => r[f.name]).filter((v): v is number => typeof v === 'number' && Number.isFinite(v));
  let dataMin = values[0] ?? 0;
  let dataMax = dataMin;
  for (const value of values) {
    dataMin = Math.min(dataMin, value);
    dataMax = Math.max(dataMax, value);
  }
  const zero = scale.channel === 'size' && (scale.zero ?? true);
  const min = scale.min ?? (zero ? Math.min(0, dataMin) : dataMin);
  const max = scale.max ?? (zero ? Math.max(0, dataMax) : dataMax);
  // A colour ramp's end labels with no format of their own take the automatic format of the
  // field's values in the view, as Tableau writes them (`33.5` and `322.3` over a range of 289).
  const automatic =
    scale.channel === 'color' && scale.format === undefined && f.format === undefined && f.type === 'number' && (f.role === 'measure' || f.real === true)
      ? automaticNumberFormat(values, f.real === true)
      : undefined;
  const ends = automatic ?? fmt;
  const base = { kind: 'continuous' as const, field: f.name, title, min, max, minLabel: ends.format(min), maxLabel: ends.format(max) };
  if (scale.channel === 'size') {
    return { ...base, channel: 'size', stops: [], range: scale.range, vegaLite: { type: 'linear', domain: [min, max], range: [...scale.range], zero: false, clamp: true } };
  }
  const ramp = rampStops(scale, min, max);
  if (scale.steps === undefined) {
    return {
      ...base,
      channel: 'color',
      stops: clipStops(ramp, min, max),
      range: null,
      vegaLite: { type: 'linear', domain: ramp.map((s) => s.value), range: ramp.map((s) => s.color), interpolate: 'rgb', zero: false, clamp: true },
    };
  }
  const steps = scale.steps;
  const lo = ramp[0]?.value ?? min;
  const hi = ramp[ramp.length - 1]?.value ?? max;
  const colors = Array.from({ length: steps }, (_, k) => colorAt(ramp, stepValue(ramp, scale.type === 'diverging', k, steps)));
  const stops: RampStop[] = [];
  colors.forEach((color, k) => {
    const from = Math.max(min, lo + ((hi - lo) * k) / steps);
    const to = Math.min(max, lo + ((hi - lo) * (k + 1)) / steps);
    if (to >= from) stops.push({ value: from, color }, { value: to, color });
  });
  return { ...base, channel: 'color', stops, range: null, vegaLite: { type: 'quantize', domain: [lo, hi], range: colors, zero: false } };
}

/**
 * The stops of a smooth ramp over its whole range. A sequential ramp spreads its colors evenly from min to max. A
 * diverging ramp puts its middle color at the center and spreads each half evenly over its side: as far as the end on
 * that side with `fullRange`, otherwise both sides as far as the farther end (Tableau's default), so the ramp may
 * extend past the data on one side.
 */
function rampStops(scale: SequentialColorScale | DivergingColorScale, min: number, max: number): RampStop[] {
  if (scale.type === 'sequential') {
    const colors = scale.colors ?? DEFAULT_SEQUENTIAL;
    return colors.map((color, i) => ({ value: min + ((max - min) * i) / (colors.length - 1), color }));
  }
  const colors = scale.colors ?? DEFAULT_DIVERGING;
  const center = scale.center ?? (min <= 0 && max >= 0 ? 0 : (min + max) / 2);
  const span = Math.max(center - min, max - center);
  const [below, above] = scale.fullRange ? [center - min, max - center] : [span, span];
  const half = (colors.length - 1) / 2;
  return colors.map((color, i) => ({ value: i <= half ? center - (below * (half - i)) / half : center + (above * (i - half)) / half, color }));
}

/**
 * The value whose color step `k` of `n` takes. A sequential ramp's steps are evenly spaced from end to end. A
 * diverging ramp's are spaced on each side of its center: each side has `n / 2` steps, the outermost at the end of
 * the ramp, and an odd `n` has its middle step at the center (Tableau's rendered views: four steps take the ramp at
 * 0, 1/4, 3/4 and 1).
 */
function stepValue(ramp: readonly RampStop[], diverging: boolean, k: number, n: number): number {
  const side = Math.floor(n / 2);
  let position = k / (n - 1);
  if (diverging) position = k < side ? 0.5 - (0.5 * (side - k)) / side : k >= n - side ? 0.5 + (0.5 * (k - (n - side) + 1)) / side : 0.5;
  // The ramp's stops are evenly spaced in color, so a position along it is an index between them.
  const last = ramp.length - 1;
  const at = position * last;
  const i = Math.max(0, Math.min(Math.floor(at), last - 1));
  const a = ramp[i]?.value ?? 0;
  const b = ramp[Math.min(i + 1, last)]?.value ?? a;
  return a + (b - a) * (at - i);
}

/** The stops a legend shows from min to max: the ramp's colors at both ends and its stops between. */
function clipStops(ramp: readonly RampStop[], min: number, max: number): RampStop[] {
  const inside = ramp.filter((s) => s.value > min && s.value < max);
  return [{ value: min, color: colorAt(ramp, min) }, ...inside, { value: max, color: colorAt(ramp, max) }];
}

/** The color of a ramp at a value, interpolated in RGB between its stops as Vega does; clamped at the ends. */
export function colorAt(ramp: readonly RampStop[], value: number): string {
  const first = ramp[0];
  if (first === undefined) return DEFAULT_NULL_COLOR;
  if (value <= first.value) return first.color;
  for (let i = 1; i < ramp.length; i++) {
    const a = ramp[i - 1] as RampStop;
    const b = ramp[i] as RampStop;
    if (value === b.value) return b.color;
    if (value > b.value) continue;
    const t = b.value === a.value ? 1 : (value - a.value) / (b.value - a.value);
    const [ca, cb] = [rgb(a.color), rgb(b.color)];
    return `#${ca.map((c, j) => Math.round(c + ((cb[j] as number) - c) * t).toString(16).padStart(2, '0')).join('')}`;
  }
  return (ramp[ramp.length - 1] as RampStop).color;
}

function rgb(color: string): [number, number, number] {
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(color)?.[1];
  if (hex === undefined) throw new Error(`a ramp's colors are hex (#rgb or #rrggbb); got ${color}`);
  const full = hex.length === 3 ? [...hex].map((c) => c + c).join('') : hex;
  return [0, 2, 4].map((i) => parseInt(full.slice(i, i + 2), 16)) as [number, number, number];
}
