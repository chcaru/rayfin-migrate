/**
 * Literals: the one text the planner writes for each value (`crates/plan/src/literal.rs` and
 * `dax.rs`), reproduced byte for byte, and the same refusals. A value is accepted only in the
 * plan's one form for its type, and written only where DAX reads it as written.
 */

import type { Literal, ScalarType } from './contract.js';

/** A value with no DAX literal, or not in the plan's form for its type. */
export class DaxLiteralError extends Error {
  override readonly name = 'DaxLiteralError';
}

const I64_MIN = -(2n ** 63n);
const I64_MAX = 2n ** 63n - 1n;
const DIGITS = /^[0-9]+$/;

/** The value of a real in the plan's grammar (`-?digits[.digits][e-?digits]`), when finite. */
export function readReal(text: string): number | undefined {
  const unsigned = text.startsWith('-') ? text.slice(1) : text;
  const at = unsigned.search(/[eE]/);
  const mantissa = at < 0 ? unsigned : unsigned.slice(0, at);
  const exponent = at < 0 ? undefined : unsigned.slice(at + 1);
  const point = mantissa.indexOf('.');
  const whole = point < 0 ? mantissa : mantissa.slice(0, point);
  const fraction = point < 0 ? undefined : mantissa.slice(point + 1);
  const ok =
    DIGITS.test(whole) &&
    (fraction === undefined || DIGITS.test(fraction)) &&
    (exponent === undefined || DIGITS.test(exponent.startsWith('-') ? exponent.slice(1) : exponent));
  if (!ok) return undefined;
  const value = Number(text);
  return Number.isFinite(value) ? value : undefined;
}

/** The shortest digits that read back as `abs` (no leading or trailing zero) and the exponent of the first. */
function shortest(abs: number): { digits: string; exponent: number } {
  const [mantissa = '0', exponent = '0'] = abs.toExponential().split('e');
  return { digits: mantissa.replace('.', ''), exponent: Number(exponent) };
}

/** `digits × 10^(exponent - digits + 1)` in plain decimal notation, always with a point. */
function plain(digits: string, exponent: number): string {
  const point = exponent + 1;
  let whole: string;
  let fraction: string;
  if (point <= 0) {
    whole = '0';
    fraction = '0'.repeat(-point) + digits;
  } else if (point >= digits.length) {
    whole = digits + '0'.repeat(point - digits.length);
    fraction = '';
  } else {
    whole = digits.slice(0, point);
    fraction = digits.slice(point);
  }
  fraction = fraction.replace(/0+$/, '');
  return `${whole}.${fraction === '' ? '0' : fraction}`;
}

/**
 * A finite real in the plan's form: Rust's shortest round-trip form (`{:?}`), with an exponent
 * below 1e-4 and from 1e16, `.0` appended when it has neither a point nor an exponent.
 */
export function formatReal(value: number): string {
  if (!Number.isFinite(value)) throw new DaxLiteralError(`not a finite number: ${String(value)}`);
  const sign = value < 0 || Object.is(value, -0) ? '-' : '';
  const abs = Math.abs(value);
  if (abs === 0) return `${sign}0.0`;
  const { digits, exponent } = shortest(abs);
  if (abs >= 1e-4 && abs < 1e16) return sign + plain(digits, exponent);
  const rest = digits.slice(1);
  return `${sign}${digits[0] ?? '0'}${rest === '' ? '' : `.${rest}`}e${exponent}`;
}

/** A finite real in plain decimal notation, without an exponent (`1e-7` is `0.0000001`). */
export function plainDecimal(value: number): string {
  if (!Number.isFinite(value)) throw new DaxLiteralError(`not a finite number: ${String(value)}`);
  const sign = value < 0 || Object.is(value, -0) ? '-' : '';
  const abs = Math.abs(value);
  if (abs === 0) return `${sign}0.0`;
  const { digits, exponent } = shortest(abs);
  return sign + plain(digits, exponent);
}

/** The year, month and day of `YYYY-MM-DD` when it is a calendar date from 0001-01-01 to 9999-12-31. */
export function readDate(text: string): readonly [number, number, number] | undefined {
  if (!/^[0-9]{4}-[0-9]{2}-[0-9]{2}$/.test(text)) return undefined;
  const y = Number(text.slice(0, 4));
  const m = Number(text.slice(5, 7));
  const d = Number(text.slice(8, 10));
  const leap = (y % 4 === 0 && y % 100 !== 0) || y % 400 === 0;
  const days = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][m - 1];
  if (days === undefined || y < 1 || d < 1 || d > days) return undefined;
  return [y, m, d];
}

/** The hours, minutes and seconds of `HH:MM:SS` when each is in range. */
export function readTime(text: string): readonly [number, number, number] | undefined {
  if (!/^[0-9]{2}:[0-9]{2}:[0-9]{2}$/.test(text)) return undefined;
  const h = Number(text.slice(0, 2));
  const m = Number(text.slice(3, 5));
  const s = Number(text.slice(6, 8));
  return h < 24 && m < 60 && s < 60 ? [h, m, s] : undefined;
}

/** The date and time of `YYYY-MM-DDTHH:MM:SS`. */
export function readDateTime(text: string): { date: readonly [number, number, number]; time: readonly [number, number, number] } | undefined {
  const at = text.indexOf('T');
  if (at < 0) return undefined;
  const date = readDate(text.slice(0, at));
  const time = readTime(text.slice(at + 1));
  return date === undefined || time === undefined ? undefined : { date, time };
}

/** Whether an integer value is a 64-bit integer the kit holds exactly. */
function integral(value: number | bigint): value is bigint | number {
  return typeof value === 'bigint' ? value >= I64_MIN && value <= I64_MAX : Number.isSafeInteger(value);
}

/**
 * Whether `value` is a value of type `type` in the plan's one form: the form a parameter's value
 * is recorded in and read back from unchanged (a real such as `0.0`, never `0` or `1.50`; a date
 * that is a calendar date; a date-time with its time). Null is never one.
 */
export function inPlanForm(value: Literal, type: ScalarType): boolean {
  if (value.kind !== type) return false;
  switch (value.kind) {
    case 'boolean':
    case 'string':
      return true;
    case 'integer':
      return integral(value.value);
    case 'real': {
      const v = readReal(value.value);
      return v !== undefined && formatReal(v) === value.value;
    }
    case 'date':
      return readDate(value.value) !== undefined;
    case 'dateTime': {
      const at = value.value.indexOf('T');
      return at === 10 && readDateTime(value.value) !== undefined;
    }
  }
  return false;
}

/** A string as a DAX literal: in double quotes, a quote doubled. */
export function stringText(value: string): string {
  return `"${value.replaceAll('"', '""')}"`;
}

function negative(text: string): string {
  return text.startsWith('-') ? `(${text})` : text;
}

/** A date DAX's `DATE` reads as written: it adds 1900 to a year below 1900. */
function daxDate(text: string): readonly [number, number, number] {
  const date = readDate(text);
  if (date === undefined || date[0] < 1900) throw new DaxLiteralError(`no DAX date for ${text}`);
  return date;
}

/**
 * The DAX text of a value, as a slot of form `literal` writes it. Negative numbers are
 * parenthesised so that no operator before them forms `--`, which DAX reads as a comment.
 *
 * @throws {DaxLiteralError} when the value has no DAX literal: a real outside the plan's grammar,
 *   an integer outside 64 bits, a date that is not a calendar date or is before 1900.
 */
export function literalText(value: Literal): string {
  switch (value.kind) {
    case 'null':
      return 'BLANK()';
    case 'boolean':
      return value.value ? 'TRUE()' : 'FALSE()';
    case 'integer': {
      if (!integral(value.value)) throw new DaxLiteralError(`not a 64-bit integer held exactly: ${String(value.value)}`);
      const v = BigInt(value.value);
      if (v === I64_MIN) return `(${String(I64_MIN + 1n)} - 1)`;
      return negative(v.toString());
    }
    case 'real': {
      const v = readReal(value.value);
      if (v === undefined) throw new DaxLiteralError(`not a real in the plan's form: ${value.value}`);
      return negative(plainDecimal(v));
    }
    case 'string':
      return stringText(value.value);
    case 'date': {
      const [y, m, d] = daxDate(value.value);
      return `DATE(${y}, ${m}, ${d})`;
    }
    case 'dateTime': {
      const at = value.value.indexOf('T');
      if (at < 0) throw new DaxLiteralError(`not a date-time: ${value.value}`);
      const [y, m, d] = daxDate(value.value.slice(0, at));
      const time = readTime(value.value.slice(at + 1));
      if (time === undefined) throw new DaxLiteralError(`not a date-time: ${value.value}`);
      const [h, mi, s] = time;
      return `DATE(${y}, ${m}, ${d}) + TIME(${h}, ${mi}, ${s})`;
    }
  }
}

/** Whether two values are the same value: the same type and the same plan form. */
export function sameLiteral(a: Literal, b: Literal): boolean {
  if (a.kind !== b.kind) return false;
  if (a.kind === 'null' || b.kind === 'null') return true;
  if (a.kind === 'integer' && b.kind === 'integer') return BigInt(a.value) === BigInt(b.value);
  return (a as { value: unknown }).value === (b as { value: unknown }).value;
}

/** Tableau's literal of a value (the text a parameter's value is recorded as); `null` for null. */
export function valueText(value: Literal): string | null {
  switch (value.kind) {
    case 'null':
      return null;
    case 'boolean':
      return String(value.value);
    case 'integer':
      return String(value.value);
    case 'real':
      return value.value;
    case 'string':
      return stringText(value.value);
    case 'date':
      return `#${value.value}#`;
    case 'dateTime':
      return `#${value.value.replace('T', ' ')}#`;
  }
}
