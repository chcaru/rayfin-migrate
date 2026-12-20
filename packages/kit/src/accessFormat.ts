import { ExactNumber } from './exact.js';
import { defineFormat, fnv1a, formatIdText, plainText, type Formatter } from './format.js';

/** The data app input's recorded Windows regional settings. */
export interface RegionalSettings {
  readonly localeName: string;
  readonly decimal: string;
  readonly groupingSymbol: string;
  readonly grouping: string;
  readonly digits: number;
  readonly leadingZero: boolean;
  readonly negativeNumber: number;
  readonly negativeSign: string;
  readonly currencySymbol: string;
  readonly currencyPositive: number;
  readonly currencyNegative: number;
  readonly currencyDigits: number;
  readonly currencyDecimal: string;
  readonly currencyGroupingSymbol: string;
  readonly currencyGrouping: string;
  readonly dateSeparator: string;
  readonly shortDate: string;
  readonly longDate: string;
  readonly timeSeparator: string;
  readonly longTime: string;
  readonly shortTime: string;
  readonly am: string;
  readonly pm: string;
  readonly months: readonly string[];
  readonly monthsShort: readonly string[];
  readonly days: readonly string[];
  readonly daysShort: readonly string[];
}

function settingsInOrder(r: RegionalSettings): RegionalSettings {
  return {
    localeName: r.localeName,
    decimal: r.decimal,
    groupingSymbol: r.groupingSymbol,
    grouping: r.grouping,
    digits: r.digits,
    leadingZero: r.leadingZero,
    negativeNumber: r.negativeNumber,
    negativeSign: r.negativeSign,
    currencySymbol: r.currencySymbol,
    currencyPositive: r.currencyPositive,
    currencyNegative: r.currencyNegative,
    currencyDigits: r.currencyDigits,
    currencyDecimal: r.currencyDecimal,
    currencyGroupingSymbol: r.currencyGroupingSymbol,
    currencyGrouping: r.currencyGrouping,
    dateSeparator: r.dateSeparator,
    shortDate: r.shortDate,
    longDate: r.longDate,
    timeSeparator: r.timeSeparator,
    longTime: r.longTime,
    shortTime: r.shortTime,
    am: r.am,
    pm: r.pm,
    months: [...r.months],
    monthsShort: [...r.monthsShort],
    days: [...r.days],
    daysShort: [...r.daysShort],
  };
}

interface Decimal {
  readonly digits: string;
  readonly scale: number;
  readonly negative: boolean;
}

interface Parts {
  readonly integer: string;
  readonly fraction: string;
}

interface RoundedNumber {
  readonly magnitude: Parts;
  readonly exponent: number;
}

const ZERO: Decimal = { digits: '0', scale: 0, negative: false };

function readDecimal(text: string): Decimal {
  const negative = text.startsWith('-');
  const [coefficient = '', exponent = '0'] = text.slice(negative ? 1 : 0).split('e');
  const [integer = '', fraction = ''] = coefficient.split('.');
  const digits = (integer + fraction).replace(/^0+/, '');
  return digits === '' ? ZERO : { digits, negative, scale: fraction.length - Number(exponent) };
}

function asDecimal(value: unknown): Decimal | undefined {
  if (value instanceof ExactNumber) return readDecimal(value.decimal);
  if (typeof value === 'number' && Number.isFinite(value)) return readDecimal(value.toPrecision(15));
  if (typeof value === 'boolean') return value ? { digits: '1', scale: 0, negative: true } : ZERO;
  return undefined;
}

function shift(decimal: Decimal, power: number): Decimal {
  return { ...decimal, scale: decimal.scale - power };
}

function parts(digits: string, places: number): Parts {
  if (places === 0) return { integer: digits, fraction: '' };
  const padded = digits.padStart(places + 1, '0');
  return { integer: padded.slice(0, -places), fraction: padded.slice(-places) };
}

/** Round the magnitude on decimal digits; its sign belongs to the unrounded input. */
function rounded(decimal: Decimal, places: number): Parts {
  const { digits, scale } = decimal;
  if (digits === '0') return parts('0', places);
  const keep = digits.length - scale + places;
  if (keep < 0) return parts('0', places);
  if (keep >= digits.length) return parts(digits + '0'.repeat(keep - digits.length), places);
  const kept = digits.slice(0, keep) || '0';
  return parts(digits.charAt(keep) >= '5' ? String(BigInt(kept) + 1n) : kept, places);
}

function isZero(magnitude: Parts): boolean {
  return magnitude.integer === '0' && !/[1-9]/.test(magnitude.fraction);
}

function groupBreaks(length: number, grouping: string): Set<number> {
  const sizes = grouping.split(';').map(Number);
  const breaks = new Set<number>();
  let last = 0;
  for (const [index, size] of sizes.entries()) {
    if (size === 0 && index === sizes.length - 1 && last > 0) {
      for (length -= last; length > 0; length -= last) breaks.add(length);
      break;
    }
    if (!Number.isInteger(size) || size < 1 || length <= size) break;
    length -= size;
    last = size;
    breaks.add(length);
  }
  return breaks;
}

function grouped(integer: string, grouping: string, symbol: string): string {
  const breaks = groupBreaks(integer.length, grouping);
  return Array.from(integer, (digit, index) => (breaks.has(index) ? symbol + digit : digit)).join('');
}

function shownParts(magnitude: Parts, integer: string, decimal: string, leadingZero = true): string {
  if (magnitude.fraction === '') return integer;
  return (integer === '0' && !leadingZero ? '' : integer) + decimal + magnitude.fraction;
}

function signed(decimal: Decimal, number: string, minus: string): string {
  return decimal.negative ? minus + number : number;
}

function standard(decimal: Decimal, regional: RegionalSettings, places: number, group: boolean): string {
  const magnitude = rounded(decimal, places);
  const whole = group ? grouped(magnitude.integer, regional.grouping, regional.groupingSymbol) : magnitude.integer;
  const n = shownParts(magnitude, whole, regional.decimal, regional.leadingZero);
  const minus = regional.negativeSign;
  if (!decimal.negative || isZero(magnitude)) return n;
  return [`(${n})`, minus + n, `${minus} ${n}`, n + minus, `${n} ${minus}`][regional.negativeNumber] ?? minus + n;
}

function currency(decimal: Decimal, regional: RegionalSettings, places: number, symbol: string): string {
  const magnitude = rounded(decimal, places);
  const whole = grouped(magnitude.integer, regional.currencyGrouping, regional.currencyGroupingSymbol);
  const n = shownParts(magnitude, whole, regional.currencyDecimal, regional.leadingZero);
  const s = symbol;
  const m = regional.negativeSign;
  if (!decimal.negative || isZero(magnitude)) return [s + n, n + s, `${s} ${n}`, `${n} ${s}`][regional.currencyPositive] ?? s + n;
  return [
    `(${s}${n})`, m + s + n, s + m + n, s + n + m, `(${n}${s})`, m + n + s, n + m + s, n + s + m,
    `${m}${n} ${s}`, `${m}${s} ${n}`, `${n} ${s}${m}`, `${s} ${n}${m}`, `${s} ${m}${n}`, `${n}${m} ${s}`,
    `(${s} ${n})`, `(${n} ${s})`,
  ][regional.currencyNegative] ?? m + s + n;
}

function exponentOf(decimal: Decimal, integerDigits: number): number {
  return decimal.digits === '0' ? 0 : decimal.digits.length - decimal.scale - integerDigits;
}

function binaryMagnitude(value: number, precision: number): Decimal {
  const absolute = Math.abs(value);
  if (precision <= 100) return readDecimal(absolute.toPrecision(precision));
  // Very wide custom mantissas need more digits than toPrecision accepts.
  const [whole = '0', fraction = ''] = absolute.toString(2).split('.');
  const digits = String(BigInt(`0b${whole}${fraction}`) * 5n ** BigInt(fraction.length));
  return { digits, scale: fraction.length, negative: false };
}

function scientificParts(decimal: Decimal, integerDigits: number, places: number, binary?: number, power = 0): RoundedNumber {
  const shifted = shift(binary === undefined ? decimal : binaryMagnitude(binary, integerDigits + places), power);
  const exponent = exponentOf(shifted, integerDigits);
  const magnitude = rounded(shift(shifted, -exponent), places);
  if (magnitude.integer === '0' || magnitude.integer.length <= integerDigits) return { magnitude, exponent };
  const adjusted = exponent + 1;
  return { magnitude: rounded(shift(shifted, -adjusted), places), exponent: adjusted };
}

function writtenExponent(exponent: number): string {
  return `E${exponent < 0 ? '-' : '+'}${String(Math.abs(exponent)).padStart(2, '0')}`;
}

function generalNumber(decimal: Decimal, regional: RegionalSettings, fromNumber: boolean): string {
  const exponent = exponentOf(decimal, 1);
  const digits = decimal.digits.replace(/0+$/, '') || '0';
  const scale = decimal.scale - (decimal.digits.length - digits.length);
  let n: string;
  if (fromNumber && (exponent >= 15 || scale > 15)) {
    const fraction = digits.slice(1);
    n = digits.charAt(0) + (fraction === '' ? '' : regional.decimal + fraction) + writtenExponent(exponent);
  } else {
    const magnitude = scale < 0 ? parts(digits + '0'.repeat(-scale), 0) : parts(digits, scale);
    const { fraction } = magnitude;
    n = magnitude.integer + (fraction === '' ? '' : regional.decimal + fraction);
  }
  return signed(decimal, n, regional.negativeSign);
}

function windowsDate(value: Date, pattern: string, regional: RegionalSettings): string {
  const date = value.getUTCDate();
  const day = value.getUTCDay();
  const month = value.getUTCMonth();
  const year = value.getUTCFullYear();
  const hour = value.getUTCHours();
  const h = hour % 12 || 12;
  const minute = value.getUTCMinutes();
  const second = value.getUTCSeconds();
  const a = hour < 12 ? regional.am : regional.pm;
  const two = (n: number): string => String(n).padStart(2, '0');
  const tokens: Readonly<Record<string, string>> = {
    d: String(date), dd: two(date), ddd: regional.daysShort[day] ?? '', dddd: regional.days[day] ?? '',
    M: String(month + 1), MM: two(month + 1), MMM: regional.monthsShort[month] ?? '', MMMM: regional.months[month] ?? '',
    y: String(year % 100), yy: two(year % 100), yyyy: String(year),
    h: String(h), hh: two(h), H: String(hour), HH: two(hour), m: String(minute), mm: two(minute),
    s: String(second), ss: two(second), t: Array.from(a)[0] ?? '', tt: a,
  };
  return pattern.replace(/''|'(?:[^']|'')*'|d{1,4}|M{1,4}|yyyy|yy?|hh?|HH?|mm?|ss?|tt?/g, (token) =>
    token === "''" ? "'" : token.startsWith("'") ? token.slice(1, -1).replaceAll("''", "'") : tokens[token] ?? token,
  );
}

function generalDate(value: Date, regional: RegionalSettings): string {
  const time = (): string => windowsDate(value, regional.longTime, regional);
  if (value.getUTCFullYear() === 1899 && value.getUTCMonth() === 11 && value.getUTCDate() === 30) return time();
  const date = windowsDate(value, regional.shortDate, regional);
  const midnight = value.getUTCHours() === 0 && value.getUTCMinutes() === 0
    && value.getUTCSeconds() === 0 && value.getUTCMilliseconds() === 0;
  return midnight ? date : `${date} ${time()}`;
}

type AccessValue = null | undefined | boolean | number | string | Date | ExactNumber;
type Write = (value: AccessValue) => string;

function isAccessValue(value: unknown): value is AccessValue {
  switch (typeof value) {
    case 'undefined':
    case 'boolean':
    case 'number':
    case 'string': return true;
    case 'object': return value === null || value instanceof Date || value instanceof ExactNumber;
    default: return false;
  }
}

function numberFormat(write: (decimal: Decimal, binary: number | undefined) => string): Write {
  return (value) => {
    const decimal = asDecimal(value);
    return decimal === undefined ? plainText(value) : write(decimal, typeof value === 'number' ? value : undefined);
  };
}

function validDate(value: unknown): value is Date {
  return value instanceof Date && !Number.isNaN(value.getTime());
}

const ACCESS_DATE_EPOCH = Date.UTC(1899, 11, 30);
const SECONDS_PER_DAY = 86_400;

function dateFromSerial(serial: number): Date | undefined {
  if (!Number.isFinite(serial)) return undefined;
  const days = Math.trunc(serial);
  // Access uses the magnitude of the fractional day even for a negative serial.
  const seconds = Math.round(Math.abs(serial - days) * SECONDS_PER_DAY);
  const date = new Date(ACCESS_DATE_EPOCH + (days * SECONDS_PER_DAY + seconds) * 1000);
  const year = date.getUTCFullYear();
  return year >= 100 && year <= 9999 ? date : undefined;
}

function dateFormat(write: (value: Date) => string): Write {
  return (value) => {
    if (validDate(value)) return write(value);
    if (value instanceof ExactNumber) {
      const date = dateFromSerial(Number(value.decimal));
      return date === undefined ? value.decimal : write(date);
    }
    if (typeof value === 'number') {
      const date = dateFromSerial(value);
      if (date !== undefined) return write(date);
    }
    return plainText(value);
  };
}

type Token =
  | { readonly kind: 'digit'; readonly required: boolean }
  | { readonly kind: 'point' | 'comma' | 'percent' }
  | { readonly kind: 'exponent'; readonly letter: string; readonly positiveSign: boolean }
  | { readonly kind: 'literal'; readonly text: string };

interface Section {
  readonly tokens: readonly Token[];
  readonly whole: readonly number[];
  readonly fraction: readonly number[];
  readonly exponent: readonly number[];
  readonly expIndex: number;
  readonly point: number;
  readonly places: number | undefined;
  readonly hiddenCommas: ReadonlySet<number>;
  readonly group: boolean;
  readonly power: number;
}

function invalidPattern(): RangeError {
  return new RangeError('accessFormat: unsupported pattern');
}

function splitSections(pattern: string): string[] {
  const sections: string[] = [];
  let start = 0;
  let quoted = false;
  for (let i = 0; i < pattern.length; i++) {
    if (pattern[i] === '\\' && !quoted) i++;
    else if (pattern[i] === '"') quoted = !quoted;
    else if (pattern[i] === ';' && !quoted) {
      sections.push(pattern.slice(start, i));
      start = i + 1;
    }
  }
  sections.push(pattern.slice(start));
  if (quoted || sections.length > 4) throw invalidPattern();
  return sections;
}

function tokensOf(section: string): Token[] {
  const chars = Array.from(section);
  const tokens: Token[] = [];
  let hasPoint = false;
  let hasExponent = false;
  for (let i = 0; i < chars.length; i++) {
    const c = chars[i] ?? '';
    const next = chars[i + 1];
    if (c === '0' || c === '#') tokens.push({ kind: 'digit', required: c === '0' });
    else if (c === '.' && !hasPoint) {
      tokens.push({ kind: 'point' });
      hasPoint = true;
    } else if (c === ',') tokens.push({ kind: 'comma' });
    else if (c === '%') tokens.push({ kind: 'percent' });
    else if (c === '\\') {
      if (next === undefined) throw invalidPattern();
      tokens.push({ kind: 'literal', text: next });
      i++;
    } else if (c === '"' || c === '[') {
      const end = chars.indexOf(c === '"' ? '"' : ']', i + 1);
      if (end < 0) throw invalidPattern();
      if (c === '"') tokens.push({ kind: 'literal', text: chars.slice(i + 1, end).join('') });
      i = end;
    } else if ((c === 'E' || c === 'e') && (next === '+' || next === '-') && !hasExponent) {
      tokens.push({ kind: 'exponent', letter: c, positiveSign: next === '+' });
      hasExponent = true;
      i++;
    } else if ('$+-(): .'.includes(c)) tokens.push({ kind: 'literal', text: c });
    else throw invalidPattern();
  }
  return tokens;
}

function parseSection(text: string, isNull: boolean, places: number | undefined): Section | undefined {
  if (text === '') return undefined;
  const tokens = tokensOf(text);
  const expIndex = tokens.findIndex((token) => token.kind === 'exponent');
  const point = tokens.findIndex((token) => token.kind === 'point');
  const mantissaEnd = expIndex === -1 ? tokens.length : expIndex;
  if (point > mantissaEnd) throw invalidPattern();
  const wholeEnd = point === -1 ? mantissaEnd : point;
  const whole: number[] = [];
  const fraction: number[] = [];
  const exponent: number[] = [];
  let percents = 0;
  for (const [i, token] of tokens.entries()) {
    if (token.kind === 'percent') percents++;
    if (token.kind !== 'digit') continue;
    if (isNull) throw invalidPattern();
    if (i < wholeEnd) whole.push(i);
    else if (i < mantissaEnd) fraction.push(i);
    else exponent.push(i);
  }
  if (expIndex !== -1 && (exponent.length === 0 || whole.length + fraction.length === 0)) throw invalidPattern();

  const hiddenCommas = new Set<number>();
  const first = whole[0] ?? wholeEnd;
  const last = whole.at(-1) ?? wholeEnd;
  let group = false;
  for (let i = first + 1; i < last; i++) {
    if (tokens[i]?.kind === 'comma') {
      hiddenCommas.add(i);
      group = true;
    }
  }
  let commas = 0;
  if (point !== -1) {
    for (let i = point - 1; tokens[i]?.kind === 'comma'; i--) {
      hiddenCommas.add(i);
      commas++;
    }
  } else {
    for (let i = last + 1; i < mantissaEnd; i++) {
      if (tokens[i]?.kind === 'comma') {
        hiddenCommas.add(i);
        commas++;
      }
    }
  }
  return {
    tokens, whole, fraction, exponent, expIndex, point,
    places: whole.length + fraction.length === 0 ? undefined : places,
    hiddenCommas, group, power: 2 * percents - 3 * commas,
  };
}

function requiredAt(section: Section, index: number): boolean {
  const token = section.tokens[index];
  return token?.kind === 'digit' && token.required;
}

function fillInteger(section: Section, slots: readonly number[], integer: string, out: string[]): void {
  let digits = integer === '0' ? '' : integer;
  for (let i = slots.length - 1; i >= 0; i--) {
    const slot = slots[i];
    if (slot === undefined) continue;
    if (i === 0 && digits !== '') {
      out[slot] = digits;
    } else if (digits !== '') {
      out[slot] = digits.slice(-1);
      digits = digits.slice(0, -1);
    } else {
      out[slot] = requiredAt(section, slot) ? '0' : '';
    }
  }
}

function fillFraction(section: Section, fraction: string, out: string[]): void {
  let trailing = true;
  for (let i = section.fraction.length - 1; i >= 0; i--) {
    const slot = section.fraction[i];
    if (slot === undefined) continue;
    const digit = fraction.charAt(i);
    if (digit !== '0' || requiredAt(section, slot)) trailing = false;
    out[slot] = trailing ? '' : digit;
  }
}

function fillGroups(section: Section, regional: RegionalSettings, out: string[]): void {
  const length = section.whole.reduce((sum, slot) => sum + (out[slot] ?? '').length, 0);
  const breaks = groupBreaks(length, regional.grouping);
  let index = 0;
  for (const slot of section.whole) {
    out[slot] = Array.from(out[slot] ?? '', (digit) => (breaks.has(index++) ? regional.groupingSymbol + digit : digit)).join('');
  }
}

function roundSection(section: Section, decimal: Decimal, binary?: number): RoundedNumber {
  const places = section.places ?? section.fraction.length;
  if (section.expIndex === -1) return { magnitude: rounded(shift(decimal, section.power), places), exponent: 0 };
  const integerDigits = section.whole.length === 0 && places > 0
    ? 0
    : Math.max(1, section.whole.filter((i) => requiredAt(section, i)).length);
  return scientificParts(decimal, integerDigits, places, binary, section.power);
}

function customNumber(section: Section, { magnitude, exponent }: RoundedNumber, regional: RegionalSettings): string {
  const out = section.tokens.map((token, i) => {
    switch (token.kind) {
      case 'point': return section.places === 0 ? '' : regional.decimal;
      case 'comma': return section.hiddenCommas.has(i) ? '' : ',';
      case 'percent': return '%';
      case 'exponent': return token.letter + (exponent < 0 ? '-' : token.positiveSign ? '+' : '');
      case 'literal': return token.text;
      case 'digit': return '';
    }
  });
  fillInteger(section, section.whole, magnitude.integer, out);
  fillInteger(section, section.exponent, String(Math.abs(exponent)), out);
  const lastExponent = section.exponent.at(-1);
  if (lastExponent !== undefined && exponent === 0 && section.exponent.every((slot) => out[slot] === '')) {
    out[lastExponent] = '0';
  }
  if (section.group) fillGroups(section, regional, out);
  if (section.places === undefined) {
    fillFraction(section, magnitude.fraction, out);
  } else {
    for (const [index, slot] of section.fraction.entries()) out[slot] = magnitude.fraction.charAt(index);
    const extra = magnitude.fraction.slice(section.fraction.length);
    const slot = section.fraction.at(-1) ?? (section.point === -1 ? section.whole.at(-1) : section.point);
    if (extra !== '' && slot !== undefined) {
      out[slot] = (out[slot] ?? '') + (section.point === -1 ? regional.decimal : '') + extra;
    }
  }
  if (section.whole.length === 0 && section.point !== -1 && magnitude.integer !== '0') {
    out[section.point] = magnitude.integer + (out[section.point] ?? '');
  }
  if (section.expIndex !== -1 && isZero(magnitude)
      && section.whole.every((slot) => out[slot] === '') && section.fraction.every((slot) => out[slot] === '')) {
    const slot = section.whole.at(-1) ?? (section.places === 0 ? section.point : section.fraction[0]);
    if (slot !== undefined) out[slot] = '0';
  }
  return out.join('');
}

function customFormat(pattern: string, regional: RegionalSettings, places: number | undefined): Write {
  const [positive, negative, zero, nil] = splitSections(pattern).map((text, index) => parseSection(text, index === 3, places));
  const zeroSection = zero ?? positive;
  return (value) => {
    if (value === null || value === undefined) return nil === undefined ? '' : customNumber(nil, roundSection(nil, ZERO), regional);
    const decimal = asDecimal(value);
    if (decimal === undefined) return plainText(value);
    const section = decimal.negative ? negative ?? positive : decimal.digits === '0' ? zeroSection : positive;
    if (section === undefined) return '';
    const result = roundSection(section, decimal, typeof value === 'number' ? value : undefined);
    if (isZero(result.magnitude)) {
      return zeroSection === undefined ? '' : customNumber(zeroSection, section === zeroSection ? result : roundSection(zeroSection, ZERO), regional);
    }
    const text = customNumber(section, result, regional);
    return decimal.negative && negative === undefined ? regional.negativeSign + text : text;
  };
}

function formatter(pattern: string, regional: RegionalSettings, places: number | undefined): Write {
  const windows = (datePattern: string): Write => dateFormat((date) => windowsDate(date, datePattern, regional));
  switch (pattern.toLowerCase()) {
    case 'standard':
    case 'fixed':
      return numberFormat((decimal) => standard(decimal, regional, places ?? regional.digits, pattern.toLowerCase() === 'standard'));
    case 'currency':
    case 'euro':
      return numberFormat((decimal) => currency(decimal, regional, places ?? regional.currencyDigits,
        pattern.toLowerCase() === 'euro' ? '€' : regional.currencySymbol));
    case 'general number':
      return numberFormat((decimal, binary) => generalNumber(decimal, regional, binary !== undefined));
    case 'percent':
      return numberFormat((decimal) => {
        const magnitude = rounded(shift(decimal, 2), places ?? 2);
        return signed(isZero(magnitude) ? ZERO : decimal, `${shownParts(magnitude, magnitude.integer, regional.decimal)}%`, regional.negativeSign);
      });
    case 'scientific':
      return numberFormat((decimal, binary) => {
        const { magnitude, exponent } = scientificParts(decimal, 1, places ?? 2, binary);
        const text = shownParts(magnitude, magnitude.integer, regional.decimal) + writtenExponent(exponent);
        return signed(decimal, text, regional.negativeSign);
      });
    case 'general date':
      return dateFormat((value) => generalDate(value, regional));
    case 'short date': return windows(regional.shortDate);
    case 'long date': return windows(regional.longDate);
    case 'medium date':
      return dateFormat((date) => {
        const year = date.getUTCFullYear();
        return windowsDate(date, year >= 1950 && year <= 2049 ? 'dd-MMM-yy' : 'dd-MMM-yyyy', regional);
      });
    case 'long time': return windows(regional.longTime);
    case 'medium time': return windows('h:mm tt');
    case 'short time': return windows('H:mm');
    case 'yes/no': return numberFormat((decimal) => decimal.digits === '0' ? 'No' : 'Yes');
    case 'true/false': return numberFormat((decimal) => decimal.digits === '0' ? 'False' : 'True');
    case 'on/off': return numberFormat((decimal) => decimal.digits === '0' ? 'Off' : 'On');
    case '':
      return (value) => {
        if (validDate(value)) return generalDate(value, regional);
        if (typeof value === 'boolean') return value ? '-1' : '0';
        const decimal = asDecimal(value);
        return decimal === undefined ? plainText(value) : generalNumber(decimal, regional, typeof value === 'number');
      };
    default:
      return customFormat(pattern, regional, places);
  }
}

const formats = new Map<string, Formatter>();

/**
 * A registered formatter for an Access control's Format and DecimalPlaces.
 * Outside quotes, color brackets and escapes, custom sections accept
 * `0 # . , % $ + - ( ) :` and space. Unescaped letters are accepted only in
 * exponent tokens `E+`, `E-`, `e+` and `e-`. Semicolons separate sections.
 */
export function accessFormat(
  pattern: string,
  regional: RegionalSettings,
  options?: { readonly decimalPlaces?: number },
): Formatter {
  const places = options?.decimalPlaces;
  if (places !== undefined && (!Number.isInteger(places) || places < 0 || places > 15)) {
    throw new RangeError('accessFormat: DecimalPlaces must be an integer from 0 to 15');
  }
  const settings = settingsInOrder(regional);
  for (const [name, max] of [['negativeNumber', 4], ['currencyNegative', 15], ['currencyPositive', 3]] as const) {
    const code = settings[name];
    if (!Number.isInteger(code) || code < 0 || code > max) {
      throw new RangeError(`accessFormat: ${name} must be an integer from 0 to ${max}`);
    }
  }
  const json = JSON.stringify(settings);
  const id = `access:${formatIdText(pattern)}:${places ?? 'auto'}:${fnv1a(json, 0x811c9dc5)}${fnv1a(json, 0x01000193)}`;
  let format = formats.get(id);
  if (format === undefined) {
    const write = formatter(pattern, settings, places);
    format = defineFormat(id, (value) => {
      if (!isAccessValue(value)) throw new TypeError(`accessFormat: unsupported value type ${typeof value}`);
      return write(value);
    });
    formats.set(id, format);
  }
  return format;
}
