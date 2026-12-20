// The reader of the planner's conformance files (`rfm_plan::conformance`, format 2): a run's
// `conformance.json`, which the assembler's modules gate reads, and the kit's own artifact
// (`__fixtures__/conformance.json`). Both are written compact and without loss: each value of an
// input in a state once in `values`, each base state once in `bases`, and each case's state as
// its base (`bases[case.base]`) with the inputs of its own `state` replaced; a run's file also
// holds each text once (`texts`, each a list of indices into `lines`). A filter's list past
// `maxFilterValues` is written as the generator `many`, expanded here.

import { parseContract } from './contract.js';

/** The format this reader takes (`rfm_plan::conformance::FORMAT`). */
export const CONFORMANCE_FORMAT = 2;

/** The most values a generated string list holds: its index is written in five digits (`rfm_plan::template::MAX_MANY_STRINGS`). */
export const MAX_MANY_STRINGS = 100_000;

/** The fields of a run's case written by index into `texts`. */
const TEXT_FIELDS = ['query', 'rendered'] as const;

/** A request case's statements with their own texts: each `text`, and each of its `members`' `text`, written by index into `texts`. */
const PARTS = 'parts';

/** The fields of a run's case written by index into `values`. */
const SHARED_FIELDS = ['statements', 'members', 'renderedMembers'] as const;

/** The lists of cases of a run's file. */
const CASE_LISTS = ['cases', 'fused', 'requests'] as const;

type Json = Record<string, unknown>;

function fail(message: string): never {
  throw new Error(`conformance: ${message}`);
}

const isObject = (v: unknown): v is Json => typeof v === 'object' && v !== null && !Array.isArray(v);

const isMany = (v: unknown): v is Json => isObject(v) && v.kind === 'many';

const pad = (n: number, width: number): string => String(n).padStart(width, '0');

const DAY_MS = 86_400_000;

/** The day number (days since 1970-01-01) of a `YYYY-MM-DD` date, which must be a real one. */
function dayNumber(text: string): number {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/u.exec(text);
  if (m === null) fail(`a generated date from ${JSON.stringify(text)}`);
  const [y, mo, d] = [Number(m[1]), Number(m[2]), Number(m[3])];
  const date = new Date(0);
  date.setUTCFullYear(y, mo - 1, d);
  if (date.getUTCFullYear() !== y || date.getUTCMonth() !== mo - 1 || date.getUTCDate() !== d) fail(`a generated date from ${JSON.stringify(text)}`);
  return Math.round(date.getTime() / DAY_MS);
}

/** The `YYYY-MM-DD` date of a day number, years 0001 to 9999. */
function dayText(day: number): string {
  const date = new Date(day * DAY_MS);
  const y = date.getUTCFullYear();
  if (y < 1 || y > 9999) fail(`a generated date past the year 9999 or before the year 1`);
  return `${pad(y, 4)}-${pad(date.getUTCMonth() + 1, 2)}-${pad(date.getUTCDate(), 2)}`;
}

/** Value `i` of a generated list from `from` (`rfm_plan::template::many_value`), for `count` values. */
function generator(from: unknown, count: number): (i: number) => Json {
  if (!isObject(from)) fail('a generated list without `from`');
  const { kind, value } = from;
  switch (kind) {
    case 'integer': {
      if (typeof value !== 'number' && typeof value !== 'bigint') fail('a generated integer list from a non-integer');
      const base = BigInt(value);
      return (i) => {
        const v = base + BigInt(i);
        return {
          kind,
          value: v >= BigInt(Number.MIN_SAFE_INTEGER) && v <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(v) : v,
        };
      };
    }
    case 'real': {
      // A whole number, so that every generated value is exact and written alike in both languages.
      if (typeof value !== 'string' || !/^-?\d{1,15}$/u.test(value) || Math.abs(Number(value)) + count >= 1e15) {
        fail(`a generated real list from ${JSON.stringify(value)}`);
      }
      const base = Number(value);
      return (i) => {
        const text = String(base + i + 0.5);
        return { kind, value: /[.eE]/u.test(text) ? text : `${text}.0` };
      };
    }
    case 'string': {
      if (typeof value !== 'string') fail('a generated string list from a non-string');
      if (count > MAX_MANY_STRINGS) fail(`a generated string list of ${count} values, more than ${MAX_MANY_STRINGS}`);
      return (i) => ({ kind, value: `${value}${pad(i, 5)}` });
    }
    case 'date': {
      if (typeof value !== 'string') fail('a generated date list from a non-date');
      const day = dayNumber(value);
      return (i) => ({ kind, value: dayText(day + i) });
    }
    case 'dateTime': {
      const m = typeof value === 'string' ? /^(\d{4}-\d{2}-\d{2})T(\d{2}:\d{2}:\d{2})$/u.exec(value) : null;
      if (m === null) fail(`a generated date-time list from ${JSON.stringify(value)}`);
      const day = dayNumber(m[1] as string);
      const clock = m[2] as string;
      return (i) => ({ kind, value: `${dayText(day + i)}T${clock}` });
    }
    default:
      return fail(`a generated list of ${String(kind)}`);
  }
}

/**
 * The values (or, with `rows`, the tuples) of a generated list `{"kind": "many", "count", "from",
 * "rest"?}`: value `i` is an integer `from + i`; a real `from + i + 0.5`; a string `from` followed
 * by `i` in five digits; a date or date-time `from` plus `i` days. A tuple is the generated value
 * followed by `rest`.
 */
export function expandMany(many: Readonly<Json>, rows: boolean): unknown[] {
  const count = many.count;
  if (typeof count !== 'number' || !Number.isSafeInteger(count) || count < 0) fail(`a generated list of ${String(count)} values`);
  const rest = many.rest;
  if (rows !== Array.isArray(rest)) fail(rows ? 'generated tuples without `rest`' : 'a generated list of values with `rest`');
  const value = generator(many.from, count);
  const out = new Array<unknown>(count);
  for (let i = 0; i < count; i += 1) out[i] = rows ? [value(i), ...(rest as unknown[])] : value(i);
  return out;
}

/** A value of `values` in full: a filter state's generated list expanded. */
function expandValue(v: unknown): unknown {
  if (isObject(v) && (v.kind === 'in' || v.kind === 'notIn') && isMany(v.values)) return { ...v, values: expandMany(v.values, false) };
  if (isObject(v) && v.kind === 'tuples' && isMany(v.rows)) return { ...v, rows: expandMany(v.rows, true) };
  return v;
}

/** The tables of a file: its values (each expanded once, when first read) and its base states. */
class Tables {
  private readonly values: readonly unknown[];
  private readonly bases: readonly Json[];
  private readonly expanded = new Map<number, unknown>();

  constructor(file: Json) {
    if (file.format !== CONFORMANCE_FORMAT) {
      fail(`format ${String(file.format)}, expected ${CONFORMANCE_FORMAT}: write the file again with this version of the tool`);
    }
    this.values = list(file, 'values');
    this.bases = list(file, 'bases') as Json[];
  }

  value(index: unknown): unknown {
    const i = at(this.values, index, 'value');
    let v = this.expanded.get(i);
    if (v === undefined) {
      v = expandValue(this.values[i]);
      this.expanded.set(i, v);
    }
    return v;
  }

  /** A case's state: its base with the inputs of its own `state` replaced. */
  state(c: Json): Record<string, unknown> {
    const base = this.bases[at(this.bases, c.base, 'base state')] as Json;
    const own = c.state ?? {};
    if (!isObject(own)) fail('a case whose `state` is not an object');
    for (const input of Object.keys(own)) if (!(input in base)) fail(`a case's input ${input} is not in its base state`);
    const state: Record<string, unknown> = {};
    for (const [input, index] of Object.entries(base)) state[input] = this.value(own[input] ?? index);
    return state;
  }
}

function list(file: Json, key: string): unknown[] {
  const v = file[key];
  if (!Array.isArray(v)) fail(`\`${key}\` is not a list`);
  return v;
}

function at(table: readonly unknown[], index: unknown, what: string): number {
  if (typeof index !== 'number' || !Number.isInteger(index) || index < 0 || index >= table.length) fail(`${what} ${String(index)} is not in the file`);
  return index;
}

/** Without the tables, which the full form does not have. */
const TABLES = new Set(['format', 'values', 'bases', 'lines', 'texts']);

function withoutTables(file: Json): Json {
  return Object.fromEntries(Object.entries(file).filter(([k]) => !TABLES.has(k)));
}

/** A case in full: its state, and anything else as it is. */
function caseWithState(tables: Tables, c: Json): Json {
  const rest = Object.fromEntries(Object.entries(c).filter(([k]) => k !== 'base'));
  return { ...rest, state: tables.state(c) };
}

/**
 * A conformance file parsed (`parseContract`) with every case's state in full: anywhere in the
 * file, an object with a numeric `base` is a case. For the kit's artifact, whose texts are held
 * per module.
 */
export function readConformanceStates(parsed: unknown): unknown {
  if (!isObject(parsed)) fail('expected an object');
  const tables = new Tables(parsed);
  const walk = (v: unknown): unknown => {
    if (Array.isArray(v)) return v.map(walk);
    if (!isObject(v)) return v;
    const out: Json = {};
    for (const [k, x] of Object.entries(v)) out[k] = walk(x);
    return typeof v.base === 'number' ? caseWithState(tables, out) : out;
  };
  return walk(withoutTables(parsed));
}

/**
 * A run's `conformance.json` in full (format 2): each case of `cases`, `fused` and `requests`
 * with its state, its `query` and `rendered` texts, a request's `parts` with their texts, and its
 * `statements`, `members` and `renderedMembers`. Integers beyond 2^53 are `bigint` ({@link parseContract}).
 */
export function readConformance(text: string): Json {
  const file = parseContract(text);
  if (!isObject(file)) fail('expected an object');
  const tables = new Tables(file);
  const lines = file.lines === undefined ? [] : list(file, 'lines');
  const texts = file.texts === undefined ? [] : list(file, 'texts');
  const joined = new Map<number, string>();
  const textAt = (index: unknown): unknown => {
    if (index === null || index === undefined) return index;
    const i = at(texts, index, 'text');
    let out = joined.get(i);
    if (out === undefined) {
      const indices = texts[i];
      if (!Array.isArray(indices)) fail(`text ${i} is not a list of lines`);
      out = indices.map((l) => lines[at(lines, l, 'line')] as string).join('\n');
      joined.set(i, out);
    }
    return out;
  };
  const out = withoutTables(file);
  for (const key of CASE_LISTS) {
    if (file[key] === undefined) continue;
    out[key] = list(file, key).map((c) => {
      if (!isObject(c)) fail(`a case of \`${key}\` is not an object`);
      const full = caseWithState(tables, c);
      for (const f of TEXT_FIELDS) if (f in full) full[f] = textAt(full[f]);
      if (PARTS in full) {
        const parts = full[PARTS];
        if (!Array.isArray(parts)) fail('a case whose `parts` is not a list');
        full[PARTS] = parts.map((part: unknown) => {
          if (!isObject(part)) fail('a part that is not an object');
          const members = part.members;
          if (members !== undefined && !Array.isArray(members)) fail('a part whose `members` is not a list');
          return {
            ...part,
            text: textAt(part.text),
            ...(members === undefined
              ? {}
              : {
                  members: members.map((m: unknown) => {
                    if (!isObject(m)) fail('a member of a part that is not an object');
                    return { ...m, text: textAt(m.text) };
                  }),
                }),
          };
        });
      }
      for (const f of SHARED_FIELDS) if (f in full) full[f] = tables.value(full[f]);
      return full;
    });
  }
  return out;
}
