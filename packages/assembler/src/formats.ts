// A field's format in generated code: Tableau's number format string through the library's
// `tableauFormat`, its custom date format through `tableauDateFormat`, a date part through the
// library's named formats, or the type's default.

import { str } from './code.js';
import type { QueryField } from './input.js';

/**
 * How Tableau shows the number a date part stands for when the workbook gives no format, from its
 * rendered headers (English: the corpus's workbooks are `en_US`, `en_GB` and `en_CA`, which name
 * months, quarters and weekdays alike): a year, day or hour as digits (`2024`), a quarter as `Q1`,
 * a month and a weekday by name.
 */
const DATE_PARTS: Readonly<Record<string, string>> = {
  yr: 'wholeNumber',
  dy: 'wholeNumber',
  hr: 'wholeNumber',
  mi: 'wholeNumber',
  sc: 'wholeNumber',
  qr: 'quarterPart',
  mn: 'monthPart',
  wd: 'weekdayPart',
  wk: 'weekPart',
};

/**
 * A date part the workbook formats: `i` and an ICU pattern for the part (`ieee` `Mon`, `ih a`
 * `4 PM`, `iLLLLL` `J`), the library's named format for each pattern the public census uses; an
 * other pattern is left to the default (the number).
 */
const DATE_PART_PATTERNS: Readonly<Record<string, Readonly<Record<string, string>>>> = {
  mn: { iLLLL: 'monthPart', iMMMM: 'monthPart', iLLL: 'monthPartShort', iMMM: 'monthPartShort', iLLLLL: 'monthPartNarrow', iMMMMM: 'monthPartNarrow' },
  wd: { ieeee: 'weekdayPart', iEEEE: 'weekdayPart', ieee: 'weekdayPartShort', iEEE: 'weekdayPartShort', ieeeee: 'weekdayPartNarrow', iEEEEE: 'weekdayPartNarrow' },
  hr: { 'ih a': 'hourPart12', iH: 'wholeNumber' },
  yr: { iyyyy: 'wholeNumber', iy: 'wholeNumber', iyy: 'yearPartShort' },
};

/** The derivation of a column instance (`mn` in `[ds].[mn:Order Date:ok]`). */
function derivation(tableauId: string): string | undefined {
  const name = tableauId.slice(tableauId.lastIndexOf('].[') + 3);
  return /^([a-z]+):/.exec(name)?.[1];
}

/**
 * A field's format: a key of the library's `formats`, a Tableau number format string for
 * `tableauFormat`, a Tableau date format string for `tableauDateFormat`, or members shown by their
 * aliases (`aliasFormat`) and the others in a base.
 */
export type FormatRef = BaseFormat | { readonly aliases: readonly (readonly [string, string])[]; readonly base: BaseFormat };

type BaseFormat = { readonly named: string } | { readonly tableau: string; readonly precision?: NonNullable<QueryField['tableauFormatPrecision']> } | { readonly tableauDate: string };

/** The library names a {@link formatCode} may use. */
export type FormatName = 'formats' | 'tableauFormat' | 'tableauDateFormat' | 'aliasFormat';

/**
 * Whether a date field's format is one the library's `tableauDateFormat` writes: a custom format,
 * which Tableau marks with a leading `*` (`*mmmm yyyy`; 1,079 of the 1,137 date formats of the
 * public census), or an ICU pattern (`i` and the pattern). A bare `*` and a named form (`S`) are not.
 */
export function customDate(pattern: string): boolean {
  return /^\*(\s*![A-Za-z_]+!)?\s*\S/.test(pattern) || /^i\S/.test(pattern);
}

/** The library's name of a type's default format. */
const DEFAULT_FORMATS: Readonly<Record<string, string>> = { number: 'number', date: 'date', string: 'text' };

type FieldFormat = Pick<QueryField, 'type' | 'tableauFormat' | 'tableauFormatPrecision'> & {
  readonly tableauId?: string;
  readonly dateBin?: string;
  readonly aliases?: QueryField['aliases'];
  readonly automaticFormat?: boolean;
  readonly real?: boolean;
  readonly dateTime?: boolean;
};

/** Whether a field is a month-and-year date part (`my`), a whole number `202403`. */
export function isMonthYearPart(field: Pick<FieldFormat, 'type' | 'tableauId'>): boolean {
  return field.type === 'number' && field.tableauId !== undefined && derivation(field.tableauId) === 'my';
}

/** Number format features the library's `tableauFormat` does not write: scientific notation, fractions, digit-space. */
const UNSUPPORTED = /[Ee][+-]|[?/]/;

/**
 * A literal among a section's decimal placeholders (`0.0"x"0`): where Tableau writes it is not
 * measured (no captured workbook writes one but scientific notation), so the field keeps its type's
 * default format.
 */
function literalAmongDecimals(pattern: string): boolean {
  const marked = pattern.replace(/"[^"]*"?/g, 'L').replace(/\\./g, 'L');
  return marked.split(';').some((section) => /[#0][#0,]*\.[#0,]*[^#0,;]+[#0]/.test(section));
}

/**
 * A standard currency format (`C` and a Windows locale id, then `%`) whose locale the library does
 * not write: only en-US (`C1033%`) and ko-KR (`C1042%`) are measured, so another keeps the field's
 * default format.
 */
function unmeasuredCurrency(pattern: string): boolean {
  const locale = /^C(\d+)%$/.exec(pattern)?.[1];
  return locale !== undefined && locale !== '1033' && locale !== '1042';
}

/**
 * How Tableau writes a date without a format, by the instance's derivation, from the cells of its
 * summary data and its hovered marks (`tyr` `YYYY`, `tqr` `YYYY Qn`, `tmn` `Month YYYY`, `twk`
 * `Month D, YYYY`, `tdy` `D Month YYYY` in `en_GB`, `tmi` `Month D, YYYY at h:mm AM/PM`,
 * `none` `M/D/YYYY`): `[month-first, day-first]` forms, undefined where no captured workbook shows
 * the day-first form. A date and time not truncated is written with its time; hours and seconds
 * truncations have no capture and keep the default.
 */
const DATE_TRUNCATIONS: Readonly<Record<string, readonly [string, string | undefined]>> = {
  tyr: ['yearDate', 'yearDate'],
  tqr: ['quarterDate', 'quarterDate'],
  tmn: ['monthDate', 'monthDate'],
  twk: ['dayDate', 'dayDateDayFirst'],
  tdy: ['dayDate', 'dayDateDayFirst'],
  tmi: ['minuteDate', undefined],
  none: ['shortDate', 'shortDateDayFirst'],
  attr: ['shortDate', 'shortDateDayFirst'],
  min: ['shortDate', 'shortDateDayFirst'],
  max: ['shortDate', 'shortDateDayFirst'],
  usr: ['shortDate', 'shortDateDayFirst'],
};

/**
 * Whether a workbook locale writes the day before the month; undefined for a locale whose forms
 * are not known (Tableau writes month names in the locale's language).
 */
function dayFirst(locale: string | undefined): boolean | undefined {
  if (locale === undefined || locale === 'en_US' || locale === 'en') return false;
  if (['en_GB', 'en_AU', 'en_NZ', 'en_IE'].includes(locale)) return true;
  return undefined;
}

/**
 * The format for a field, or undefined for the type's default. A custom date bin is written as its
 * truncation; a field whose column has member aliases shows them, its other members in that format.
 */
export function formatOf(field: FieldFormat, locale?: string): FormatRef | undefined {
  const base = baseFormat(field, locale);
  const aliases = field.aliases ?? [];
  if (aliases.length === 0) return base;
  return { aliases: aliases.map((a) => [a.member, a.label] as const), base: base ?? { named: DEFAULT_FORMATS[field.type] ?? 'text' } };
}

function baseFormat(field: FieldFormat, locale?: string): BaseFormat | undefined {
  // The effect of authored date formats on MY is not established; use the observed default.
  if (isMonthYearPart(field)) return { named: 'monthYearPart' };
  if (field.type === 'date') {
    if (field.tableauFormat !== undefined && customDate(field.tableauFormat)) return { tableauDate: field.tableauFormat };
    // A parameter's id names no derivation; Tableau writes its date whole.
    const own = field.tableauId === undefined ? undefined : field.tableauId.startsWith('[Parameters].') ? 'none' : derivation(field.tableauId);
    const kind = field.dateBin !== undefined && DATE_TRUNCATIONS[own ?? '']?.[0] === 'shortDate' ? field.dateBin : own;
    const forms = field.tableauId === undefined ? undefined : DATE_TRUNCATIONS[kind ?? ''];
    const first = dayFirst(locale);
    if (forms === undefined) return undefined;
    // A form without a day (a year, a quarter, a month name) is one in every English locale:
    // `en_IN` writes a month `Month YYYY`, as `en_US` and `en_GB` do.
    if (first === undefined) return forms[0] === forms[1] && field.tableauFormat === undefined && /^en(_|$)/.test(locale ?? '') ? { named: forms[0] } : undefined;
    const untruncatedTime = field.dateTime === true && forms[0] === 'shortDate';
    // A bare `*` on a week or day (one field of the census, a week) is written as a short date, as
    // Tableau's hovered marks show it; other levels, day first and a date and time have no capture.
    if (field.tableauFormat === '*') return !first && forms[0] === 'dayDate' ? { named: 'shortDate' } : undefined;
    if (field.tableauFormat !== undefined) return undefined;
    // A date and time not truncated is written with its time (`M/D/YYYY h:mm:ss AM/PM`, midnight
    // too); the day-first form has no capture and keeps the date's.
    if (untruncatedTime && !first) return { named: 'shortDateTime' };
    const named = forms[first ? 1 : 0];
    return named === undefined ? undefined : { named };
  }
  if (field.type !== 'number') return undefined;
  const part = field.tableauId === undefined ? undefined : derivation(field.tableauId);
  if (part !== undefined && part in DATE_PARTS) {
    const named = field.tableauFormat === undefined ? DATE_PARTS[part] : DATE_PART_PATTERNS[part]?.[field.tableauFormat];
    return named === undefined ? undefined : { named };
  }
  // An integer Tableau does not aggregate (a dimension's members, `2020`) is written without
  // grouping where the workbook gives no format: 33 such columns of 12 captured workbooks, none
  // grouped, where every aggregate's whole numbers are.
  if (field.tableauFormat === undefined) return part === 'none' && field.real !== true ? { named: 'wholeNumber' } : undefined;
  // Tableau's own percent for a percent quick table calculation the worksheet does not format.
  if (field.automaticFormat === true && field.tableauFormat === 'p0.00%') return { named: 'automaticPercent' };
  const { tableauFormat: tableau, tableauFormatPrecision: precision } = field;
  if (!UNSUPPORTED.test(tableau.replace(/"[^"]*"/g, '')) && !literalAmongDecimals(tableau) && !unmeasuredCurrency(tableau)) {
    return precision === undefined ? { tableau } : { tableau, precision };
  }
  return undefined;
}

/**
 * `formats.<key>`, `tableauFormat("<pattern>")`, `tableauDateFormat("<pattern>")` or
 * `aliasFormat([...], <base>)`, telling `use` which library exports it names.
 */
export function formatCode(ref: FormatRef, use: (name: FormatName) => void): string {
  if ('aliases' in ref) {
    use('aliasFormat');
    const pairs = ref.aliases.map(([member, label]) => `[${str(member)}, ${str(label)}]`).join(', ');
    return `aliasFormat([${pairs}], ${formatCode(ref.base, use)})`;
  }
  if ('named' in ref) {
    use('formats');
    return `formats.${ref.named}`;
  }
  if ('tableauDate' in ref) {
    use('tableauDateFormat');
    return `tableauDateFormat(${str(ref.tableauDate)})`;
  }
  use('tableauFormat');
  return `tableauFormat(${str(ref.tableau)}${ref.precision === undefined ? '' : `, { precision: ${str(ref.precision)} }`})`;
}