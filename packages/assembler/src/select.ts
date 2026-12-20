// Which library layer draws each sheet: a composite when its matcher fits, otherwise the chart
// grammar, otherwise a placeholder. Composites are tried most specific first.

import type { Blocker, ChartSpec, FieldUseSpec, MarkTextPart, MarkTextStyle, QueryModule, SheetModule } from './input.js';
import { plainText } from './text.js';
import { matchValueCard, type ValueCardMatch } from './valueCard.js';

/** The library layers a sheet can land on. */
export type LibraryLayer = 'composite' | 'grammar' | 'placeholder';

/** A KPI card: one or two measures shown as big numbers. */
export interface KpiMatch {
  readonly composite: 'KpiCard';
  readonly value: string;
  /** The format the label writes the value in, as Tableau writes formats, when not the field's own. */
  readonly valueFormat?: string;
  readonly secondary?: string;
  readonly secondaryFormat?: string;
}

/** A table whose rows scroll: the chart grammar's Chart showing only the rows in view. */
export interface ScrollingTableMatch {
  readonly composite: 'ScrollingTable';
}

export type SheetRendering =
  | { readonly layer: 'composite'; readonly kpi: KpiMatch; readonly chart: ChartSpec }
  | { readonly layer: 'composite'; readonly valueCard: ValueCardMatch; readonly chart: ChartSpec }
  | { readonly layer: 'composite'; readonly scrollingTable: ScrollingTableMatch; readonly chart: ChartSpec }
  | { readonly layer: 'grammar'; readonly chart: ChartSpec }
  | { readonly layer: 'placeholder'; readonly blockers: readonly Blocker[] };

/** Chooses how a sheet is drawn. */
export function render(sheet: SheetModule, query: QueryModule): SheetRendering {
  const blockers = sheet.blockers ?? [];
  if (sheet.chart === undefined || blockers.length > 0) {
    return { layer: 'placeholder', blockers: blockers.length > 0 ? blockers : [{ construct: 'sheet', detail: 'no chart' }] };
  }
  const kpi = matchKpi(sheet.chart, query);
  if (kpi !== undefined) return { layer: 'composite', kpi, chart: sheet.chart };
  const valueCard = matchValueCard(sheet.chart, query);
  if (valueCard !== undefined) return { layer: 'composite', valueCard, chart: sheet.chart };
  if (sheet.scrollsRows === true) return { layer: 'composite', scrollingTable: { composite: 'ScrollingTable' }, chart: sheet.chart };
  return { layer: 'grammar', chart: sheet.chart };
}

/** The composite drawing a sheet, if any, and whether it is a composite of the chart grammar (checked as its charts are). */
export function composite(rendering: SheetRendering): { readonly name: string; readonly grammar: boolean } | undefined {
  if (rendering.layer !== 'composite') return undefined;
  if ('kpi' in rendering) return { name: rendering.kpi.composite, grammar: false };
  if ('valueCard' in rendering) return { name: rendering.valueCard.composite, grammar: true };
  return { name: rendering.scrollingTable.composite, grammar: true };
}

/**
 * A text table without shelves whose only marks card labels one or two measures, and binds nothing
 * else that a KPI card would lose (a label or tooltip text, a tooltip, a styled title): Tableau's
 * "big number" sheet with its tooltips switched off.
 */
export function matchKpi(chart: ChartSpec, query: QueryModule): KpiMatch | undefined {
  if (chart.title !== undefined && plainText(chart.title) === undefined) return undefined;
  const [layer, ...rest] = chart.layers;
  if (layer === undefined || rest.length > 0 || layer.mark !== 'text') return undefined;
  if ((chart.rows ?? []).length > 0 || (chart.columns ?? []).length > 0) return undefined;
  if ((chart.axes ?? []).length > 0 || (chart.headers ?? []).length > 0) return undefined;
  if (layer.color !== undefined || layer.size !== undefined || layer.shape !== undefined) return undefined;
  if ((layer.detail ?? []).length > 0 || layer.path !== undefined || layer.angle !== undefined) return undefined;
  if (layer.labelsHidden === true) return undefined;
  const labels = layer.label ?? [];
  if (labels.length === 0 || labels.length > 2) return undefined;
  const formats = labelFormats(layer.labelText, labels);
  if (formats === undefined) return undefined;
  const isMeasure = (use: FieldUseSpec): boolean =>
    use.continuous && query.fields.some((f) => f.key === use.field && f.role === 'measure' && f.type === 'number');
  if (!labels.every(isMeasure)) return undefined;
  // The card draws no tooltip: Tableau shows one on a big number too, even one that repeats it.
  const tooltip = layer.tooltipText ?? layer.tooltip ?? [];
  if (tooltip.length > 0) return undefined;
  const [value, secondary] = labels;
  if (value === undefined) return undefined;
  const [valueFormat, secondaryFormat] = formats;
  return {
    composite: 'KpiCard',
    value: value.field,
    ...(valueFormat === undefined ? {} : { valueFormat }),
    ...(secondary === undefined ? {} : { secondary: secondary.field }),
    ...(secondaryFormat === undefined ? {} : { secondaryFormat }),
  };
}

/**
 * The format each label field is written in, when the label text is the default (the fields one
 * per line, unstyled), perhaps with a format of its own for a field; undefined for any other text.
 */
function labelFormats(text: readonly MarkTextPart[] | undefined, labels: readonly FieldUseSpec[]): (string | undefined)[] | undefined {
  if (text === undefined) return labels.map(() => undefined);
  const expected = labels.flatMap((l, k) => (k === 0 ? [l.field] : ['\n', l.field]));
  if (text.length !== expected.length) return undefined;
  const formats: (string | undefined)[] = [];
  for (const [k, part] of text.entries()) {
    if (part.style !== undefined) return undefined;
    if (k % 2 === 1) {
      if (part.kind !== 'text' || part.text !== '\n') return undefined;
      continue;
    }
    if (part.kind !== 'field' || part.field !== expected[k]) return undefined;
    formats.push(part.format);
  }
  return formats;
}

/** The label and value styles of Tableau's default tooltip, as the assembly input writes them. */
const DEFAULT_LABEL_STYLE: MarkTextStyle = { color: '#757575' };
const DEFAULT_VALUE_STYLE: MarkTextStyle = { bold: true };

/**
 * The fields of a tooltip text that is Tableau's default tooltip in the library's form (a grey
 * `Title:` and a tab, then a bold value per field, the title being the field's own), which the library's
 * `defaultTooltip` draws; otherwise `undefined`.
 */
export function defaultTooltipFields(parts: readonly MarkTextPart[], title: (fieldKey: string) => string): FieldUseSpec[] | undefined {
  if (parts.length === 0 || parts.length % 2 !== 0) return undefined;
  const fields: FieldUseSpec[] = [];
  for (let i = 0; i < parts.length; i += 2) {
    const label = parts[i];
    const value = parts[i + 1];
    if (label?.kind !== 'text' || value?.kind !== 'field') return undefined;
    if (label.text !== `${i > 0 ? '\n' : ''}${title(value.field)}:\t`) return undefined;
    if (!sameStyle(label.style, DEFAULT_LABEL_STYLE) || !sameStyle(value.style, DEFAULT_VALUE_STYLE)) return undefined;
    fields.push({ field: value.field, continuous: value.continuous });
  }
  return fields;
}

function sameStyle(a: MarkTextStyle | undefined, b: MarkTextStyle): boolean {
  return JSON.stringify(a ?? {}) === JSON.stringify(b);
}
