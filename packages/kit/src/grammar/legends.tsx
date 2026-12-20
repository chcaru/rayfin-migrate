import { useEffect, useId, useRef, type CSSProperties, type KeyboardEvent, type MouseEvent, type ReactElement } from 'react';
import { fontStack, PT_TO_PX } from '../fonts.js';
import { useZoneId } from '../layout.js';
import { TEXT_DEFAULTS, TitleParagraphs, type Paragraph } from '../text.js';
import { defaultFormat } from '../format.js';
import { registerComponent, toProbeValue, type ProbeLegendContent } from '../probe.js';
import type { Row } from '../render.js';
import type { Selection } from './Chart.js';
import type { MarkType } from './types.js';
import { isFieldUse, type Field, type FieldUse } from '../fields.js';
import { sizeScaleFor } from './compile.js';
import {
  colorAt,
  drawnRows,
  memberKey,
  resolveScaleWithKeptMeasureNames,
  shapeScale,
  type ColorScale,
  type LegendEntry,
  type Member,
  type ResolvedContinuousScale,
  type ResolvedScale,
  type ShapeScale,
  type SizeScale,
} from './scales.js';

interface LegendCommon {
  /** Stable id; the probe reports the legend under it. */
  id: string;
  /** The rows of the chart (or charts) the legend serves; members not listed in the scale, and a continuous scale's automatic range, come from them. Default none: the scale's listed members only. */
  data?: readonly Row[] | undefined;
  /**
   * The Measure Names titles a control keeps: explicit Measure Names scales list only these,
   * keeping each member's colour, shape or size. Absent: no mask.
   */
  keptMeasureNames?: readonly string[] | undefined;
  /**
   * The measures of the layers the scale encodes. A row where all of them are null draws no mark, so its
   * members are not listed (as Tableau lists only the members of drawn marks). Default: every row of `data`.
   */
  measures?: readonly Field[] | undefined;
  /** Overrides the scale's title: text in the legend title's style, or styled paragraphs (Tableau's formatted title); `null` hides it. */
  title?: string | readonly Paragraph[] | null | undefined;
  /** Called with `[{ <field>: <member> }]` when an entry is clicked (Shift/Ctrl/Cmd: add or remove), `[]` to clear. */
  onSelect?: ((selection: Selection) => void) | undefined;
  /** Entries shown as selected (the others dimmed): tuples naming the legend's field. */
  selected?: Selection | undefined;
  className?: string | undefined;
}

export interface ColorLegendProps extends LegendCommon {
  scale: ColorScale;
  /**
   * The opacity of the marks a categorical scale colors. Each swatch is drawn opaque, in its color laid
   * over white at this opacity, as Tableau draws one. Default 1; a ramp is drawn solid whatever it is.
   */
  opacity?: number | undefined;
}

export interface SizeLegendProps extends LegendCommon {
  /** The chart's size scale, or the field it sizes marks by when it takes the mark's default scale. */
  scale: SizeScale | FieldUse;
  /** The mark the sizes apply to: areas for circle, square and shape; thickness for bar, Gantt, line and area; font size for text; radius for pie. */
  mark: MarkType;
}

export interface ShapeLegendProps extends LegendCommon {
  /** The chart's shape scale, or the field it shapes marks by when it takes the default shapes. */
  scale: ShapeScale | FieldUse;
}

/** Unit-square SVG paths (centred on 0) of Vega's symbol names, as the shape legend draws them. */
export const SYMBOL_PATHS: Readonly<Record<string, string>> = {
  circle: 'M0.5,0A0.5,0.5,0,1,1,-0.5,0A0.5,0.5,0,1,1,0.5,0Z',
  square: 'M-0.5,-0.5H0.5V0.5H-0.5Z',
  cross: 'M-0.5,-0.2H-0.2V-0.5H0.2V-0.2H0.5V0.2H0.2V0.5H-0.2V0.2H-0.5Z',
  diamond: 'M-0.5,0L0,-0.5L0.5,0L0,0.5Z',
  'triangle-up': 'M-0.5,0.433L0,-0.433L0.5,0.433Z',
  triangle: 'M-0.5,0.433L0,-0.433L0.5,0.433Z',
  'triangle-down': 'M-0.5,-0.433L0,0.433L0.5,-0.433Z',
  'triangle-right': 'M-0.433,-0.5L0.433,0L-0.433,0.5Z',
  'triangle-left': 'M0.433,-0.5L-0.433,0L0.433,0.5Z',
  stroke: 'M-0.5,0H0.5',
  wedge: 'M-0.25,0.433L0,-0.433L0.25,0.433Z',
  arrow: 'M-0.1,0.5V-0.1H-0.25L0,-0.5L0.25,-0.1H0.1V0.5Z',
};

/** The SVG path of a shape value: a Vega symbol name or path data. Unknown names draw a circle. */
export function symbolPath(shape: string): string {
  return SYMBOL_PATHS[shape] ?? (/^[Mm]/.test(shape.trim()) ? shape : (SYMBOL_PATHS['circle'] ?? ''));
}

/** A color legend: entries for a categorical scale, a ramp for a sequential or diverging one. */
export function ColorLegend(props: ColorLegendProps): ReactElement {
  return <Legend {...props} kind="color-legend" />;
}

/** A size legend: one entry per member of a discrete scale; the range of a continuous one, as Tableau samples it. */
export function SizeLegend(props: SizeLegendProps): ReactElement {
  return <Legend {...props} kind="size-legend" />;
}

/** A shape legend: one entry per member, drawn as the chart's open shapes. */
export function ShapeLegend(props: ShapeLegendProps): ReactElement {
  return <Legend {...props} kind="shape-legend" />;
}

type LegendProps = LegendCommon & {
  kind: 'color-legend' | 'size-legend' | 'shape-legend';
  scale: ColorScale | SizeScale | ShapeScale | FieldUse;
  mark?: MarkType;
  opacity?: number | undefined;
};

/** The scale a legend given a field draws: the one its chart takes for the field. */
function scaleOf(props: LegendProps, rows: readonly Row[]): ColorScale | SizeScale | ShapeScale {
  const { scale } = props;
  if (!isFieldUse(scale)) return scale;
  if (props.kind === 'shape-legend') return shapeScale.categorical(scale);
  if (props.kind === 'size-legend' && props.mark !== undefined) return sizeScaleFor(scale, props.mark, rows);
  throw new Error(`a ${props.kind} takes a scale, not the field ${scale.field.name}`);
}

/**
 * Entries a continuous size scale shows, as Tableau samples its range: the least and greatest drawn values and,
 * between them, the multiples of a round step about a third of the range, none within half a step of either end.
 */
function sizeSamples(r: ResolvedContinuousScale, scale: SizeScale, rows: readonly Row[]): LegendEntry[] {
  const values = rows.map((row) => row[r.field]).filter((v): v is number => typeof v === 'number' && Number.isFinite(v));
  if (values.length === 0) return [];
  const least = Math.min(...values);
  const greatest = Math.max(...values);
  const samples = [least];
  if (greatest > least) {
    const step = roundStep((greatest - least) / 3);
    for (let k = Math.ceil(least / step); k * step <= greatest; k++) {
      const value = Number((k * step).toPrecision(12));
      if (value - least >= step / 2 && greatest - value >= step / 2) samples.push(value);
    }
    samples.push(greatest);
  }
  const range = r.range ?? [0, 0];
  const fmt = scale.format ?? scale.use.field.format ?? defaultFormat(scale.use.field.type);
  const at = (value: number): number => (r.max === r.min ? 1 : Math.min(1, Math.max(0, (value - r.min) / (r.max - r.min))));
  return samples.map((value) => ({ value, label: fmt.format(value), size: range[0] + (range[1] - range[0]) * at(value) }));
}

/** 1, 2 or 5 times a power of ten, nearest `raw` (as chart axes round their tick steps). */
function roundStep(raw: number): number {
  const power = 10 ** Math.floor(Math.log10(raw));
  const error = raw / power;
  return power * (error >= Math.sqrt(50) ? 10 : error >= Math.sqrt(10) ? 5 : error >= Math.sqrt(2) ? 2 : 1);
}

const NO_ROWS: readonly Row[] = [];
const NO_MEASURES: readonly Field[] = [];

function Legend(props: LegendProps): ReactElement {
  const { id, kind, data = NO_ROWS, measures = NO_MEASURES, onSelect, selected, className } = props;
  const zone = useZoneId();
  const ref = useRef<HTMLDivElement>(null);
  const gradientId = `rfm-ramp-${useId().replace(/[^A-Za-z0-9_-]/g, '')}`;
  const scale = scaleOf(props, data);
  const drawn = drawnRows(data, measures.map((m) => m.name));
  const kept = props.keptMeasureNames === undefined ? undefined : new Set(props.keptMeasureNames);
  const resolved: ResolvedScale = resolveScaleWithKeptMeasureNames(scale, drawn, kept);
  const given = props.title;
  const styled = typeof given === 'object' && given !== null ? given : null;
  const title = typeof given === 'string' || given === null ? given : styled ? styled.map((p) => p.runs.map((r) => ('text' in r ? r.text : '')).join('')).join('\n') : resolved.title;
  const entries: readonly LegendEntry[] =
    resolved.kind === 'discrete' ? resolved.entries : kind === 'size-legend' ? sizeSamples(resolved, scale as SizeScale, drawn) : [];
  const ramp = resolved.kind === 'continuous' && kind === 'color-legend' ? resolved : null;
  const field = resolved.field;
  const selectable = resolved.kind === 'discrete';
  const selectedKeys = new Set(
    (selected ?? []).flatMap((t) => (field in t ? [memberKey(t[field])] : [])),
  );

  const contentRef = useRef<ProbeLegendContent>(null as unknown as ProbeLegendContent);
  contentRef.current = {
    field,
    title: title ?? '',
    type: resolved.kind,
    entries: entries.map((e) => ({ value: toProbeValue(e.value), label: e.label, color: e.color ?? null, size: e.size ?? null, shape: e.shape ?? null })),
    ramp: ramp ? { min: ramp.min, max: ramp.max, minLabel: ramp.minLabel, maxLabel: ramp.maxLabel, stops: ramp.stops.map((s) => ({ ...s })) } : null,
    selected: entries.filter((e) => selectedKeys.has(memberKey(e.value))).map((e) => toProbeValue(e.value)),
  };
  useEffect(() => registerComponent(kind, id, zone, () => ref.current, () => contentRef.current), [kind, id, zone]);

  const choose = (value: Member, additive: boolean): void => {
    if (!onSelect || !selectable) return;
    const key = memberKey(value);
    const tuple = { [field]: value };
    if (!additive) {
      onSelect(selectedKeys.size === 1 && selectedKeys.has(key) ? [] : [tuple]);
      return;
    }
    const kept = entries.filter((e) => selectedKeys.has(memberKey(e.value)) && memberKey(e.value) !== key).map((e) => ({ [field]: e.value }));
    onSelect(selectedKeys.has(key) ? kept : [...kept, tuple]);
  };

  return (
    <div ref={ref} className={className} data-rfm-legend={id} style={ROOT}>
      {title !== null && title !== '' ? (
        <div data-rfm-legend-title="" style={TITLE}>
          {styled ? <TitleParagraphs paragraphs={styled} base={TEXT_DEFAULTS.legendTitle} /> : title}
        </div>
      ) : null}
      {ramp ? (
        <div>
          <svg width={160} height={12} role="img" aria-label={`${title ?? field}: ${ramp.minLabel} to ${ramp.maxLabel}`}>
            <defs>
              <linearGradient id={gradientId} x1="0" x2="1" y1="0" y2="0">
                {ramp.stops.map((s, i) => (
                  <stop key={i} offset={ramp.max === ramp.min ? 0 : (s.value - ramp.min) / (ramp.max - ramp.min)} stopColor={s.color} />
                ))}
              </linearGradient>
            </defs>
            <rect width={160} height={12} fill={`url(#${gradientId})`} />
          </svg>
          <div style={RAMP_LABELS}>
            <span data-rfm-legend-ramp-label="">{ramp.minLabel}</span>
            <span data-rfm-legend-ramp-label="">{ramp.maxLabel}</span>
          </div>
        </div>
      ) : (
        <ul role={selectable ? 'listbox' : 'list'} aria-multiselectable={selectable ? true : undefined} aria-label={title ?? field} style={LIST}>
          {entries.map((e, i) => {
            const on = selectedKeys.has(memberKey(e.value));
            const dim = selectedKeys.size > 0 && !on;
            const onClick = (ev: MouseEvent): void => choose(e.value, ev.shiftKey || ev.ctrlKey || ev.metaKey);
            const onKey = (ev: KeyboardEvent): void => {
              if (ev.key !== 'Enter' && ev.key !== ' ') return;
              ev.preventDefault();
              choose(e.value, ev.shiftKey || ev.ctrlKey || ev.metaKey);
            };
            return (
              <li
                key={i}
                role={selectable ? 'option' : 'listitem'}
                aria-selected={selectable ? on : undefined}
                tabIndex={selectable && onSelect ? 0 : undefined}
                onClick={selectable ? onClick : undefined}
                onKeyDown={selectable ? onKey : undefined}
                style={{ ...ENTRY, opacity: dim ? 0.35 : 1, cursor: selectable && onSelect ? 'pointer' : 'default' }}
              >
                <Swatch kind={kind} entry={e} mark={props.mark} opacity={props.opacity ?? 1} maxSize={Math.max(...entries.map((x) => x.size ?? 0))} />
                <span data-rfm-legend-label="">{e.label}</span>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

function Swatch({
  kind,
  entry,
  mark,
  opacity,
  maxSize,
}: {
  kind: LegendProps['kind'];
  entry: LegendEntry;
  mark: MarkType | undefined;
  opacity: number;
  maxSize: number;
}): ReactElement {
  if (kind === 'color-legend') {
    return (
      <svg width={12} height={12} aria-hidden="true">
        <rect width={12} height={12} fill={overWhite(entry.color ?? '#000000', opacity)} />
      </svg>
    );
  }
  if (kind === 'shape-legend') {
    return (
      <svg width={14} height={14} viewBox="-0.7 -0.7 1.4 1.4" aria-hidden="true">
        <path d={symbolPath(entry.shape ?? 'circle')} fill="none" stroke="#555555" strokeWidth={1.5} vectorEffect="non-scaling-stroke" />
      </svg>
    );
  }
  const size = entry.size ?? 0;
  switch (mark) {
    case 'bar':
    case 'gantt':
    case 'line':
    case 'area': {
      const box = Math.max(4, Math.ceil(maxSize));
      return (
        <svg width={24} height={box} aria-hidden="true">
          <rect x={0} y={(box - size) / 2} width={24} height={Math.max(size, 0.5)} fill="#8c8c8c" />
        </svg>
      );
    }
    case 'text':
      return <span style={{ fontSize: size, lineHeight: 1, color: '#555555' }}>Aa</span>;
    case 'pie': {
      const box = Math.max(4, Math.ceil(2 * maxSize));
      return (
        <svg width={box} height={box} aria-hidden="true">
          <circle cx={box / 2} cy={box / 2} r={size} fill="#8c8c8c" />
        </svg>
      );
    }
    default: {
      // Areas in px², as Vega sizes symbols.
      const box = Math.max(4, Math.ceil(Math.sqrt(maxSize)));
      const side = Math.sqrt(Math.max(size, 0));
      return (
        <svg width={box} height={box} aria-hidden="true">
          {mark === 'square' ? (
            <rect x={(box - side) / 2} y={(box - side) / 2} width={side} height={side} fill="#8c8c8c" />
          ) : (
            <circle cx={box / 2} cy={box / 2} r={Math.sqrt(Math.max(size, 0) / Math.PI)} fill={mark === 'shape' ? 'none' : '#8c8c8c'} stroke={mark === 'shape' ? '#555555' : 'none'} />
          )}
        </svg>
      );
    }
  }
}

/** A hex color laid over white at `opacity`, as an opaque hex color; other colors, and opacity 1, as given. */
function overWhite(color: string, opacity: number): string {
  if (opacity >= 1 || !/^#([0-9a-f]{3}|[0-9a-f]{6})$/i.test(color)) return color;
  return colorAt([{ value: 0, color: '#ffffff' }, { value: 1, color }], Math.max(0, opacity));
}

const ROOT: CSSProperties = { font: `11px ${fontStack(null)}`, color: '#333333' };
// Tableau never wraps a legend's title: one too wide for the legend is cut at its edge.
const TITLE: CSSProperties = {
  fontFamily: fontStack(TEXT_DEFAULTS.legendTitle.fontFamily),
  fontSize: TEXT_DEFAULTS.legendTitle.fontSize * PT_TO_PX,
  color: TEXT_DEFAULTS.legendTitle.color,
  marginBottom: 4,
  whiteSpace: 'nowrap',
  overflow: 'hidden',
};
const LIST: CSSProperties = { listStyle: 'none', margin: 0, padding: 0 };
const ENTRY: CSSProperties = { display: 'flex', alignItems: 'center', gap: 6, padding: '1px 0' };
const RAMP_LABELS: CSSProperties = { display: 'flex', justifyContent: 'space-between', width: 160 };
