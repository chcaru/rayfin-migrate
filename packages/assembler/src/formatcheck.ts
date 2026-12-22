// Gate G2 (formats): the library's formatter, given a field's format as the app carries it,
// reproduces the string Tableau wrote for each cell of its summary data (the oracle capture).
//
// Tableau writes a cell of summary data in the default format of the field's column on its data
// source (`columnFormat`), not in the worksheet's format; a field without one is written in
// Tableau's automatic format, which the app does not claim to reproduce for raw values (it is not
// what the views show), so its cells are counted as not evaluable. A field whose worksheet format is
// its column's is checked through the app's own query module, as it is on disk, so that a format
// changed by hand is caught; a field the worksheet formats otherwise is checked through the
// library's `tableauFormat` (a date: `tableauDateFormat`) with the column's format. A field the app gives a format of its own
// without a format in the workbook (a date part: `December` for the month 12) is checked with that
// format, which stands for Tableau's automatic one; MY uses its automatic format even if the base
// column has an authored date format. Booleans are checked with the text format.
//
// The summary data never shows the worksheet's own format, so with Tableau's rendered view (the
// evidence) the values of the marks it hovered are checked too: each value's text there is what
// the view shows (a label's format, the automatic format), and the app's formatter for the field
// (its module's format; else, for a measure or a real number, the library's automatic format over
// the field's values in the worksheet's summary data; else the type's default) must write it. A
// value whose text is only its raw value (`816`, `30957.638600000013`) shows no format and is not
// evaluable, as is a field the summary data names twice or the app's query does not read.
//
// A value of Measure Values is checked by its member of Measure Names, which the hovered mark holds
// beside it (one entry of the report per member): in the format the sheet's tooltip or label gives
// Measure Values, else the assembled member's format (authored, inherited from the saved Measure
// Values cell format, or grouped integer), else the query module's format or the automatic format.
//
// A known false difference: a value hovered on a field that neither Tableau nor the app writes
// anywhere (a measure on a hidden axis, say, with no label and no tooltip line) is compared in the
// automatic format, because the app carries a worksheet's cell format only where a text writes the
// field. Tableau's hover shows it in the worksheet's cell format (`+12.3%` where the check expects
// `0.123`); if a text wrote it, that format would apply on both sides. Such a difference is
// reported, not suppressed: it names no text a viewer sees.

import { existsSync, readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { customDate, formatOf } from './formats.js';
import { isMonthYearPart } from './formats.js';
import type { AppInput, ChartSpec, MarkTextPart, MeasureValuesSpec, QueryField } from './input.js';

/** A cell of the capture's summary data. */
export interface CaptureCell {
  readonly value: unknown;
  readonly formatted: string;
}

export interface CaptureWorksheet {
  readonly name: string;
  readonly data?: {
    readonly status: string;
    readonly columns?: readonly { readonly fieldName: string; readonly fieldId: string; readonly dataType: string }[];
    readonly rows?: readonly (readonly (CaptureCell | null)[])[];
  };
}

interface Capture {
  readonly scenarios: readonly { readonly sheets: readonly { readonly worksheets?: readonly CaptureWorksheet[] }[] }[];
}

/** A cell whose string differs from Tableau's. */
export interface FormatDifference {
  readonly value: unknown;
  readonly expected: string;
  readonly got: string;
}

/** Where a field's formatter came from. */
export type FormatSource = 'module' | 'library' | 'automatic' | 'absent';

/** One field of one worksheet (`rfm_ir::gates::G2Field`). */
export interface FieldFormats {
  /** The capture's name of the field. */
  readonly field: string;
  readonly tableauId: string;
  /** The query field's key, when the app's query has the field. */
  readonly key?: string;
  /** The format Tableau wrote the cells in: the column's default format. */
  readonly format?: string;
  readonly source: FormatSource;
  /** The query module's file differs from what the assembler writes. */
  readonly changedByHand?: boolean;
  /** Non-null cells checked. */
  readonly cells: number;
  readonly agree: number;
  /** The first cells that differ. */
  readonly differences: readonly FormatDifference[];
  /** Why the field's cells are not checked. */
  readonly notEvaluable?: string;
  /** Why the field's cells could not be formatted (they count as checked and failed). */
  readonly failure?: string;
}

export interface WorksheetFormats {
  readonly worksheet: string;
  readonly query?: string;
  readonly fields: readonly FieldFormats[];
  /** Each field of the marks Tableau's rendered view hovered on the worksheet. */
  readonly marks?: readonly MarkFieldFormats[];
  /** Why the worksheet could not be checked at all. */
  readonly failure?: string;
}

/** A hovered value the app writes differently from Tableau's view. */
export interface MarkDifference {
  readonly value: unknown;
  readonly expected: string;
  readonly got: string;
  /** Tableau's text is in the tooltip it showed for the mark (else the view writes it elsewhere, on a label, or holds it undrawn). */
  readonly inTooltip?: true;
}

/** Where the app's formatter for a hovered field came from. */
export type MarkSource = 'module' | 'sheet' | 'automatic' | 'default';

/** One field of the marks Tableau's rendered view hovered on a worksheet (`rfm_ir::gates::G2MarkField`). */
export interface MarkFieldFormats {
  /** The field as the view and the summary data name it. */
  readonly field: string;
  /** For Measure Values, one entry per member: the member of Measure Names, as the view names it (`[ds].[sum:Sales:qk]`). */
  readonly member?: string;
  /** The query field's key, when the app's query reads the field. */
  readonly key?: string;
  readonly source?: MarkSource;
  /** Distinct values compared. */
  readonly values: number;
  readonly agree: number;
  /** The first values that differ. */
  readonly differences: readonly MarkDifference[];
  /** Distinct values not compared, and why. */
  readonly notEvaluableValues: number;
  readonly notEvaluable?: string;
}

export interface FormatsResult {
  /** Cells checked. */
  readonly cells: number;
  readonly agree: number;
  /** Cells of fields not checked (automatic formats, fields the app's query lacks). */
  readonly notEvaluable: number;
  /** Hovered values checked against the text of Tableau's view. */
  readonly markValues: number;
  readonly markAgree: number;
  /** Hovered values not checked. */
  readonly markNotEvaluable: number;
  /** Why no hovered value was read: no rendered view, or one without hovered marks. */
  readonly marksNotEvaluable?: string;
  readonly worksheets: readonly WorksheetFormats[];
}

const QUERIES = 'packages/frontend/src/queries';
const KIT = '@rayfin-migrate/kit';
const FIRST_DIFFERENCES = 5;

export interface Formatter {
  readonly id: string;
  format(value: unknown): string;
}

export interface Kit {
  defaultFormat(type: 'string' | 'number' | 'date'): Formatter;
  /** Absent from a library that predates it: the type's default stands in. */
  tableauFormat?: (pattern: string, options?: { readonly precision?: NonNullable<QueryField['tableauFormatPrecision']> }) => Formatter;
  tableauDateFormat?: (pattern: string) => Formatter;
  /** Absent from a library that predates it: a field it would format is not evaluable. */
  automaticNumberFormat?: (values: readonly number[], real?: boolean) => Formatter | undefined;
  /** Absent from a library that predates it: a percent quick table calculation takes its module's format. */
  automaticPercentFormat?: (values: readonly number[]) => Formatter | undefined;
  formats: { readonly text: Formatter } & Readonly<Record<string, Formatter | undefined>>;
}

export interface Definition {
  readonly name: string;
  readonly fields: Readonly<Record<string, { readonly type: string; readonly format: Formatter | undefined }>>;
}

/** A value of a hovered mark in Tableau's rendered view, with the text the view writes for it. */
export interface HoveredValue {
  readonly field: string;
  readonly value: unknown;
  readonly text: string;
  /** The text is in the tooltip Tableau showed for one of the marks that hold the value. */
  readonly shown: boolean;
  /** For a value of Measure Values: the member of Measure Names the mark holds (`[ds].[sum:Sales:qk]`). */
  readonly member?: string;
}

interface EvidenceMarkValue {
  readonly field?: unknown;
  readonly value?: { readonly value?: unknown; readonly formatted?: unknown } | null;
}

interface EvidenceTooltipLine {
  readonly runs?: readonly { readonly text?: unknown }[];
}

interface EvidenceTooltips {
  readonly worksheet?: unknown;
  readonly samples?: readonly ({ readonly lines?: readonly EvidenceTooltipLine[] } | null)[];
  readonly hovers?: readonly { readonly sample?: unknown; readonly mark?: { readonly values?: readonly EvidenceMarkValue[] } | null }[];
}

interface Evidence {
  readonly scenarios?: readonly { readonly sheets?: readonly { readonly tooltips?: unknown }[] }[];
}

/** The text of a tooltip Tableau showed, a line to a line. */
function tooltipText(sample: { readonly lines?: readonly EvidenceTooltipLine[] } | null | undefined): string | undefined {
  if (sample === null || sample === undefined || !Array.isArray(sample.lines)) return undefined;
  return sample.lines.map((line: EvidenceTooltipLine) => (line.runs ?? []).map((run) => (typeof run.text === 'string' ? run.text : '')).join('')).join('\n');
}

/**
 * Whether `text` is written in the tooltip as a whole: not inside a longer word or number (`2` is
 * not in `$2,024`, `2,024` is).
 */
export function writesText(tooltip: string, text: string): boolean {
  if (text.length === 0) return false;
  const word = /[\p{L}\p{N}]/u;
  const digit = /\p{N}/u;
  for (let at = tooltip.indexOf(text); at >= 0; at = tooltip.indexOf(text, at + 1)) {
    const before = tooltip[at - 1] ?? '';
    const after = tooltip[at + text.length] ?? '';
    const beforeNumber = (before === '.' || before === ',') && digit.test(tooltip[at - 2] ?? '');
    const afterNumber = (after === '.' || after === ',') && digit.test(tooltip[at + text.length + 1] ?? '');
    if (!word.test(before) && !word.test(after) && !beforeNumber && !afterNumber) return true;
  }
  return false;
}

/**
 * The distinct values of the marks the evidence's first scenario hovered, by worksheet; `undefined`
 * when it hovered none or records no values for its hovers (evidence from before it did). The text
 * Tableau's view records for a value is not always the text it draws (a sum written as its double's
 * digits beside a tooltip that writes it as currency, a date in another locale), so each value says
 * whether its text is in the tooltip Tableau showed for a mark that holds it.
 */
export function hoveredValues(evidence: Evidence): Map<string, HoveredValue[]> | undefined {
  const out = new Map<string, HoveredValue[]>();
  const seen = new Map<string, { list: HoveredValue[]; at: number }>();
  let hovers = 0;
  for (const sheet of evidence.scenarios?.[0]?.sheets ?? []) {
    const tooltips = sheet.tooltips as { readonly value?: unknown } | null | undefined;
    if (tooltips === null || typeof tooltips !== 'object' || !Array.isArray(tooltips.value)) continue;
    for (const zone of tooltips.value as readonly EvidenceTooltips[]) {
      if (typeof zone.worksheet !== 'string') continue;
      for (const hover of zone.hovers ?? []) {
        const values: readonly EvidenceMarkValue[] | undefined = hover.mark?.values;
        if (!Array.isArray(values)) continue;
        hovers += 1;
        const tooltip = typeof hover.sample === 'number' ? tooltipText(zone.samples?.[hover.sample]) : undefined;
        const names = (values as readonly EvidenceMarkValue[]).find((v) => v.field === 'Measure Names')?.value?.value;
        for (const v of values as readonly EvidenceMarkValue[]) {
          const text = v.value?.formatted;
          const value = v.value?.value;
          // A null has no text to compare.
          if (typeof v.field !== 'string' || typeof text !== 'string' || value === null || value === undefined) continue;
          const shown = tooltip !== undefined && writesText(tooltip, text);
          const member = v.field === 'Measure Values' && typeof names === 'string' ? names : undefined;
          const key = JSON.stringify([zone.worksheet, v.field, value, text, member]);
          const known = seen.get(key);
          if (known !== undefined) {
            const prior = known.list[known.at];
            if (shown && prior !== undefined && !prior.shown) known.list[known.at] = { ...prior, shown };
            continue;
          }
          const list = out.get(zone.worksheet) ?? [];
          seen.set(key, { list, at: list.length });
          list.push({ field: v.field, value, text, shown, ...(member === undefined ? {} : { member }) });
          out.set(zone.worksheet, list);
        }
      }
    }
  }
  return hovers === 0 ? undefined : out;
}
/**
 * Whether the view's text for a value is only the value itself, which shows no format: a number's
 * shortest form or a long float form (`30957.638600000013`), a text, a date's ISO form.
 */
export function isRawText(value: unknown, text: string): boolean {
  if (typeof value === 'number') {
    if (text === String(value)) return true;
    const digits = /^-?(\d+)(?:\.(\d+))?$/u.exec(text);
    if (digits === null || `${digits[1] ?? ''}${digits[2] ?? ''}`.replace(/^0+/u, '').length < 15) return false;
    return Math.abs(Number(text) - value) <= 1e-9 * Math.max(1, Math.abs(value));
  }
  if (typeof value === 'string') return text === value;
  if (value !== null && typeof value === 'object') {
    const v = value as { date?: unknown; dateTime?: unknown };
    return text === v.date || text === v.dateTime;
  }
  return false;
}

/**
 * The formats, as Tableau writes formats, a sheet's tooltips and labels write a field in where not
 * its own (the worksheet's cell format), by query field key: the first a layer gives.
 */
export interface TextFormats {
  readonly tooltip: ReadonlyMap<string, string>;
  readonly label: ReadonlyMap<string, string>;
}

/** The formats of a sheet's tooltips and labels, from its chart. */
export function textFormats(chart: ChartSpec | undefined): TextFormats {
  const tooltip = new Map<string, string>();
  const label = new Map<string, string>();
  const read = (parts: readonly MarkTextPart[] | undefined, into: Map<string, string>): void => {
    for (const p of parts ?? []) if (p.kind === 'field' && p.format !== undefined && !into.has(p.field)) into.set(p.field, p.format);
  };
  for (const layer of chart?.layers ?? []) {
    read(layer.tooltipText, tooltip);
    read(layer.labelText, label);
  }
  return { tooltip, label };
}

/**
 * The formatter the sheet writes a hovered value in, where its tooltip (for a value Tableau's
 * tooltip showed) or its label (another) gives the field a format of its own; undefined otherwise,
 * or where the library cannot make it.
 */
function textFormatter(texts: TextFormats, field: QueryField, shown: boolean, kit: Kit): Formatter | undefined {
  const pattern = (shown ? texts.tooltip : texts.label).get(field.key);
  return pattern === undefined ? undefined : patternFormatter(field.type, pattern, kit, field.tableauFormatPrecision);
}

/** The library's formatter for a format as Tableau writes it; undefined where the library cannot make it. */
function patternFormatter(
  type: QueryField['type'], pattern: string, kit: Kit, precision?: QueryField['tableauFormatPrecision'],
): Formatter | undefined {
  const ref = formatOf({ type, tableauFormat: pattern, ...(precision === undefined ? {} : { tableauFormatPrecision: precision }) });
  if (ref === undefined || 'aliases' in ref) return undefined;
  if ('named' in ref) return kit.formats[ref.named];
  if ('tableauDate' in ref) return kit.tableauDateFormat?.(ref.tableauDate);
  return ref.precision === undefined ? kit.tableauFormat?.(ref.tableau) : kit.tableauFormat?.(ref.tableau, { precision: ref.precision });
}

/** The app's formatter for a hovered field, from its module, the library and the summary data's values. */
function markFormatterOf(
  field: QueryField,
  dataType: string,
  values: readonly unknown[],
  definition: Definition | undefined,
  kit: Kit,
): { readonly formatter: Formatter; readonly source: MarkSource } | { readonly notEvaluable: string } {
  const own = definition?.fields[field.key];
  if (definition !== undefined && own === undefined) return { notEvaluable: 'the query module has no such field' };
  // A percent quick table calculation's automatic format is read from its values, as the view reads it.
  if (own?.format?.id === 'rfm.percent-auto' && typeof kit.automaticPercentFormat === 'function') {
    const automatic = kit.automaticPercentFormat(values.filter((v): v is number => typeof v === 'number'));
    if (automatic === undefined) return { notEvaluable: 'the summary data has no values of the field to read its automatic format from' };
    return { formatter: automatic, source: 'automatic' };
  }
  if (own?.format !== undefined) return { formatter: own.format, source: 'module' };
  if (dataType === 'bool') return { formatter: kit.formats.text, source: 'default' };
  if (field.type === 'number' && (field.role === 'measure' || field.real === true)) {
    if (typeof kit.automaticNumberFormat !== 'function') return { notEvaluable: 'the library has no automatic number format' };
    const numbers = values.filter((v): v is number => typeof v === 'number');
    const automatic = kit.automaticNumberFormat(numbers, field.real === true);
    if (automatic === undefined) return { notEvaluable: 'the summary data has no values of the field to read its automatic format from' };
    return { formatter: automatic, source: 'automatic' };
  }
  return { formatter: kit.defaultFormat(field.type === 'number' ? 'number' : field.type === 'date' ? 'date' : 'string'), source: 'default' };
}

/**
 * Checks the hovered values of Measure Values, one entry per member of Measure Names: each value
 * with the format the sheet's tooltip or label gives Measure Values, else the assembled member's
 * format (its own, the saved shared cell format, or grouped integer), else the query module's format of
 * Measure Values (the worksheet's format set on Measure Values itself), else the automatic format of
 * all the values of Measure Values in the summary data as real numbers, as the app's chart writes it.
 */
function memberFormats(
  list: readonly HoveredValue[],
  measures: MeasureValuesSpec,
  query: { readonly fields: readonly QueryField[] } | undefined,
  kit: Kit,
  texts: TextFormats | undefined,
  all: readonly unknown[],
  definition: Definition | undefined,
): MarkFieldFormats[] {
  const name = 'Measure Values';
  const values = query?.fields.find((f) => f.key === measures.values);
  const moduleFormat = values === undefined ? undefined : definition?.fields[values.key]?.format;
  const byMember = new Map<string | undefined, HoveredValue[]>();
  for (const h of list) byMember.set(h.member, [...(byMember.get(h.member) ?? []), h]);
  const numbers = all.filter((v): v is number => typeof v === 'number');
  const automatic = typeof kit.automaticNumberFormat === 'function' ? kit.automaticNumberFormat(numbers, true) : undefined;
  const out: MarkFieldFormats[] = [];
  for (const [key, hovered] of byMember) {
    const base = { field: name, ...(key === undefined ? {} : { member: key }), ...(measures.values === undefined ? {} : { key: measures.values }) };
    const skip = (notEvaluable: string): void => {
      out.push({ ...base, values: 0, agree: 0, differences: [], notEvaluableValues: hovered.length, notEvaluable });
    };
    if (key === undefined) {
      skip("Tableau's view names no member of Measure Names for the values");
      continue;
    }
    const member = measures.members.find((m) => m.key === key);
    if (member === undefined) {
      skip("the app's Measure Values has no such member");
      continue;
    }
    if (values === undefined) {
      skip("the app's query does not read Measure Values");
      continue;
    }
    const own = member.tableauFormat === undefined ? undefined : patternFormatter('number', member.tableauFormat, kit);
    const formatted = hovered.filter((h) => !isRawText(h.value, h.text));
    const raw = hovered.length - formatted.length;
    let agree = 0;
    let fromSheet = false;
    const differences: MarkDifference[] = [];
    for (const h of formatted) {
      const sheet = texts === undefined ? undefined : textFormatter(texts, values, h.shown, kit);
      if (sheet !== undefined) fromSheet = true;
      let got: string;
      try {
        got = (sheet ?? own ?? moduleFormat ?? automatic ?? kit.defaultFormat('number')).format(appValue(h.value));
      } catch (error) {
        got = `<error: ${error instanceof Error ? error.message : String(error)}>`;
      }
      if (got === h.text) agree += 1;
      else if (differences.length < FIRST_DIFFERENCES) differences.push({ value: h.value, expected: h.text, got, ...(h.shown ? { inTooltip: true } : {}) });
    }
    out.push({
      ...base,
      source: fromSheet || own !== undefined ? 'sheet' : moduleFormat !== undefined ? 'module' : automatic !== undefined ? 'automatic' : 'default',
      values: formatted.length,
      agree,
      differences,
      notEvaluableValues: raw,
      ...(raw > 0 ? { notEvaluable: `${String(raw)} written raw, which shows no format` } : {}),
    });
  }
  return out;
}

/**
 * Checks the hovered values of one worksheet, by field in order of first appearance: each value the
 * view writes otherwise than raw, with the app's formatter for the field. `unread` says why none can
 * be read (the app has no query for the worksheet, or its module cannot be loaded). `texts` are the
 * formats the sheet's tooltips and labels write a field in where not its own: a value Tableau's
 * tooltip showed is checked in its tooltip's format, another in its label's.
 */
export function markFormats(
  hovered: readonly HoveredValue[],
  worksheet: CaptureWorksheet | undefined,
  query: { readonly fields: readonly QueryField[] } | undefined,
  definition: Definition | undefined,
  kit: Kit,
  unread?: string,
  texts?: TextFormats,
  measures?: MeasureValuesSpec,
): MarkFieldFormats[] {
  const byField = new Map<string, HoveredValue[]>();
  for (const h of hovered) byField.set(h.field, [...(byField.get(h.field) ?? []), h]);
  const columns = worksheet?.data?.columns ?? [];
  const rows = worksheet?.data?.rows ?? [];
  const out: MarkFieldFormats[] = [];
  for (const [name, list] of byField) {
    const formatted = list.filter((h) => !isRawText(h.value, h.text));
    const raw = list.length - formatted.length;
    const skip = (notEvaluable: string, key?: string): void => {
      out.push({ field: name, ...(key === undefined ? {} : { key }), values: 0, agree: 0, differences: [], notEvaluableValues: list.length, notEvaluable });
    };
    if (unread !== undefined) {
      skip(unread);
      continue;
    }
    if (name === 'Measure Names') {
      skip("Measure Names: Tableau writes a measure's name, not a value in a format");
      continue;
    }
    if (name === 'Measure Values') {
      if (worksheet !== undefined && measures?.values !== undefined) {
        const at = columns.findIndex((c) => c.fieldName === name);
        out.push(...memberFormats(list, measures, query, kit, texts, at < 0 ? [] : rows.map((r) => r[at]?.value), definition));
        continue;
      }
      skip(
        worksheet === undefined
          ? "Tableau's summary data has no such worksheet"
          : "Measure Values: the app's chart has no Measure Values to give each value its member's format",
      );
      continue;
    }
    const matching = columns.map((c, i) => [c, i] as const).filter(([c]) => c.fieldName === name);
    if (worksheet === undefined) {
      skip("Tableau's summary data has no such worksheet");
      continue;
    }
    if (matching.length !== 1) {
      skip(matching.length === 0 ? "Tableau's summary data has no field of that name" : `${String(matching.length)} fields of Tableau's summary data have that name`);
      continue;
    }
    const [[column, index]] = matching as [readonly [(typeof columns)[number], number]];
    const field = query?.fields.find((f) => f.tableauId === column.fieldId);
    if (field === undefined) {
      skip("the app's query does not read the field");
      continue;
    }
    const values = rows.map((r) => r[index]?.value).filter((v) => v !== null && v !== undefined);
    const chosen = markFormatterOf(field, column.dataType, values, definition, kit);
    if ('notEvaluable' in chosen) {
      skip(chosen.notEvaluable, field.key);
      continue;
    }
    // A dimension's text can be an alias, a bin's range or a date part's name, which the query
    // writes rather than the format; and the text the view records for a date need not be the one
    // it draws. Only a date a tooltip showed is a dimension's text to compare.
    const compared = field.role === 'measure' ? formatted : formatted.filter((h) => h.shown && field.type === 'date');
    const reasons = [
      ...(raw > 0 ? [`${String(raw)} written raw, which shows no format`] : []),
      ...(compared.length < formatted.length
        ? [`${String(formatted.length - compared.length)} of a dimension, ${field.type === 'date' ? 'in no tooltip Tableau showed' : 'whose text can be an alias, a bin or a name the query writes'}`]
        : []),
    ];
    let agree = 0;
    let fromSheet = false;
    const differences: MarkDifference[] = [];
    for (const h of compared) {
      const own = texts === undefined ? undefined : textFormatter(texts, field, h.shown, kit);
      if (own !== undefined) fromSheet = true;
      let got: string;
      try {
        got = (own ?? chosen.formatter).format(appValue(h.value));
      } catch (error) {
        got = `<error: ${error instanceof Error ? error.message : String(error)}>`;
      }
      if (got === h.text) agree += 1;
      else if (differences.length < FIRST_DIFFERENCES) differences.push({ value: h.value, expected: h.text, got, ...(h.shown ? { inTooltip: true } : {}) });
    }
    out.push({
      field: name,
      key: field.key,
      source: fromSheet ? 'sheet' : chosen.source,
      values: compared.length,
      agree,
      differences,
      notEvaluableValues: list.length - compared.length,
      ...(reasons.length > 0 ? { notEvaluable: reasons.join('; ') } : {}),
    });
  }
  return out;
}

let hooked = false;

/**
 * Lets Node import the app's query modules as the bundler does: a relative import without an
 * extension is the `.ts` file, and `<name>.dax?raw` is the file's text.
 */
function hookResolution(): void {
  if (hooked) return;
  hooked = true;
  registerHooks({
    resolve(specifier, context, next) {
      if (specifier.endsWith('?raw') && context.parentURL !== undefined) return { url: new URL(specifier, context.parentURL).href, shortCircuit: true };
      try {
        return next(specifier, context);
      } catch (error) {
        if (/^\.\.?\//u.test(specifier) && !/\.[cm]?[jt]sx?$/u.test(specifier)) return next(`${specifier}.ts`, context);
        throw error;
      }
    },
    load(url, context, next) {
      if (url.startsWith('file:') && url.endsWith('?raw')) {
        const text = readFileSync(fileURLToPath(url.slice(0, -'?raw'.length)), 'utf8');
        return { format: 'module', source: `export default ${JSON.stringify(text)};`, shortCircuit: true };
      }
      return next(url, context);
    },
  });
}

/** The app's installed library: the `@rayfin-migrate/kit` the app's modules resolve. */
async function loadKit(root: string): Promise<Kit> {
  for (let dir = root; ; dir = dirname(dir)) {
    const pkg = join(dir, 'node_modules', ...KIT.split('/'), 'package.json');
    if (existsSync(pkg)) {
      const manifest = JSON.parse(readFileSync(pkg, 'utf8')) as { exports?: Record<string, { import?: string }> };
      const entry = manifest.exports?.['.']?.import ?? './dist/index.js';
      return (await import(pathToFileURL(join(dirname(pkg), entry)).href)) as Kit;
    }
    if (dirname(dir) === dir) throw new Error(`no ${KIT} installed above ${root}`);
  }
}

/** A capture value as the app holds it: dates as `Date` (UTC). */
function appValue(value: unknown): unknown {
  if (value !== null && typeof value === 'object') {
    const v = value as { date?: unknown; dateTime?: unknown };
    if (typeof v.date === 'string') return new Date(`${v.date}T00:00:00Z`);
    if (typeof v.dateTime === 'string') return new Date(/[zZ]|[+-]\d\d:\d\d$/u.test(v.dateTime) ? v.dateTime : `${v.dateTime}Z`);
  }
  return value;
}

/** The worksheets of the capture's first scenario (the workbook's saved state), each once. */
function captureWorksheets(capture: Capture): CaptureWorksheet[] {
  const out = new Map<string, CaptureWorksheet>();
  for (const sheet of capture.scenarios[0]?.sheets ?? []) {
    for (const w of sheet.worksheets ?? []) if (w.data?.status === 'captured' && !out.has(w.name)) out.set(w.name, w);
  }
  return [...out.values()];
}

function isDefinition(value: unknown, name: string): value is Definition {
  if (value === null || typeof value !== 'object') return false;
  const v = value as { name?: unknown; fields?: unknown };
  return v.name === name && typeof v.fields === 'object' && v.fields !== null;
}

/** The formatter G2 checks a field with, and where it came from; undefined when the field is not checked. */
function formatterOf(
  field: QueryField,
  dataType: string,
  definition: Definition | undefined,
  kit: Kit,
): { readonly formatter: Formatter; readonly source: FormatSource } | { readonly notEvaluable: string } {
  const own = definition?.fields[field.key];
  if (isMonthYearPart(field)) {
    if (own?.format === undefined) return { notEvaluable: 'the query module has no format for the month-and-year key' };
    return { formatter: own.format, source: 'module' };
  }
  if (field.columnFormat !== undefined) {
    if (field.tableauFormat === field.columnFormat) {
      if (own === undefined) return { notEvaluable: 'the query module has no such field' };
      return { formatter: own.format ?? kit.defaultFormat(own.type === 'number' ? 'number' : own.type === 'date' ? 'date' : 'string'), source: 'module' };
    }
    const library =
      field.type === 'number' && typeof kit.tableauFormat === 'function'
        ? kit.tableauFormat(field.columnFormat)
        : field.type === 'date' && customDate(field.columnFormat) && typeof kit.tableauDateFormat === 'function'
          ? kit.tableauDateFormat(field.columnFormat)
          : undefined;
    return { formatter: library ?? kit.defaultFormat(field.type === 'number' ? 'number' : field.type === 'date' ? 'date' : 'string'), source: 'library' };
  }
  if (field.tableauFormat === undefined && own?.format !== undefined) return { formatter: own.format, source: 'module' };
  if (dataType === 'bool') return { formatter: kit.formats.text, source: 'library' };
  return { notEvaluable: "Tableau writes the field in its automatic format, which the app does not reproduce for raw values" };
}

/**
 * Checks the app at `root` against the capture: every captured cell of every field the app's query
 * reads, in the app's own format for it, against Tableau's formatted string.
 */
export async function checkFormats(
  root: string,
  input: AppInput,
  captureJson: string,
  generated: ReadonlyMap<string, string | Uint8Array>,
  evidenceJson?: string,
): Promise<FormatsResult> {
  hookResolution();
  const capture = JSON.parse(captureJson.replace(/^\uFEFF/u, '')) as Capture;
  const kit = await loadKit(root);
  const hovered = evidenceJson === undefined ? undefined : hoveredValues(JSON.parse(evidenceJson.replace(/^\uFEFF/u, '')) as Evidence);
  const marksNotEvaluable =
    evidenceJson === undefined ? "no rendered view of Tableau's" : hovered === undefined ? "Tableau's rendered view records no values of hovered marks" : undefined;
  const worksheets: WorksheetFormats[] = [];
  let cells = 0;
  let agree = 0;
  let notEvaluable = 0;
  const captured = captureWorksheets(capture);
  // The marks of each worksheet, with why none of its values can be read.
  const marksOf = (worksheet: string, w: CaptureWorksheet | undefined, query: { readonly fields: readonly QueryField[] } | undefined, definition: Definition | undefined, unread?: string, texts?: TextFormats, measures?: MeasureValuesSpec): { marks?: MarkFieldFormats[] } => {
    const list = hovered?.get(worksheet);
    return list === undefined ? {} : { marks: markFormats(list, w, query, definition, kit, unread, texts, measures) };
  };
  for (const w of captured) {
    const columns = w.data?.columns ?? [];
    const rows = w.data?.rows ?? [];
    const count = (i: number): number => rows.filter((r) => r[i] != null && r[i]?.value !== null).length;
    const sheet = input.sheets.find((s) => s.name === w.name);
    const query = sheet === undefined ? undefined : input.queries.find((q) => q.name === sheet.query);
    if (query === undefined) {
      const total = columns.reduce((n, _c, i) => n + count(i), 0);
      notEvaluable += total;
      const why = sheet === undefined ? 'the app has no sheet for the worksheet' : `the app has no query ${sheet.query}`;
      worksheets.push({ worksheet: w.name, fields: [], ...marksOf(w.name, w, undefined, undefined, why), failure: why });
      continue;
    }
    const file = `${QUERIES}/${query.name}.ts`;
    const path = join(root, ...file.split('/'));
    if (!generated.has(file) && !existsSync(path)) {
      // The assembler writes no module for a worksheet it draws without its query (a placeholder).
      notEvaluable += columns.reduce((n, _c, i) => n + count(i), 0);
      const why = `the app draws the worksheet without its query ${query.name}`;
      worksheets.push({ worksheet: w.name, fields: [], ...marksOf(w.name, w, undefined, undefined, why), failure: why });
      continue;
    }
    let definition: Definition | undefined;
    let changedByHand = false;
    let failure: string | undefined;
    try {
      const source = readFileSync(path);
      const tool = generated.get(file);
      changedByHand = tool === undefined || Buffer.compare(source, Buffer.from(tool)) !== 0;
      const exported = (await import(pathToFileURL(path).href)) as Record<string, unknown>;
      definition = Object.values(exported).find((v): v is Definition => isDefinition(v, query.name));
      if (definition === undefined) failure = `${file} exports no query ${query.name}`;
    } catch (error) {
      failure = `cannot load ${file}: ${error instanceof Error ? error.message : String(error)}`;
    }
    const fields: FieldFormats[] = [];
    columns.forEach((column, i) => {
      const base = { field: column.fieldName, tableauId: column.fieldId };
      const n = count(i);
      const field = query.fields.find((f) => f.tableauId === column.fieldId);
      if (field === undefined) {
        notEvaluable += n;
        fields.push({ ...base, source: 'absent', cells: 0, agree: 0, differences: [], notEvaluable: "the app's query does not read the field" });
        return;
      }
      const columnFormat = isMonthYearPart(field) ? undefined : field.columnFormat;
      const keyed = { ...base, key: field.key, ...(columnFormat === undefined ? {} : { format: columnFormat }) };
      const chosen = formatterOf(field, column.dataType, definition, kit);
      if ('notEvaluable' in chosen) {
        if (columnFormat !== undefined || isMonthYearPart(field)) {
          // The module cannot be read or lacks the field or its format: count the cells as failed.
          cells += n;
          fields.push({ ...keyed, source: 'module', changedByHand, cells: n, agree: 0, differences: [], failure: failure ?? chosen.notEvaluable });
          return;
        }
        notEvaluable += n;
        fields.push({ ...keyed, source: 'automatic', cells: 0, agree: 0, differences: [], notEvaluable: chosen.notEvaluable });
        return;
      }
      let ok = 0;
      const differences: FormatDifference[] = [];
      for (const row of rows) {
        const cell = row[i];
        if (cell == null || cell.value === null) continue;
        let got: string;
        try {
          got = chosen.formatter.format(appValue(cell.value));
        } catch (error) {
          got = `<error: ${error instanceof Error ? error.message : String(error)}>`;
        }
        if (got === cell.formatted) ok += 1;
        else if (differences.length < FIRST_DIFFERENCES) differences.push({ value: cell.value, expected: cell.formatted, got });
      }
      cells += n;
      agree += ok;
      fields.push({ ...keyed, source: chosen.source, ...(chosen.source === 'module' ? { changedByHand } : {}), cells: n, agree: ok, differences });
    });
    worksheets.push({ worksheet: w.name, query: query.name, fields, ...marksOf(w.name, w, query, definition, failure, textFormats(sheet?.chart), sheet?.chart?.measureValues), ...(failure === undefined ? {} : { failure }) });
  }
  // A worksheet Tableau's view hovered that its summary data lacks.
  for (const [name, list] of hovered ?? []) {
    if (!captured.some((w) => w.name === name)) worksheets.push({ worksheet: name, fields: [], marks: markFormats(list, undefined, undefined, undefined, kit) });
  }
  worksheets.sort((a, b) => (a.worksheet < b.worksheet ? -1 : a.worksheet > b.worksheet ? 1 : 0));
  const marks = worksheets.flatMap((w) => w.marks ?? []);
  return {
    cells,
    agree,
    notEvaluable,
    markValues: marks.reduce((n, m) => n + m.values, 0),
    markAgree: marks.reduce((n, m) => n + m.agree, 0),
    markNotEvaluable: marks.reduce((n, m) => n + m.notEvaluableValues, 0),
    ...(marksNotEvaluable === undefined ? {} : { marksNotEvaluable }),
    worksheets,
  };
}
