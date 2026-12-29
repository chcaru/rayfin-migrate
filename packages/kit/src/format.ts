/**
 * The one formatting abstraction: a {@link Formatter} turns a value into a string. Axis ticks,
 * headers, mark labels, tooltips and legends all go through it.
 *
 * Inside Vega, formatters are reached through the expression function `rfmFormat(value, id)`,
 * registered once with `vega.expressionFunction`. Vega's expression interpreter (the CSP-safe
 * evaluator) resolves calls against the same function table, so no code is generated at runtime.
 * Vega-Lite reaches it with `config.customFormatTypes: true` and `formatType: "rfmFormat"`, `format: <id>`.
 *
 * Tableau's number format strings are translated by {@link tableauFormat}; its date format strings
 * are not yet (the named date formats stand in).
 */

import { expressionFunction } from 'vega';

export interface Formatter {
  /** Registry id; what a compiled spec refers to. */
  readonly id: string;
  format(value: unknown): string;
  /**
   * For date formats, the finest calendar unit the format shows (`Mar 2024`: month). A date axis
   * with this format never places ticks closer than one unit, which would repeat labels.
   */
  readonly unit?: DateUnit;
}

export type DateUnit = 'year' | 'quarter' | 'month' | 'week' | 'day';

/** Approximate length of each {@link DateUnit} in milliseconds, at its longest. */
export const DATE_UNIT_MS: Readonly<Record<DateUnit, number>> = {
  year: 366 * 864e5,
  quarter: 92 * 864e5,
  month: 31 * 864e5,
  week: 7 * 864e5,
  day: 864e5,
};

/** Vega expression function name and Vega-Lite `formatType` of every kit format. */
export const FORMAT_TYPE = 'rfmFormat';

/** The format id that marks an axis for Tableau's automatic tick labels; see {@link automaticTickLabel}. */
export const AUTOMATIC_TICKS = 'rfm.automatic-ticks';

/**
 * The id of Tableau's automatic format for a percent quick table calculation the worksheet does not
 * format ({@link formats.automaticPercent}). An axis does not take it as its own: with no format of
 * the axis's own, its ticks take the automatic percent labels ({@link AUTOMATIC_PERCENT_TICKS}).
 */
export const AUTOMATIC_PERCENT = 'rfm.percent-auto';

/** The format id that marks an axis for Tableau's automatic percent tick labels; see {@link automaticPercentTickLabel}. */
export const AUTOMATIC_PERCENT_TICKS = 'rfm.automatic-percent-ticks';

/** Vega expression function the automatic tick labels are drawn with: `rfmTickLabel(value, domain, count)`. */
export const TICK_LABEL_FUNCTION = 'rfmTickLabel';

/** Vega expression function the automatic percent tick labels are drawn with, with the arguments of {@link TICK_LABEL_FUNCTION}. */
export const PERCENT_TICK_LABEL_FUNCTION = 'rfmPercentTickLabel';

const registry = new Map<string, { fn: (value: unknown) => string; source: string }>();

/**
 * Registers a formatter under `id`. Registering a different function under an id already in use is
 * an error; re-registering the same source (a module evaluated twice, as in hot reload) is allowed.
 */
export function defineFormat(id: string, format: (value: unknown) => string, unit?: DateUnit): Formatter {
  if (!/^[A-Za-z0-9_.:-]+$/.test(id)) throw new Error(`format id "${id}": use letters, digits, '_', '.', ':' or '-'`);
  const source = format.toString();
  const existing = registry.get(id);
  if (existing && existing.fn !== format && existing.source !== source) {
    throw new Error(`format id "${id}" is already defined by a different function`);
  }
  registry.set(id, { fn: format, source });
  return Object.freeze(unit ? { id, format, unit } : { id, format });
}

/** Formats with a registered id; unknown ids fall back to {@link plainText}. */
export function formatWith(id: string, value: unknown): string {
  const entry = registry.get(id);
  return entry ? entry.fn(value) : plainText(value);
}

export function isFormatDefined(id: string): boolean {
  return registry.has(id);
}

let registered = false;

/**
 * Registers `rfmFormat` with Vega's expression function table. Idempotent; the render path calls it
 * before parsing any spec (a module-level side effect could be dropped by a bundler, since the
 * package declares `sideEffects: false`).
 */
export function registerFormatFunction(): void {
  if (registered) return;
  expressionFunction(FORMAT_TYPE, (value: unknown, id: unknown) => formatWith(typeof id === 'string' ? id : '', value));
  const tickLabel =
    (label: (value: unknown, step: number) => string) =>
    (value: unknown, domain: unknown, count: unknown, fixedStep?: unknown): string => {
      if (typeof fixedStep === 'number') return label(value, fixedStep);
      const span = Array.isArray(domain) ? domain.filter((v): v is number => typeof v === 'number') : [];
      return label(value, span.length >= 2 ? tickStep(span[0] ?? 0, span.at(-1) ?? 0, typeof count === 'number' ? count : 10) : 0);
    };
  expressionFunction(TICK_LABEL_FUNCTION, tickLabel(automaticTickLabel));
  expressionFunction(PERCENT_TICK_LABEL_FUNCTION, tickLabel(automaticPercentTickLabel));
  expressionFunction(TICK_VALUES_FUNCTION, (domain: unknown, step: unknown, origin: unknown) => {
    const span = Array.isArray(domain) ? domain.filter((v): v is number => typeof v === 'number') : [];
    return span.length >= 2 && typeof step === 'number' ? tickValues(span, step, typeof origin === 'number' ? origin : 0) : [];
  });
  expressionFunction(TICK_COUNT_FUNCTION, (domain: unknown, length: unknown, format?: unknown, horizontal?: unknown) => {
    const span = Array.isArray(domain) ? domain.filter((v): v is number => typeof v === 'number') : [];
    const percent = format === AUTOMATIC_PERCENT_TICKS;
    const own = typeof format === 'string' && format !== AUTOMATIC_TICKS && !percent && isFormatDefined(format) ? format : undefined;
    return automaticTickCount(span, typeof length === 'number' ? length : 0, {
      format: own === undefined ? undefined : (v: number) => formatWith(own, v),
      horizontal: horizontal === true,
      percent,
    });
  });
  const times = (domain: unknown): number[] =>
    Array.isArray(domain) ? (domain as unknown[]).map((v): unknown => (v instanceof Date ? v.getTime() : v)).filter((v): v is number => typeof v === 'number') : [];
  const level = (l: unknown): string | undefined => (typeof l === 'string' ? l : undefined);
  expressionFunction(DATE_TICKS_FUNCTION, (domain: unknown, length: unknown, l: unknown) =>
    automaticDateTicks(times(domain), typeof length === 'number' ? length : 0, level(l)),
  );
  expressionFunction(DATE_TICK_LABEL_FUNCTION, (value: unknown, domain: unknown, length: unknown, l: unknown) =>
    automaticDateTickLabel(value, automaticDateTickStep(times(domain), typeof length === 'number' ? length : 0, level(l))),
  );
  registered = true;
}

/** `null`/`undefined` as empty, dates as ISO calendar dates (UTC), booleans as Tableau writes them (`True`), everything else with `String`. */
export function plainText(value: unknown): string {
  if (value === null || value === undefined) return '';
  if (value instanceof Date) return isoDate(value);
  if (typeof value === 'string') return value;
  if (typeof value === 'boolean') return value ? 'True' : 'False';
  if (typeof value === 'number' || typeof value === 'bigint') return String(value);
  return JSON.stringify(value) ?? '';
}

function isoDate(d: Date): string {
  return Number.isNaN(d.getTime()) ? '' : d.toISOString().slice(0, 10);
}

/** A number formatter over `Intl.NumberFormat` with a fixed locale (default `en-US`), so output never depends on the viewer. */
export function intlNumberFormat(id: string, options: Intl.NumberFormatOptions, locale = 'en-US'): Formatter {
  const nf = new Intl.NumberFormat(locale, options);
  return defineFormat(id, (value) => {
    const n = typeof value === 'number' ? value : typeof value === 'bigint' ? Number(value) : Number.NaN;
    return Number.isNaN(n) ? plainText(value) : nf.format(n);
  });
}

/**
 * A date formatter over `Intl.DateTimeFormat` in UTC (the kit decodes dates as UTC) with a fixed locale.
 * Accepts Dates and timestamps. Its {@link Formatter.unit} is the finest of day, month and year in `options`.
 */
export function intlDateFormat(id: string, options: Intl.DateTimeFormatOptions, locale = 'en-US'): Formatter {
  const df = new Intl.DateTimeFormat(locale, { ...options, timeZone: 'UTC' });
  const unit: DateUnit | undefined = options.day ? 'day' : options.month ? 'month' : options.year ? 'year' : undefined;
  return defineFormat(
    id,
    (value) => {
      const d = value instanceof Date ? value : typeof value === 'number' ? new Date(value) : null;
      return d === null || Number.isNaN(d.getTime()) ? plainText(value) : df.format(d);
    },
    unit,
  );
}

const currencyWhole = new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD', maximumFractionDigits: 0 });

/**
 * The id prefix of Tableau's automatic date forms (`formats.monthDate`): what a tooltip, a header
 * or a label writes for a date without a format. A continuous date axis does not take them; it
 * keeps its own calendar labels, as Tableau's does.
 */
export const AUTOMATIC_DATE = 'rfm.date-auto.';

const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
const WEEKDAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];

/**
 * A formatter for the number a date part stands for (a month 1-12, a weekday 1-7 from Sunday, a
 * quarter 1-4): `name(n)`, or the value as is when it is not a whole number in `1..names.length`.
 */
function datePartFormat(id: string, names: readonly string[]): Formatter {
  return defineFormat(id, (value) => {
    const n = typeof value === 'number' ? value : Number.NaN;
    return Number.isInteger(n) && n >= 1 && n <= names.length ? (names[n - 1] ?? '') : plainText(value);
  });
}

function asDate(value: unknown): Date | null {
  const d = value instanceof Date ? value : typeof value === 'number' ? new Date(value) : null;
  return d === null || Number.isNaN(d.getTime()) ? null : d;
}

/** `9:05:00 AM` (or `9:05 AM` without seconds), Tableau's `en_US` clock: no leading zero, a narrow no-break space before the period. */
function clock(d: Date, seconds: boolean): string {
  const h = d.getUTCHours();
  const two = (n: number): string => String(n).padStart(2, '0');
  return `${h % 12 === 0 ? 12 : h % 12}:${two(d.getUTCMinutes())}${seconds ? `:${two(d.getUTCSeconds())}` : ''}\u202f${h < 12 ? 'AM' : 'PM'}`;
}

/** Stand-in formats, and the defaults of each field type (see {@link defaultFormat}). */
export const formats = {
  /** `String(value)`; dates as `YYYY-MM-DD`. Default for strings. */
  text: defineFormat('rfm.text', plainText),
  /** `1,234.57`: grouping, up to two decimals. Default for numbers. */
  number: intlNumberFormat('rfm.number', { maximumFractionDigits: 2 }),
  /** `1,235` */
  integer: intlNumberFormat('rfm.integer', { maximumFractionDigits: 0 }),
  /** `55.56%` for 0.555556: Tableau's form of a percent quick table calculation the worksheet does not format. */
  automaticPercent: intlNumberFormat(AUTOMATIC_PERCENT, { style: 'percent', minimumFractionDigits: 2, maximumFractionDigits: 2 }),
  /** `12.3%` for 0.123 */
  percent: intlNumberFormat('rfm.percent', { style: 'percent', maximumFractionDigits: 1 }),
  /** `$1,235` */
  currency: intlNumberFormat('rfm.currency', { style: 'currency', currency: 'USD', maximumFractionDigits: 0 }),
  /** `$1.2M`, `$350K` */
  currencyCompact: intlNumberFormat('rfm.currency-compact', {
    style: 'currency',
    currency: 'USD',
    notation: 'compact',
    maximumFractionDigits: 1,
  }),
  /** `$1,235K` for 1,234,567: thousands with grouping, Tableau's `"$"#,##0,K`. */
  currencyThousands: defineFormat('rfm.currency-thousands', (value) =>
    typeof value === 'number' && Number.isFinite(value) ? `${currencyWhole.format(value / 1000)}K` : plainText(value),
  ),
  /** `2024-03-01`. Default for dates. */
  date: defineFormat('rfm.date', plainText, 'day'),
  /** `Mar 2024` */
  monthYear: intlDateFormat('rfm.month-year', { month: 'short', year: 'numeric' }),
  /** `Mar` */
  month: intlDateFormat('rfm.month', { month: 'short' }),
  /** `2024`, `23`: digits only, as Tableau shows a year, day or hour part. */
  wholeNumber: intlNumberFormat('rfm.whole-number', { maximumFractionDigits: 0, useGrouping: false }),
  /** `Q1` for the quarter part 1. */
  quarterPart: datePartFormat('rfm.quarter-part', ['Q1', 'Q2', 'Q3', 'Q4']),
  /** `March` for the month part 3. */
  monthPart: datePartFormat('rfm.month-part', MONTHS),
  /** `Mar` for the month part 3. */
  monthPartShort: datePartFormat('rfm.month-part-short', MONTHS.map((m) => m.slice(0, 3))),
  /** `M` for the month part 3: the first letter (ICU `LLLLL`). */
  monthPartNarrow: datePartFormat('rfm.month-part-narrow', MONTHS.map((m) => m.slice(0, 1))),
  /** `March 2184` for the month-and-year key 218403. */
  monthYearPart: defineFormat('rfm.month-year-part', (value) => {
    if (typeof value !== 'number' || !Number.isInteger(value) || value < 100 || value > 999912) return plainText(value);
    const month = MONTHS[(value % 100) - 1];
    return month === undefined ? plainText(value) : `${month} ${String(Math.floor(value / 100)).padStart(4, '0')}`;
  }),
  /** `Monday` for the weekday part 2 (weeks start on Sunday, 1). */
  weekdayPart: datePartFormat('rfm.weekday-part', WEEKDAYS),
  /** `Mon` for the weekday part 2 (ICU `eee`). */
  weekdayPartShort: datePartFormat('rfm.weekday-part-short', WEEKDAYS.map((d) => d.slice(0, 3))),
  /** `M` for the weekday part 2: the first letter (ICU `eeeee`). */
  weekdayPartNarrow: datePartFormat('rfm.weekday-part-narrow', WEEKDAYS.map((d) => d.slice(0, 1))),
  /** `Week 31` for the week part 31. */
  weekPart: defineFormat('rfm.week-part', (value) => (typeof value === 'number' && Number.isInteger(value) ? `Week ${value}` : plainText(value))),
  /** `4 PM` for the hour part 16, `12 AM` for 0 (ICU `h a`). */
  hourPart12: defineFormat('rfm.hour-part-12', (value) =>
    typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= 23
      ? `${value % 12 === 0 ? 12 : value % 12} ${value < 12 ? 'AM' : 'PM'}`
      : plainText(value),
  ),
  /** `24` for the year part 2024, `05` for 2005 (ICU `yy`). */
  yearPartShort: defineFormat('rfm.year-part-short', (value) =>
    typeof value === 'number' && Number.isInteger(value) && value >= 0 ? String(value % 100).padStart(2, '0') : plainText(value),
  ),
  /** `YYYY`: Tableau's automatic form of a date truncated to its year. */
  yearDate: intlDateFormat(`${AUTOMATIC_DATE}year`, { year: 'numeric' }),
  /** `YYYY Qn`: Tableau's automatic form of a date truncated to its quarter. */
  quarterDate: defineFormat(
    `${AUTOMATIC_DATE}quarter`,
    (value) => {
      const d = value instanceof Date ? value : typeof value === 'number' ? new Date(value) : null;
      return d === null || Number.isNaN(d.getTime()) ? plainText(value) : `${d.getUTCFullYear()} Q${Math.floor(d.getUTCMonth() / 3) + 1}`;
    },
    'quarter',
  ),
  /** `Month YYYY`: Tableau's automatic form of a date truncated to its month. */
  monthDate: intlDateFormat(`${AUTOMATIC_DATE}month`, { month: 'long', year: 'numeric' }),
  /** `Month D, YYYY`: Tableau's automatic form (`en_US`) of a date truncated to its week or day. */
  dayDate: intlDateFormat(`${AUTOMATIC_DATE}day`, { month: 'long', day: 'numeric', year: 'numeric' }),
  /** `D Month YYYY`: {@link formats.dayDate} in a locale that writes the day first (`en_GB`). */
  dayDateDayFirst: intlDateFormat(`${AUTOMATIC_DATE}day-first`, { month: 'long', day: 'numeric', year: 'numeric' }, 'en-GB'),
  /** `M/D/YYYY`: Tableau's automatic form (`en_US`) of a whole date. */
  shortDate: intlDateFormat(`${AUTOMATIC_DATE}short`, { month: 'numeric', day: 'numeric', year: 'numeric' }),
  /** `DD/MM/YYYY`: {@link formats.shortDate} in a locale that writes the day first (`en_GB`). */
  shortDateDayFirst: intlDateFormat(`${AUTOMATIC_DATE}short-day-first`, { month: '2-digit', day: '2-digit', year: 'numeric' }, 'en-GB'),
  /** `M/D/YYYY h:mm:ss AM/PM`: Tableau's automatic form (`en_US`) of a whole date and time, midnight too. */
  shortDateTime: defineFormat(
    `${AUTOMATIC_DATE}short-time`,
    (value) => {
      const d = asDate(value);
      return d === null ? plainText(value) : `${d.getUTCMonth() + 1}/${d.getUTCDate()}/${d.getUTCFullYear()} ${clock(d, true)}`;
    },
    'day',
  ),
  /** `Month D, YYYY at h:mm AM/PM`: Tableau's automatic form (`en_US`) of a date and time truncated to its minute. */
  minuteDate: defineFormat(
    `${AUTOMATIC_DATE}minute`,
    (value) => {
      const d = asDate(value);
      return d === null ? plainText(value) : `${MONTHS[d.getUTCMonth()] ?? ''} ${d.getUTCDate()}, ${d.getUTCFullYear()} at ${clock(d, false)}`;
    },
    'day',
  ),
} as const;

interface NumberSection {
  /** A section with no digit placeholder: its text as is. */
  readonly literal?: string;
  readonly prefix: string;
  readonly suffix: string;
  readonly intMin: number;
  readonly decMin: number;
  readonly decMax: number;
  readonly grouping: boolean;
  /** Trailing commas: each divides by 1,000. */
  readonly scale: number;
  /** `%` signs: each multiplies by 100. */
  readonly percent: number;
  /** Literals among the whole-number placeholders, each with the number of placeholders to its right. */
  readonly inner: readonly { readonly text: string; readonly right: number }[];
}

type NumberToken = { readonly t: '#' | '0' | ',' | '.' | '%' } | { readonly t: 'lit'; readonly v: string };

function tokenText(t: NumberToken): string {
  return t.t === 'lit' ? t.v : t.t;
}

/**
 * Tableau's standard currency format (`C` and a Windows locale id, then `%` and nothing else), as
 * its tooltips and summary data write it, by locale id: en-US `$4,321.46`, ko-KR `₩31,235`.
 */
const STANDARD_CURRENCY: Readonly<Record<string, string>> = { '1033': '"$"#,##0.00', '1042': '"₩"#,##0' };

/** The locale id of a standard currency format (`C1033%`), or undefined for any other format. */
function standardCurrencyLocale(pattern: string): string | undefined {
  return /^C(\d+)%$/.exec(pattern)?.[1];
}

/** Splits a Tableau number format into its `;` sections, past the kind prefix (`c`, `n`, `p`, `C1033`, `*`) and a `!locale!`. */
function numberSections(pattern: string): NumberSection[] {
  const kind = /^(?:[CN]\d+|[cpnNC*S])/.exec(pattern);
  let body = kind ? pattern.slice(kind[0].length) : pattern;
  const locale = /^![A-Za-z_]+!/.exec(body);
  if (locale) body = body.slice(locale[0].length);
  const sections: NumberToken[][] = [];
  let current: NumberToken[] = [];
  let lit = '';
  const flush = (): void => {
    if (lit) current.push({ t: 'lit', v: lit });
    lit = '';
  };
  for (let i = 0; i < body.length; i++) {
    const ch = body.charAt(i);
    if (ch === '"') {
      const end = body.indexOf('"', i + 1);
      lit += body.slice(i + 1, end < 0 ? undefined : end);
      i = end < 0 ? body.length : end;
    } else if (ch === '\\') {
      lit += body.charAt(i + 1);
      i++;
    } else if (ch === ';') {
      flush();
      sections.push(current);
      current = [];
    } else if (ch === '#' || ch === '0' || ch === ',' || ch === '.' || ch === '%') {
      flush();
      current.push({ t: ch });
    } else lit += ch;
  }
  flush();
  sections.push(current);
  return sections.map(numberSection);
}

function numberSection(tokens: readonly NumberToken[]): NumberSection {
  const isDigit = (t: NumberToken | undefined): boolean => t !== undefined && (t.t === '#' || t.t === '0');
  const first = tokens.findIndex(isDigit);
  const none = { prefix: '', suffix: '', intMin: 0, decMin: 0, decMax: 0, grouping: false, scale: 0, percent: 0, inner: [] };
  if (first < 0) return { ...none, literal: tokens.map(tokenText).join('') };
  let last = tokens.length - 1;
  while (!isDigit(tokens[last])) last--;
  const point = tokens.findIndex((t, i) => i > first && i < last && t.t === '.');
  const intEnd = point < 0 ? last : point;
  const inner: { text: string; right: number }[] = [];
  let intMin = 0;
  let decMin = 0;
  let decMax = 0;
  let grouping = false;
  let scale = 0;
  let percent = 0;
  let inDecimals = false;
  let sawDigit = false;
  let commas = 0;
  const prefix: string[] = [];
  const suffix: string[] = [];
  tokens.forEach((t, i) => {
    if (i < first) {
      if (t.t === '%') percent++;
      prefix.push(tokenText(t));
    } else if (i <= last) {
      if (t.t === '.') {
        scale += commas;
        commas = 0;
        inDecimals = true;
      } else if (t.t === ',') {
        if (!inDecimals) commas++;
      } else if (t.t === '#' || t.t === '0') {
        if (commas > 0 && sawDigit && !inDecimals) grouping = true;
        commas = 0;
        sawDigit = true;
        if (inDecimals) {
          decMax++;
          if (t.t === '0') decMin = decMax;
        } else if (t.t === '0') intMin++;
      } else if (t.t === 'lit' && i < intEnd) {
        // A literal among the whole-number placeholders keeps its place counted from the right
        // (`#,-##0,K` writes a negative amount with its sign and scale suffix), and leaves the grouping and scaling commas around it.
        const right = tokens.slice(i + 1, intEnd + 1).filter(isDigit).length;
        const previous = inner[inner.length - 1];
        if (previous !== undefined && previous.right === right) inner[inner.length - 1] = { text: previous.text + t.v, right };
        else inner.push({ text: t.v, right });
      } else {
        if (t.t === '%') percent++;
        suffix.push(tokenText(t));
      }
    } else if (t.t === ',' && suffix.length === 0) commas++;
    else if (!(t.t === '.' && suffix.length === 0)) {
      if (t.t === '%') percent++;
      suffix.push(tokenText(t));
    }
  });
  scale += commas;
  return { prefix: prefix.join(''), suffix: suffix.join(''), intMin, decMin, decMax, grouping, scale, percent, inner };
}

/** Whole-number digits with the grouping commas and a section's literals among the placeholders. */
function placeDigits(int: string, s: NumberSection): string {
  if (!s.grouping && s.inner.length === 0) return int;
  const out: string[] = [];
  for (let k = 0; k <= int.length; k++) {
    // k digits are placed (right to left); a literal goes where k placeholders lie to its right,
    // and every literal beyond the digits goes to their left, in its order.
    for (const lit of [...s.inner].reverse()) if (lit.right === k || (k === int.length && lit.right > k)) out.push(lit.text);
    if (k === int.length) break;
    if (s.grouping && k > 0 && k % 3 === 0) out.push(',');
    out.push(int.charAt(int.length - 1 - k));
  }
  return out.reverse().join('');
}

/** Opt-in precision for a number pattern; the default keeps the original rounding. */
export type NumberPatternOptions = { readonly precision?: 'whole' | 'fixed' | 'double' };

function exactDigits(value: number | bigint, s: NumberSection, precision: NumberPatternOptions['precision']): string | undefined {
  if (precision === undefined || (precision === 'whole' && typeof value === 'number' && !Number.isSafeInteger(value))) return undefined;
  const abs = typeof value === 'bigint' ? (value < 0n ? -value : value) : Math.abs(value);
  const decimal = precision === 'double' && typeof abs === 'number' ? abs.toPrecision(15) : String(abs);
  const [mantissa = '', exponent = '0'] = decimal.split('e');
  const [whole = '', fraction = ''] = mantissa.split('.');
  const shift = Number(exponent) - fraction.length + s.decMax + 2 * s.percent - 3 * s.scale;
  const scaled = BigInt(whole + fraction) * 10n ** BigInt(Math.max(0, shift));
  const divisor = 10n ** BigInt(Math.max(0, -shift));
  if (precision === 'whole' && scaled < 1_000_000_000_000_000n * divisor) return undefined;
  const digits = ((scaled + divisor / 2n) / divisor).toString().padStart(s.decMax + 1, '0');
  const point = digits.length - s.decMax;
  return s.decMax === 0 ? digits : `${digits.slice(0, point)}.${digits.slice(point)}`;
}

function sectionDigits(n: number, s: NumberSection, value: number | bigint, precision: NumberPatternOptions['precision']): { text: string; zero: boolean } {
  const pow = 10 ** s.decMax;
  const exact = precision === 'fixed' || precision === 'double' || typeof value === 'bigint' || n * pow >= 999_999_999_999_999
    ? exactDigits(value, s, precision) : undefined;
  // toPrecision(15) drops the binary noise of the multiplication (1.005 * 100 = 100.49999…).
  const rounded = exact === undefined ? Math.round(Number((n * pow).toPrecision(15))) / pow : undefined;
  const [whole = '', fraction = ''] = (exact ?? Math.abs(rounded ?? 0).toFixed(s.decMax)).split('.');
  let int = whole;
  let dec = fraction;
  while (dec.length > s.decMin && dec.endsWith('0')) dec = dec.slice(0, -1);
  if (int === '0' && s.intMin === 0) int = '';
  if (int.length < s.intMin) int = int.padStart(s.intMin, '0');
  int = placeDigits(int, s);
  return { text: int + (dec ? `.${dec}` : ''), zero: exact === undefined ? rounded === 0 : Number(exact) === 0 };
}

/**
 * Tableau's number format string as a function, in Tableau's (en-US) rendering: sections for
 * positive, negative and zero values separated by `;` (a negative section is given the absolute
 * value; a value written as zero at its section's precision, whatever its sign, takes the zero
 * section, or else the positive one: `+0.0%;-0.0%;=` writes a negative value that rounds to zero as `=`), quoted and
 * `\`-escaped literals, `#` and `0` placeholders, grouping by a `,` between
 * placeholders, a `,` after the last placeholder dividing by 1,000, `%` multiplying by 100, a
 * literal among the whole-number placeholders written where it stands counted from the right (and
 * before the digits when they do not reach it: `#,-##0,K` writes a negative amount with its sign and scale suffix), and the
 * kind prefix (`c`, `n`, `p`, `C1033`, `*`) and `!locale!` ignored. A standard currency format
 * (`C1033%`, the kind prefix with no pattern after it) is written as Tableau writes that locale's
 * currency (`$4,321.46`), and as {@link formats.number} for a locale whose currency is not
 * known; a standard number format (`N`) is written as {@link formats.number}. Values that are not
 * finite numbers are written by {@link plainText}.
 */
export function tableauNumber(pattern: string, options?: NumberPatternOptions): (value: unknown) => string {
  const precision = options?.precision;
  const currency = standardCurrencyLocale(pattern);
  if (currency !== undefined) {
    const known = STANDARD_CURRENCY[currency];
    return known === undefined ? (input) => formats.number.format(input) : tableauNumber(known, options);
  }
  // A standard number format (`N`, the kind prefix with no pattern after it) is written as the
  // library's number format: Tableau writes its whole numbers grouped (`1,810`), as that does.
  if (pattern.trim() === 'N') return (input) => formats.number.format(input);
  // A bare `*` (a custom format with no pattern) writes a whole number without grouping, as
  // Tableau writes such an integer parameter (`2023`); other values are written as with no format.
  if (pattern.trim() === '*') {
    return (input) => {
      const value = typeof input === 'bigint' ? Number(input) : input;
      return typeof value === 'number' && Number.isInteger(value) ? String(value) : formats.number.format(input);
    };
  }
  const sections = numberSections(pattern);
  const positive = sections[0] as NumberSection;
  const negative = sections.length > 1 ? sections[1] : undefined;
  const zero = sections.length > 2 ? sections[2] : undefined;
  return (input) => {
    if (typeof input !== 'bigint' && (typeof input !== 'number' || !Number.isFinite(input))) return plainText(input);
    const value = Number(input);
    if (!Number.isFinite(value) && precision === undefined) return plainText(input);
    const digits = (s: NumberSection): { text: string; zero: boolean } =>
      sectionDigits((Math.abs(value) * 100 ** s.percent) / 1000 ** s.scale, s, input, precision);
    const write = (s: NumberSection, d: { text: string }, sign: string): string => s.literal ?? `${sign}${s.prefix}${d.text}${s.suffix}`;
    const explicitNegative = value < 0 && negative !== undefined;
    const s = explicitNegative && negative ? negative : positive;
    if (s.literal !== undefined && value !== 0) return s.literal;
    const d = s.literal === undefined ? digits(s) : { text: '', zero: true };
    // A value written as zero takes the zero section, or else the positive one, whatever its sign.
    if (value === 0 || d.zero) {
      const z = zero ?? positive;
      return write(z, z === s ? d : z.literal === undefined ? digits(z) : d, '');
    }
    return write(s, d, value < 0 && !explicitNegative ? '-' : '');
  };
}

const tableauFormats = new Map<string, Formatter>();

/** The format id of a Tableau number format: `tableau:` and the pattern with every character but letters and digits written `_<hex>.`. */
export function tableauFormatId(pattern: string): string {
  return `tableau:${formatIdText(pattern)}`;
}

/** Escape text for a format id. */
export function formatIdText(text: string): string {
  return Array.from(text, (ch) => (/[A-Za-z0-9]/.test(ch) ? ch : `_${(ch.codePointAt(0) ?? 0).toString(16)}.`)).join('');
}

/** A {@link Formatter} for a Tableau number format string; see {@link tableauNumber}. One per pattern and precision. */
export function tableauFormat(pattern: string, options?: NumberPatternOptions): Formatter {
  const id = options?.precision === undefined ? tableauFormatId(pattern) : `tableau-${options.precision}:${formatIdText(pattern)}`;
  let format = tableauFormats.get(id);
  if (format === undefined) {
    format = defineFormat(id, tableauNumber(pattern, options));
    tableauFormats.set(id, format);
  }
  return format;
}

type DateToken = { readonly lit: string } | { readonly sym: string; readonly n: number };

/**
 * Splits a Tableau date format into literals and symbol runs. `*` (Tableau's mark of a custom
 * format) and a `!locale!` are skipped. A custom format's symbols are case-insensitive; an `i`
 * format is an ICU pattern, whose case matters (`M` month, `m` minute) and whose literals are
 * quoted with `'`.
 */
function dateTokens(pattern: string): { readonly icu: boolean; readonly tokens: DateToken[] } {
  const icu = pattern.startsWith('i');
  let body = pattern.startsWith('*') || icu ? pattern.slice(1) : pattern;
  const locale = /^\s*![A-Za-z_]+!\s?/.exec(body);
  if (locale) body = body.slice(locale[0].length);
  const tokens: DateToken[] = [];
  const lit = (v: string): void => {
    const last = tokens[tokens.length - 1];
    if (last !== undefined && 'lit' in last) tokens[tokens.length - 1] = { lit: last.lit + v };
    else tokens.push({ lit: v });
  };
  const symbols = icu ? /[yMLdEecQqHhKkmsSaw]/ : /[dmyqwhnsaotc]/i;
  for (let i = 0; i < body.length; i++) {
    const ch = body.charAt(i);
    if (!icu && ch === '"') {
      let j = i + 1;
      let text = '';
      while (j < body.length && body.charAt(j) !== '"') {
        if (body.charAt(j) === '\\' && j + 1 < body.length) j++;
        text += body.charAt(j);
        j++;
      }
      lit(text);
      i = j;
    } else if (icu && ch === "'") {
      const end = body.indexOf("'", i + 1);
      lit(end === i + 1 ? "'" : body.slice(i + 1, end < 0 ? undefined : end));
      i = end < 0 ? body.length : end;
    } else if (ch === '\\') {
      lit(body.charAt(i + 1));
      i++;
    } else if (!icu && /^(AM\/PM|am\/pm|A\/P|a\/p)/.test(body.slice(i))) {
      const m = /^(AM\/PM|am\/pm|A\/P|a\/p)/.exec(body.slice(i))?.[0] ?? '';
      tokens.push({ sym: m, n: 1 });
      i += m.length - 1;
    } else if (!icu && /^ampm/i.test(body.slice(i))) {
      tokens.push({ sym: 'AM/PM', n: 1 });
      i += 3;
    } else if (symbols.test(ch)) {
      let j = i;
      while (j < body.length && (icu ? body.charAt(j) === ch : body.charAt(j).toLowerCase() === ch.toLowerCase())) j++;
      tokens.push({ sym: icu ? ch : ch.toLowerCase(), n: j - i });
      i = j - 1;
    } else lit(ch);
  }
  return { icu, tokens };
}

const pad2 = (n: number): string => String(n).padStart(2, '0');

/** The 1-based week of the year, weeks starting on Sunday and the first holding January 1 (Tableau's `ww`). */
function weekOfYear(d: Date): number {
  const jan1 = Date.UTC(d.getUTCFullYear(), 0, 1);
  const day = Math.floor((d.getTime() - jan1) / 86_400_000);
  return Math.floor((day + new Date(jan1).getUTCDay()) / 7) + 1;
}

function dayOfYear(d: Date): number {
  return Math.floor((Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate()) - Date.UTC(d.getUTCFullYear(), 0, 1)) / 86_400_000) + 1;
}

/**
 * Tableau's date format string as a function, in English (`en_US`), in UTC. A custom format
 * (Tableau writes it with a leading `*`: `*mmmm yyyy`) takes the symbols of Tableau's custom date
 * formats, in any case: `d` to `dddd` (day, weekday names), `ddddd` and `dddddd` (short and long
 * date), `m` to `mmmmm` (month, names, first letter; minutes after an hour), `q`, `y` (day of year),
 * `yy`, `yyyy`, `w` (weekday 1-7 from Sunday), `ww` (week of the year), `h`, `hh`, `n`, `nn`, `s`,
 * `ss`, AM/PM forms, `"quoted"` and `\`-escaped literals; anything else is written as is. An `i`
 * format is an ICU pattern (`iLLL`, `iyy`). Values that are not dates or timestamps are written by
 * {@link plainText}.
 */
export function tableauDate(pattern: string): (value: unknown) => string {
  const { icu, tokens } = dateTokens(pattern);
  const twelve = tokens.some((t) => 'sym' in t && (t.sym.includes('/') || (icu && t.sym === 'a')));
  const write = (d: Date): string => {
    const year = d.getUTCFullYear();
    const month = d.getUTCMonth();
    const date = d.getUTCDate();
    const weekday = d.getUTCDay();
    const hours = d.getUTCHours();
    const hour12 = hours % 12 === 0 ? 12 : hours % 12;
    const monthName = (n: number): string =>
      n <= 2 ? (n === 2 ? pad2(month + 1) : String(month + 1)) : n === 3 ? (MONTHS[month] ?? '').slice(0, 3) : n === 4 ? (MONTHS[month] ?? '') : (MONTHS[month] ?? '').charAt(0);
    let afterHour = false;
    return tokens
      .map((t): string => {
        if ('lit' in t) return t.lit;
        const { sym, n } = t;
        const wasHour = afterHour;
        afterHour = sym === 'h' || sym === 'H' || sym === 'k' || sym === 'K';
        if (icu) {
          switch (sym) {
            case 'y':
              return n === 2 ? pad2(year % 100) : String(year);
            case 'M':
            case 'L':
              return monthName(n);
            case 'd':
              return n >= 2 ? pad2(date) : String(date);
            case 'E':
            case 'e':
            case 'c':
              return n >= 4 ? (WEEKDAYS[weekday] ?? '') : (WEEKDAYS[weekday] ?? '').slice(0, 3);
            case 'Q':
            case 'q':
              return n >= 3 ? `Q${Math.floor(month / 3) + 1}` : String(Math.floor(month / 3) + 1);
            case 'H':
            case 'k':
              return n >= 2 ? pad2(hours) : String(hours);
            case 'h':
            case 'K':
              return n >= 2 ? pad2(hour12) : String(hour12);
            case 'm':
              return n >= 2 ? pad2(d.getUTCMinutes()) : String(d.getUTCMinutes());
            case 's':
              return n >= 2 ? pad2(d.getUTCSeconds()) : String(d.getUTCSeconds());
            case 'S':
              return String(d.getUTCMilliseconds()).padStart(3, '0').slice(0, n);
            case 'a':
              return hours < 12 ? 'AM' : 'PM';
            case 'w':
              return String(weekOfYear(d));
            default:
              return '';
          }
        }
        switch (sym) {
          case 'd':
            if (n === 1) return String(date);
            if (n === 2) return pad2(date);
            if (n === 3) return (WEEKDAYS[weekday] ?? '').slice(0, 3);
            if (n === 4) return WEEKDAYS[weekday] ?? '';
            if (n === 5) return `${month + 1}/${date}/${pad2(year % 100)}`;
            return `${MONTHS[month] ?? ''} ${pad2(date)}, ${year}`;
          case 'a':
            return n >= 4 ? (WEEKDAYS[weekday] ?? '') : 'a'.repeat(n);
          case 'o':
            return n >= 4 ? (MONTHS[month] ?? '') : 'o'.repeat(n);
          case 'm':
            if (wasHour && n <= 2) return n === 2 ? pad2(d.getUTCMinutes()) : String(d.getUTCMinutes());
            return monthName(Math.min(n, 5));
          case 'y':
            return n === 1 ? String(dayOfYear(d)) : n === 2 ? pad2(year % 100) : String(year);
          case 'q':
            return String(Math.floor(month / 3) + 1);
          case 'w':
            return n === 1 ? String(weekday + 1) : String(weekOfYear(d));
          case 'h':
            return n >= 2 ? pad2(twelve ? hour12 : hours) : String(twelve ? hour12 : hours);
          case 'n':
            return n >= 2 ? pad2(d.getUTCMinutes()) : String(d.getUTCMinutes());
          case 's':
            return n >= 2 ? pad2(d.getUTCSeconds()) : String(d.getUTCSeconds());
          case 'AM/PM':
            return hours < 12 ? 'AM' : 'PM';
          case 'am/pm':
            return hours < 12 ? 'am' : 'pm';
          case 'A/P':
            return hours < 12 ? 'A' : 'P';
          case 'a/p':
            return hours < 12 ? 'a' : 'p';
          case 't':
            return n >= 5 ? `${hours}:${pad2(d.getUTCMinutes())}:${pad2(d.getUTCSeconds())}` : 't'.repeat(n);
          case 'c':
            return `${month + 1}/${date}/${pad2(year % 100)}`;
          default:
            return '';
        }
      })
      .join('');
  };
  return (value) => {
    const d = value instanceof Date ? value : typeof value === 'number' ? new Date(value) : null;
    return d === null || Number.isNaN(d.getTime()) ? plainText(value) : write(d);
  };
}

/** The finest calendar unit a Tableau date format shows, if any. */
function tableauDateUnit(pattern: string): DateUnit | undefined {
  const { icu, tokens } = dateTokens(pattern);
  const syms = tokens.flatMap((t) => ('sym' in t ? [t] : []));
  const has = (test: (t: { sym: string; n: number }) => boolean): boolean => syms.some(test);
  if (has((t) => (icu ? t.sym === 'd' || t.sym === 'E' : t.sym === 'd' || t.sym === 'c' || (t.sym === 'y' && t.n === 1) || (t.sym === 'w' && t.n === 1)))) return 'day';
  if (has((t) => (icu ? t.sym === 'w' : t.sym === 'w'))) return 'week';
  if (has((t) => (icu ? t.sym === 'M' || t.sym === 'L' : t.sym === 'm' || t.sym === 'o'))) return 'month';
  if (has((t) => t.sym === 'q' || t.sym === 'Q')) return 'quarter';
  if (has((t) => t.sym === 'y')) return 'year';
  return undefined;
}

const tableauDateFormats = new Map<string, Formatter>();

/**
 * A {@link Formatter} for a Tableau date format string (`*mmmm yyyy`); see {@link tableauDate}. One
 * per pattern; its id is `tableau-date:` and the pattern written as in {@link tableauFormatId}.
 */
export function tableauDateFormat(pattern: string): Formatter {
  let format = tableauDateFormats.get(pattern);
  if (format === undefined) {
    format = defineFormat(`tableau-date:${tableauFormatId(pattern).slice('tableau:'.length)}`, tableauDate(pattern), tableauDateUnit(pattern));
    tableauDateFormats.set(pattern, format);
  }
  return format;
}

/** The key of a member under which {@link aliasFormat} finds its label: the string, the number or boolean as a string, a date's ISO timestamp, and the empty string for null. */
function aliasKey(value: unknown): string {
  if (value === null || value === undefined) return '';
  if (value instanceof Date) return Number.isNaN(value.getTime()) ? '' : value.toISOString();
  if (typeof value === 'string') return value;
  if (typeof value === 'number' || typeof value === 'boolean' || typeof value === 'bigint') return String(value);
  return JSON.stringify(value) ?? '';
}

/** FNV-1a over the UTF-16 code units of `text`, from `seed`, as 8 hex digits. */
export function fnv1a(text: string, seed: number): string {
  let h = seed >>> 0;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 0x01000193) >>> 0;
  return h.toString(16).padStart(8, '0');
}

/** The start of the id of every {@link aliasFormat}. */
export const ALIAS_FORMAT = 'rfm.alias.';

/**
 * A field's members shown by the aliases the workbook gives them (`[member, label]`, the member
 * keyed as a date's ISO timestamp, a number as its digits, null as the empty string); any other
 * member in `base`. One formatter per list and base: the id is a hash of both.
 */
export function aliasFormat(aliases: readonly (readonly [string, string])[], base: Formatter): Formatter {
  const text = JSON.stringify([aliases, base.id]);
  const id = `${ALIAS_FORMAT}${fnv1a(text, 0x811c9dc5)}${fnv1a(text, 0x01000193)}`;
  const labels = new Map(aliases);
  return defineFormat(
    id,
    (value) => {
      const key = aliasKey(value);
      // A boolean the model holds as text ("True") is keyed as Tableau keys booleans ("true").
      const label = labels.get(key) ?? (/^(true|false)$/i.test(key) ? labels.get(key.toLowerCase()) : undefined);
      return label ?? base.format(value);
    },
    base.unit,
  );
}

/** The format used when neither the use site nor the field gives one: text, number or date as above. */
export function defaultFormat(type: 'string' | 'number' | 'date'): Formatter {
  return type === 'number' ? formats.number : type === 'date' ? formats.date : formats.text;
}

const fixedFormats = new Map<string, Formatter>();

/**
 * Tableau's automatic format for a measure's values in tooltips and labels, read from its rendered
 * views: whole numbers without decimals; otherwise a fixed number of decimals that shrinks as the
 * values' range grows, `max(0, 3 - floor(log10(max - min)))` (a range of 0.5 shows `0.1234`, of
 * 500 shows `118.4`), with grouping. Whole values of a field Tableau types as real take the decimals of
 * their range all the same (an average of whole numbers over a range of 221 shows `334.0`).
 * Values with no range (one value, or all equal) take the decimals of their magnitude instead,
 * `max(0, 3 - floor(log10(|v|)))` (`1` shows `1.000`, `0.15` shows `0.1500`, `12345.67` shows
 * `12,346`), and zero shows `0`. A value is rounded from its first 15 significant digits, half away
 * from zero, as Tableau rounds it. `undefined` when there are no values.
 */
export function automaticNumberFormat(values: readonly number[], real = false): Formatter | undefined {
  const finite = values.filter((v) => Number.isFinite(v));
  if (finite.length === 0) return undefined;
  if (!real && finite.every((v) => Number.isInteger(v))) return formats.integer;
  const decimals = automaticDecimals(finite);
  return decimals === undefined ? formats.integer : fixedFormat(decimals, '');
}

/**
 * Tableau's automatic format for a percent quick table calculation (of total, difference, value or
 * percentile) in tooltips, read from 375 hovered values of 12 public workbooks: the rule of
 * {@link automaticNumberFormat} applied to the values as percentages, with `%` (values ranging
 * over hundreds of points show `421.4%`, over tens `61.24%`, over a few `2.450%`; a lone
 * `0.67%` shows `0.6700%`). `undefined` when there are no values, or they are all zero (not measured).
 */
export function automaticPercentFormat(values: readonly number[]): Formatter | undefined {
  const finite = values.filter((v) => Number.isFinite(v)).map((v) => v * 100);
  if (finite.length === 0) return undefined;
  const decimals = automaticDecimals(finite);
  return decimals === undefined ? undefined : fixedFormat(decimals, '%');
}

/** The decimals of the automatic rule for finite values: of their range, else of the lone magnitude; `undefined` for all zero. */
function automaticDecimals(finite: readonly number[]): number | undefined {
  let maximum = -Infinity;
  let minimum = Infinity;
  for (const n of finite) {
    maximum = Math.max(maximum, n);
    minimum = Math.min(minimum, n);
  }
  const range = maximum - minimum;
  const span = range > 0 ? range : Math.abs(finite[0]!);
  if (span === 0) return undefined;
  return Math.min(20, Math.max(0, 3 - Math.floor(Math.log10(span))));
}

/** A number with a fixed count of decimals, grouped, rounded as Tableau rounds; a percent (`suffix` `%`) is the value times 100. */
function fixedFormat(decimals: number, suffix: '' | '%'): Formatter {
  const key = `${decimals}${suffix}`;
  let format = fixedFormats.get(key);
  if (format === undefined) {
    const nf = new Intl.NumberFormat('en-US', { minimumFractionDigits: decimals, maximumFractionDigits: decimals });
    const pow = 10 ** decimals;
    const scale = suffix === '%' ? 100 : 1;
    format = defineFormat(suffix === '%' ? `rfm.percent-fixed-${decimals}` : `rfm.fixed-${decimals}`, (value) => {
      if (typeof value !== 'number' || !Number.isFinite(value)) return plainText(value);
      // Tableau rounds the value's first 15 digits, half away from zero (a value just below halfway rounds up
      // at two decimals), where Intl rounds the shortest decimal that reads back as the double (the same value rounds down).
      const rounded = Math.round(Number((Math.abs(value) * scale * pow).toPrecision(15))) / pow;
      return `${nf.format(value < 0 ? -rounded : rounded)}${suffix}`;
    });
    fixedFormats.set(key, format);
  }
  return format;
}

/** The step d3 (and so Vega) puts between the ticks of a linear scale over `[start, stop]` for `count` ticks. */
export function tickStep(start: number, stop: number, count: number): number {
  const step = Math.abs(stop - start) / Math.max(1, count);
  if (!(step > 0) || !Number.isFinite(step)) return 0;
  const power = Math.floor(Math.log10(step));
  const error = step / 10 ** power;
  const factor = error >= Math.sqrt(50) ? 10 : error >= Math.sqrt(10) ? 5 : error >= Math.sqrt(2) ? 2 : 1;
  return factor * 10 ** power;
}

/** The fewest pixels Tableau puts between two ticks of an automatic number axis; see {@link automaticTickStep}. */
export const TICK_SPACING = 40;
/** The share of the data's extent Tableau adds at each end of an automatic number axis. */
export const DOMAIN_PADDING = 0.05;

/** The fewest intervals Tableau leaves on a short automatic date axis, however close that puts its ticks. */
export const MIN_TICK_INTERVALS = 3;
/** The fewest ticks Tableau labels on a short automatic number axis, however close that puts them. */
export const MIN_TICKS = 3;

/**
 * The pixels Tableau keeps between the widest tick labels of a horizontal number axis, beyond their
 * width; see {@link automaticTickStep}.
 */
export const TICK_LABEL_GAP = 10;
/** The size of Tableau's tick labels in pixels (9 points), at which {@link tickLabelWidth} measures. */
const TICK_LABEL_PX = 12;
/** Advance widths of a tick label's characters, in ems of a sans-serif face; a digit otherwise. */
const GLYPH_EM: Readonly<Record<string, number>> = { '.': 0.27, ',': 0.27, ' ': 0.27, '-': 0.33, '(': 0.33, ')': 0.33, K: 0.62, B: 0.62, M: 0.8, '%': 0.85 };

/** The width in pixels Tableau's tick label `text` takes, estimated from its characters. */
export function tickLabelWidth(text: string): number {
  let ems = 0;
  for (const c of text) ems += GLYPH_EM[c] ?? 0.56;
  return ems * TICK_LABEL_PX;
}

/** What {@link automaticTickStep} knows of an axis's labels. */
export interface TickLabels {
  /** The axis's own format; omitted for Tableau's automatic labels, which follow the step. */
  readonly format?: ((value: number) => string) | undefined;
  /** The labels sit side by side along the axis (a horizontal axis), so their width counts. */
  readonly horizontal?: boolean | undefined;
  /** With no format of the axis's own, the automatic labels are percentages ({@link automaticPercentTickLabel}). */
  readonly percent?: boolean | undefined;
}

/**
 * The step Tableau puts between the ticks of an automatic number axis `length` pixels long over
 * `domain`, read from the number axes of its rendered views: the smallest 1-2-5 step (1, 2, 5, 10,
 * 20, …) whose interval is at least {@link TICK_SPACING} pixels and, on a horizontal axis, at least
 * the widest label plus {@link TICK_LABEL_GAP}; or, where that step leaves fewer than
 * {@link MIN_TICKS} of its multiples in the domain, the next finer 1-2-5 step that does, so that a
 * short axis keeps its ticks. With a format of the axis's own, the step is never so fine that two
 * neighbouring ticks read the same (a whole-number format ticks at 1 or more, `0K` at 1,000 or
 * more). The domain is the data's extent widened by {@link DOMAIN_PADDING} at each end, not rounded
 * to the step.
 */
export function automaticTickStep(domain: readonly number[], length: number, labels: TickLabels = {}): number {
  const span = domain.length >= 2 ? Math.abs((domain.at(-1) ?? 0) - (domain[0] ?? 0)) : 0;
  const least = (span * TICK_SPACING) / Math.max(1, length);
  if (!(least > 0) || !Number.isFinite(least)) return 0;
  let power = 10 ** Math.floor(Math.log10(least));
  const error = least / power;
  let factor = error <= 1 + 1e-9 ? 1 : error <= 2 + 1e-9 ? 2 : error <= 5 + 1e-9 ? 5 : 10;
  const lo = Math.min(...domain);
  const hi = Math.max(...domain);
  const multiples = (step: number): number => Math.floor(hi / step + 1e-9) - Math.ceil(lo / step - 1e-9) + 1;
  const coarser = (): void => {
    if (factor === 10) {
      factor = 2;
      power *= 10;
    } else factor = factor === 5 ? 10 : factor === 2 ? 5 : 2;
  };
  const texts = (step: number): string[] => {
    const format = labels.format;
    const automatic = labels.percent ? automaticPercentTickLabel : automaticTickLabel;
    return tickValues(domain, step).map((v) => (format ? format(v) : automatic(v, step)));
  };
  if (labels.horizontal) {
    for (let i = 0; i < 12; i += 1) {
      const step = factor * power;
      const widest = Math.max(0, ...texts(step).map(tickLabelWidth));
      if ((step * length) / span >= widest + TICK_LABEL_GAP - 1e-9) break;
      coarser();
    }
  }
  for (let i = 0; i < 6 && multiples(factor * power) < MIN_TICKS; i += 1) {
    if (factor === 1) {
      factor = 5;
      power /= 10;
    } else factor = factor === 10 ? 5 : factor === 5 ? 2 : 1;
  }
  if (labels.format) {
    for (let i = 0; i < 12; i += 1) {
      const t = texts(factor * power);
      if (t.every((text, k) => k === 0 || text !== t[k - 1])) break;
      coarser();
    }
  }
  return factor * power;
}

/**
 * The tick count that makes Vega (d3's {@link tickStep}) draw {@link automaticTickStep}'s step: the
 * span over the step, whose ratio to the step is then exactly 1, 2 or 5.
 */
export function automaticTickCount(domain: readonly number[], length: number, labels: TickLabels = {}): number {
  const step = automaticTickStep(domain, length, labels);
  const span = domain.length >= 2 ? Math.abs((domain.at(-1) ?? 0) - (domain[0] ?? 0)) : 0;
  return step > 0 ? span / step : 1;
}

/**
 * Vega expression function of {@link automaticTickCount}: `rfmTickCount(domain, length, format,
 * horizontal)`, `format` the axis's format id ({@link AUTOMATIC_TICKS} for Tableau's automatic labels).
 */
export const TICK_COUNT_FUNCTION = 'rfmTickCount';

/** Vega expression function of a fixed tick spacing: `rfmTickValues(domain, step, origin)`. */
export const TICK_VALUES_FUNCTION = 'rfmTickValues';
/** What a compiled spec writes for the axis's own domain in {@link TICK_VALUES_FUNCTION}; the renderer names the scale. */
export const TICK_DOMAIN = 'rfmDomain';
/** What a compiled spec writes for the place across its pane of the mark a label belongs to; the renderer names the scale. */
export const MARK_X = 'rfmMarkX';

/** The values `origin + k * step` within `domain` (either order), at most 1000 of them. */
export function tickValues(domain: readonly number[], step: number, origin = 0): number[] {
  const lo = Math.min(...domain);
  const hi = Math.max(...domain);
  if (!(step > 0) || !Number.isFinite(lo) || !Number.isFinite(hi)) return [];
  const eps = step * 1e-9;
  const first = Math.ceil((lo - origin - eps) / step);
  const out: number[] = [];
  for (let k = first; out.length < 1000; k += 1) {
    const v = origin + k * step;
    if (v > hi + eps) break;
    // Snap to the step's own decimals so that 0.1 * 3 reads 0.3.
    out.push(Number(v.toPrecision(12)));
  }
  return out;
}

const TICK_UNITS: readonly (readonly [number, string])[] = [
  [1e9, 'B'],
  [1e6, 'M'],
  [1e3, 'K'],
];

/**
 * Tableau's automatic format for the tick labels of a number axis, read from 620 tick labels of its
 * rendered views: with ticks a thousand or more apart, in thousands (`0K`, `200K`, `-6K`); closer,
 * as plain digits without grouping (`0`, `500`, `1000`), with as many decimals as the step needs.
 * Millions and billions (`M`, `B`) follow the same rule by assumption: no view in the evidence has
 * ticks a million apart.
 */
export function automaticTickLabel(value: unknown, step: number): string {
  if (typeof value !== 'number' || !Number.isFinite(value)) return plainText(value);
  const [unit, suffix] = TICK_UNITS.find(([u]) => step >= u) ?? [1, ''];
  const scaled = step / unit;
  let decimals = 0;
  while (decimals < 20 && Math.abs(scaled * 10 ** decimals - Math.round(scaled * 10 ** decimals)) > 1e-9) decimals++;
  const text = (Math.abs(value) / unit).toFixed(decimals);
  return `${value < 0 && Number(text) !== 0 ? '-' : ''}${text}${suffix}`;
}

/** Marks an axis for Tableau's automatic tick labels; outside an axis, plain digits. */
export const automaticTicks = defineFormat(AUTOMATIC_TICKS, (value) => automaticTickLabel(value, 0));

/**
 * Tableau's automatic tick label on the axis of a percent quick table calculation the worksheet does
 * not format, read from 8 such axes of 2 public workbooks (steps of 5%, 10% and 20%, up to 105%):
 * the value as a percentage, with as many decimals as the step in percent needs (`0%`, `5%`, `105%`;
 * by the same rule, not in the evidence, a step of 0.5% gives `2.5%`, `3.0%`), an ASCII hyphen for
 * negatives. A value over 1 is written the same way (`250%`). Never in thousands: no axis in the
 * evidence ticks 1,000% apart, and Tableau's percentage format has no units, so the digits stand
 * alone (`2000%`), by assumption.
 */
export function automaticPercentTickLabel(value: unknown, step: number): string {
  if (typeof value !== 'number' || !Number.isFinite(value)) return plainText(value);
  const scaled = Number((step * 100).toPrecision(12));
  let decimals = 0;
  while (decimals < 20 && Math.abs(scaled * 10 ** decimals - Math.round(scaled * 10 ** decimals)) > 1e-9) decimals++;
  const text = Math.abs(Number((value * 100).toPrecision(12))).toFixed(decimals);
  return `${value < 0 && Number(text) !== 0 ? '-' : ''}${text}%`;
}

/** Marks an axis for Tableau's automatic percent tick labels; outside an axis, whole percentages. */
export const automaticPercentTicks = defineFormat(AUTOMATIC_PERCENT_TICKS, (value) => automaticPercentTickLabel(value, 0));

/** A step between the ticks of an automatic date axis: `count` calendar `unit`s. */
export interface DateTickStep {
  readonly unit: 'day' | 'week' | 'month' | 'year';
  readonly count: number;
}

/** The steps Tableau chooses among for an automatic date axis, finest first. */
const DATE_TICK_LADDER: readonly DateTickStep[] = [
  { unit: 'day', count: 1 },
  { unit: 'day', count: 2 },
  { unit: 'week', count: 1 },
  { unit: 'week', count: 2 },
  { unit: 'month', count: 1 },
  { unit: 'week', count: 6 },
  { unit: 'month', count: 2 },
  { unit: 'month', count: 3 },
  { unit: 'month', count: 4 },
  { unit: 'month', count: 6 },
  ...[1, 2, 5, 10, 20, 50, 100].map((count) => ({ unit: 'year' as const, count })),
];

const DATE_STEP_DAYS: Readonly<Record<DateTickStep['unit'], number>> = { day: 1, week: 7, month: 30.44, year: 365.25 };

/** The fewest pixels Tableau puts between two ticks of an automatic date axis; see {@link automaticDateTickStep}. */
export const DATE_TICK_SPACING = 65;
/** A tick closer than this many pixels to either end of an automatic date axis has no room for its label; Tableau drops it. */
const DATE_TICK_END_MARGIN = 8;
/** Sunday 31 December 1899, from which Tableau counts steps of days and weeks. */
const DATE_TICK_EPOCH = Date.UTC(1899, 11, 31);

/** The finest step of {@link DATE_TICK_LADDER} a field truncated to `level` may tick at: a year field never ticks by month. */
function finestDateStep(level: string | undefined): number {
  const unit = level === 'year' ? 'year' : level === 'quarter' ? 'quarter' : level === 'month' ? 'month' : 'day';
  if (unit === 'year') return DATE_TICK_LADDER.findIndex((s) => s.unit === 'year');
  if (unit === 'quarter') return DATE_TICK_LADDER.findIndex((s) => s.unit === 'month' && s.count === 3);
  if (unit === 'month') return DATE_TICK_LADDER.findIndex((s) => s.unit === 'month');
  return 0;
}

/**
 * The step Tableau puts between the ticks of an automatic date axis `length` pixels long over
 * `domain` (timestamps), read from the date axes of its rendered views: the finest step of a
 * calendar ladder (1 and 2 days, 1 and 2 weeks, 1 month, 6 weeks, 2, 3, 4 and 6 months, 1, 2, 5, 10,
 * … years), no finer than the field's own `level`, whose interval is at least
 * {@link DATE_TICK_SPACING} pixels; as on a number axis, no coarser than the coarsest step that
 * leaves {@link MIN_TICK_INTERVALS} intervals.
 */
export function automaticDateTickStep(domain: readonly number[], length: number, level?: string): DateTickStep {
  const span = domain.length >= 2 ? Math.abs((domain.at(-1) ?? 0) - (domain[0] ?? 0)) : 0;
  const perDay = span > 0 ? (Math.max(1, length) * 864e5) / span : Number.POSITIVE_INFINITY;
  const ladder = DATE_TICK_LADDER.slice(finestDateStep(level));
  const days = (s: DateTickStep): number => s.count * DATE_STEP_DAYS[s.unit];
  const spaced = ladder.findIndex((s) => days(s) * perDay >= DATE_TICK_SPACING);
  const chosen = spaced < 0 ? ladder.length - 1 : spaced;
  const spanDays = span / 864e5;
  let fitting = -1;
  ladder.forEach((s, i) => {
    if (days(s) * MIN_TICK_INTERVALS <= spanDays) fitting = i;
  });
  return ladder[Math.max(0, Math.min(chosen, fitting))] as DateTickStep;
}

/**
 * The ticks of an automatic date axis (UTC timestamps), read from the same axes: steps of months
 * from the first month at or after the domain's start; steps of years on multiples of the step;
 * steps of days and weeks on multiples of the step from Tableau's first Sunday (31 December 1899).
 * Ticks too near either end for their label are left out.
 */
export function automaticDateTicks(domain: readonly number[], length: number, level?: string): number[] {
  if (domain.length < 2) return [];
  const lo = Math.min(...domain);
  const hi = Math.max(...domain);
  if (!Number.isFinite(lo) || !Number.isFinite(hi) || !(hi > lo)) return [];
  const step = automaticDateTickStep([lo, hi], length, level);
  const start = new Date(lo);
  let t: Date;
  if (step.unit === 'year') {
    const y = start.getUTCFullYear();
    const first = Date.UTC(y, 0, 1) >= lo ? y : y + 1;
    t = new Date(Date.UTC(Math.ceil(first / step.count) * step.count, 0, 1));
  } else if (step.unit === 'month') {
    const m = Date.UTC(start.getUTCFullYear(), start.getUTCMonth(), 1);
    t = new Date(m >= lo ? m : Date.UTC(start.getUTCFullYear(), start.getUTCMonth() + 1, 1));
  } else {
    // Days and weeks count from Tableau's first Sunday, 31 December 1899: six-week ticks fall on its multiples.
    const stepMs = step.count * DATE_STEP_DAYS[step.unit] * 864e5;
    t = new Date(DATE_TICK_EPOCH + Math.ceil((lo - DATE_TICK_EPOCH) / stepMs) * stepMs);
  }
  const perPixel = (hi - lo) / Math.max(1, length);
  const margin = DATE_TICK_END_MARGIN * perPixel;
  const out: number[] = [];
  while (t.getTime() <= hi && out.length < 1000) {
    const v = t.getTime();
    if (v - lo >= margin && hi - v >= margin) out.push(v);
    if (step.unit === 'year') t = new Date(Date.UTC(t.getUTCFullYear() + step.count, 0, 1));
    else if (step.unit === 'month') t = new Date(Date.UTC(t.getUTCFullYear(), t.getUTCMonth() + step.count, 1));
    else t = new Date(v + step.count * DATE_STEP_DAYS[step.unit] * 864e5);
  }
  return out;
}

const SHORT_MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/**
 * Tableau's label for a tick of an automatic date axis, by the axis's step: the year (`2020`) for
 * steps of years, month and two-digit year (`Nov 19`) for steps of months, month and day (`May 21`)
 * for steps of days and weeks.
 */
export function automaticDateTickLabel(value: unknown, step: DateTickStep): string {
  const d = value instanceof Date ? value : typeof value === 'number' ? new Date(value) : null;
  if (d === null || Number.isNaN(d.getTime())) return plainText(value);
  const month = SHORT_MONTHS[d.getUTCMonth()] ?? '';
  if (step.unit === 'year') return String(d.getUTCFullYear());
  if (step.unit === 'month') return `${month} ${String(d.getUTCFullYear() % 100).padStart(2, '0')}`;
  return `${month} ${d.getUTCDate()}`;
}

/** Vega expression function of {@link automaticDateTicks}: `rfmDateTicks(domain, length, level)`. */
export const DATE_TICKS_FUNCTION = 'rfmDateTicks';
/** Vega expression function of {@link automaticDateTickLabel}: `rfmDateTickLabel(value, domain, length, level)`. */
export const DATE_TICK_LABEL_FUNCTION = 'rfmDateTickLabel';
