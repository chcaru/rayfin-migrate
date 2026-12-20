/**
 * Text templates for mark labels and tooltips, as Tableau's "Edit Label" / "Edit Tooltip" text: literal
 * text interleaved with field values, each value formatted.
 *
 *   label={text`${fields.revenue} (${withFormat(fields.share, formats.percent)})`}
 *
 * A line break in the literal text is a line break in the label or tooltip.
 *
 * A template may style its text, as Tableau's editor does: a {@link textStyle} inside the template
 * sets the style of everything after it, up to the next one ({@link baseStyle} returns to the
 * base). Tooltips and mark labels draw these styles.
 *
 *   const bold = textStyle({ bold: true });
 *   tooltipText={text`Sales: ${bold}${fields.sales}${baseStyle} in total`}
 */

import { isFieldUse, memberFormat, type Field, type FieldKind, type FieldUse } from '../fields.js';
import { defaultFormat, type Formatter } from '../format.js';
import type { ProbeTextRun } from '../probe.js';
import type { Row } from '../render.js';
import type { RunStyle } from '../text.js';
import { TOTAL_MEMBER, TOTAL_TEXT } from './totals.js';

/** The style of a piece of template text; unset properties take the base style. */
export interface TextStyle extends RunStyle {
  /** Alignment of the line; a line takes that of its first piece that sets one. */
  readonly align?: 'left' | 'center' | 'right' | undefined;
}

/** A style change inside a template; see {@link textStyle}. */
export interface StyleMark {
  readonly kind: 'style';
  readonly style: TextStyle;
}

/** A style for the template text after it, up to the next style. */
export function textStyle(style: TextStyle): StyleMark {
  return Object.freeze({ kind: 'style', style: Object.freeze({ ...style }) });
}

/** Returns the template text after it to the base style. */
export const baseStyle: StyleMark = textStyle({});

/** A field value in a template, with an optional format overriding the field's own. */
export interface TemplateValue {
  readonly field: Field;
  /** The pill kind when the value was given as a FieldUse; reported by the probe. */
  readonly kind?: FieldKind | undefined;
  readonly format?: Formatter | undefined;
  /** Set by a {@link textStyle} before the value. */
  readonly style?: TextStyle | undefined;
}

/** Literal text under a {@link textStyle}; unstyled text is a plain string. */
export interface TemplateText {
  readonly text: string;
  readonly style: TextStyle;
}

export type TemplatePart = string | TemplateText | TemplateValue;

export interface Template {
  readonly kind: 'template';
  /** Literal text and values, in order. */
  readonly parts: readonly TemplatePart[];
}

/** A template's argument: a field's value, a style, or text the app computes (a parameter's label). */
type TemplateArg = Field | FieldUse | TemplateValue | StyleMark | string;

/** Tagged template: `` text`Sales: ${fields.sales}` ``; a string argument is literal text. */
export function text(strings: TemplateStringsArray, ...values: TemplateArg[]): Template {
  const parts: TemplatePart[] = [];
  let style: TextStyle | undefined;
  strings.forEach((s, i) => {
    if (s !== '') parts.push(style ? { text: s, style } : s);
    const v = values[i];
    if (v === undefined) return;
    if (typeof v === 'string') {
      if (v !== '') parts.push(style ? { text: v, style } : v);
    } else if (isStyleMark(v)) style = Object.keys(v.style).length > 0 ? v.style : undefined;
    else {
      const value = toValue(v);
      parts.push(style ? { ...value, style } : value);
    }
  });
  return Object.freeze({ kind: 'template', parts: Object.freeze(parts) });
}

function isStyleMark(v: Exclude<TemplateArg, string>): v is StyleMark {
  return 'kind' in v && v.kind === 'style';
}

/** Whether a template part is a field value (else text). */
export function isTemplateValue(p: TemplatePart): p is TemplateValue {
  return typeof p !== 'string' && 'field' in p;
}

function partStyle(p: TemplatePart): TextStyle | undefined {
  return typeof p === 'string' ? undefined : p.style;
}

/** A field value with an explicit format, for use inside {@link text}. */
export function withFormat(f: Field | FieldUse, format: Formatter): TemplateValue {
  return Object.freeze(isFieldUse(f) ? { field: f.field, kind: f.kind, format } : { field: f, format });
}

function toValue(v: Exclude<TemplateArg, StyleMark | string>): TemplateValue {
  if (isFieldUse(v)) return { field: v.field, kind: v.kind };
  if ('name' in v && 'type' in v) return { field: v };
  return v;
}

export function isTemplate(value: unknown): value is Template {
  return typeof value === 'object' && value !== null && (value as { kind?: unknown }).kind === 'template';
}

/** A template of several fields, one per line (Tableau's default for several fields on Label or Tooltip). */
export function linesOf(uses: readonly FieldUse[]): Template {
  const parts: TemplatePart[] = [];
  uses.forEach((u, i) => {
    if (i > 0) parts.push('\n');
    parts.push({ field: u.field, kind: u.kind });
  });
  return { kind: 'template', parts };
}

/** The style of a field's label in Tableau's default tooltip (its rendered views): grey, regular. */
export const TOOLTIP_LABEL_STYLE: TextStyle = Object.freeze({ color: '#757575' });

/** The style of a field's value in Tableau's default tooltip: bold. */
export const TOOLTIP_VALUE_STYLE: TextStyle = Object.freeze({ bold: true });

/** A tooltip template: one `Title: value` line per field, as Tableau's default tooltip draws it. */
export function tooltipLinesOf(uses: readonly FieldUse[]): Template {
  return defaultTooltip(...uses);
}

/**
 * Tableau's default tooltip over the given fields: one `Title:` tab `value` line each, in order, the
 * title grey and the value bold; the tab sets the values in a column.
 *
 *   tooltipText={defaultTooltip(fields.region, fields.sales)}
 */
export function defaultTooltip(...values: readonly (Field | FieldUse)[]): Template {
  const parts: TemplatePart[] = [];
  values.forEach((v, i) => {
    const value = toValue(v);
    parts.push({ text: `${i > 0 ? '\n' : ''}${value.field.title}:\t`, style: TOOLTIP_LABEL_STYLE });
    parts.push({ ...value, style: TOOLTIP_VALUE_STYLE });
  });
  return Object.freeze({ kind: 'template', parts: Object.freeze(parts) });
}

function partText(p: TemplatePart, row: Row): string {
  if (typeof p === 'string') return p;
  if (!isTemplateValue(p)) return p.text;
  if (row[p.field.name] === TOTAL_MEMBER) return TOTAL_TEXT;
  const mv = p.field.measureValues;
  const member = mv && p.field.name === mv.values.name ? memberFormat(mv, row) : undefined;
  return (p.format ?? member ?? p.field.format ?? defaultFormat(p.field.type)).format(row[p.field.name]);
}

/** Fills a template from one row. A Measure Values value without a format takes its member's. */
export function renderTemplate(t: Template, row: Row): string {
  return t.parts.map((p) => partText(p, row)).join('');
}

/**
 * A field's value across the view, as a worksheet's title shows a field: its one value,
 * formatted; `*` when the rows hold several (Tableau's ATTR); empty when there are none.
 *
 *   title={[{ runs: [{ text: viewValue(state.rows, customerName) }, { text: "'s sales" }] }]}
 */
export function viewValue(rows: readonly Row[], field: Field): string {
  const format = field.format ?? defaultFormat(field.type);
  const shown = new Set(rows.map((row) => format.format(row[field.name])));
  if (shown.size > 1) return '*';
  return [...shown][0] ?? '';
}

/** A line of filled template text: its alignment and its runs. */
export interface TemplateLine {
  readonly align: 'left' | 'center' | 'right' | undefined;
  readonly runs: ProbeTextRun[];
}

/** Fills a template from one row as styled runs, one line per line break. */
export function renderLines(t: Template, row: Row): TemplateLine[] {
  const lines: { align: TemplateLine['align']; runs: ProbeTextRun[] }[] = [{ align: undefined, runs: [] }];
  for (const p of t.parts) {
    const style = partStyle(p);
    partText(p, row)
      .split('\n')
      .forEach((piece, k) => {
        if (k > 0) lines.push({ align: undefined, runs: [] });
        const line = lines[lines.length - 1]!;
        if (piece === '') return;
        line.align ??= style?.align;
        line.runs.push(styledRun(piece, style));
      });
  }
  return lines;
}

function styledRun(text: string, style: TextStyle | undefined): ProbeTextRun {
  return {
    text,
    bold: style?.bold ?? false,
    italic: style?.italic ?? false,
    underline: style?.underline ?? false,
    fontFamily: style?.fontFamily ?? null,
    fontSize: style?.fontSize ?? null,
    color: style?.color ?? null,
  };
}

/** The fields a template reads, in order, without repeats. */
export function templateFields(t: Template): Field[] {
  const out: Field[] = [];
  for (const p of t.parts) if (isTemplateValue(p) && !out.some((f) => f.name === p.field.name)) out.push(p.field);
  return out;
}
