/**
 * Filter slots: a filter input's state normalised, the tests on it, and the text each slot form
 * writes for it, as the planner does (`crates/plan/src/dax.rs`: `normalised`, `keeps_all`,
 * `has_null`, `shape_takes`, `form_text`; `template.rs`: `filter_state_size`), byte for byte and
 * with the same refusals. Whoever sets a state (a control, a selection) may write it in any order
 * and with duplicates: the renderer normalises it before it tests or writes it, so that one
 * selection is one text in every language.
 */

import type { FilterPredicate, FilterShape, Literal, RankForm, ScalarType, SlotForm } from './contract.js';
import { formatReal, literalText, readReal } from './literal.js';

/** The most values a filter input's state holds and is still served (a tuple counts each of its values). */
export const MAX_FILTER_VALUES = 10_000;

/** The construct of a state past {@link MAX_FILTER_VALUES}. */
export const FILTER_SIZE = 'filterSize';

/** A filter state that does not normalise, is not one of its input's or slot's shape, or keeps every row where a slot writes it. */
export class FilterStateError extends Error {
  override readonly name = 'FilterStateError';
}

const RANK: Readonly<Record<Literal['kind'], number>> = { null: 0, boolean: 1, integer: 2, real: 3, string: 4, date: 5, dateTime: 6 };

/** `a` and `b` by their Unicode code points: the order of their UTF-8 bytes (not JavaScript's order of UTF-16 units). */
export function compareText(a: string, b: string): number {
  const n = Math.min(a.length, b.length);
  for (let i = 0; i < n; i += 1) {
    if (a.charCodeAt(i) === b.charCodeAt(i)) continue;
    // Units before `i` agree, so `i` starts a code point in both or follows one high surrogate in both.
    const x = a.codePointAt(i) ?? 0;
    const y = b.codePointAt(i) ?? 0;
    return x < y ? -1 : 1;
  }
  return a.length - b.length;
}

function plain(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/**
 * The plan's order of values (`Literal`'s derived order): null, then booleans, integers, reals,
 * strings, dates and date-times; within a type false before true, integers by value, reals by
 * their decimal text, strings by their UTF-8 bytes, dates and date-times by their ISO text.
 */
export function compareLiterals(a: Literal, b: Literal): number {
  if (a.kind !== b.kind) return RANK[a.kind] - RANK[b.kind];
  switch (a.kind) {
    case 'null':
      return 0;
    case 'boolean':
      return Number(a.value) - Number((b as typeof a).value);
    case 'integer': {
      const x = BigInt(a.value);
      const y = BigInt((b as typeof a).value);
      return x < y ? -1 : x > y ? 1 : 0;
    }
    case 'string':
      return compareText(a.value, (b as typeof a).value);
    default:
      return plain(a.value, (b as typeof a).value);
  }
}

function compareRows(a: readonly Literal[], b: readonly Literal[]): number {
  const n = Math.min(a.length, b.length);
  for (let i = 0; i < n; i += 1) {
    const order = compareLiterals(a[i] as Literal, b[i] as Literal);
    if (order !== 0) return order;
  }
  return a.length - b.length;
}

function sortedDistinct<T>(values: readonly T[], order: (a: T, b: T) => number): T[] {
  const sorted = [...values].sort(order);
  return sorted.filter((v, i) => i === 0 || order(sorted[i - 1] as T, v) !== 0);
}

const LONE_SURROGATE = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/;

function checkValue(v: Literal): void {
  if (v.kind === 'real') {
    const n = readReal(v.value);
    if (n === undefined || formatReal(n) !== v.value) throw new FilterStateError(`the real ${v.value} is not in its canonical text`);
  }
  // A string the plan cannot hold (Rust's strings are UTF-8) has no place in the order.
  if (v.kind === 'string' && LONE_SURROGATE.test(v.value)) throw new FilterStateError('a string with a lone surrogate is not text');
}

function number(v: Literal): number | undefined {
  if (v.kind === 'integer') return Number(v.value);
  if (v.kind === 'real') return readReal(v.value);
  return undefined;
}

/**
 * Whether a range's bound `lo` exceeds `hi`: numbers by value (an integer and a real alike),
 * dates and date-times by their ISO text, strings by their UTF-8 bytes.
 * @throws {FilterStateError} for bounds of different types.
 */
export function exceeds(lo: Literal, hi: Literal): boolean {
  if ((lo.kind === 'string' || lo.kind === 'date' || lo.kind === 'dateTime') && lo.kind === hi.kind) {
    return lo.kind === 'string' ? compareText(lo.value, (hi as typeof lo).value) > 0 : lo.value > (hi as typeof lo).value;
  }
  if (lo.kind === 'boolean' && hi.kind === 'boolean') return lo.value && !hi.value;
  const a = number(lo);
  const b = number(hi);
  if (a === undefined || b === undefined) throw new FilterStateError("a range's bounds are not of one type");
  return a > b;
}

/**
 * A filter state normalised, as every renderer normalises it before testing or writing it: a
 * list's values and the tuples sorted in the plan's order ({@link compareLiterals}) and each once;
 * `in []` is `empty`, `notIn []` is `all`, tuples with no row are `empty`, and a range with
 * neither bound that keeps null is `all`.
 * @throws {FilterStateError} for a real not in its canonical text, a range whose minimum exceeds
 *   its maximum, or a state that is no filter input's (`top`, an unknown kind).
 */
export function normalise(predicate: FilterPredicate): FilterPredicate {
  switch (predicate.kind) {
    case 'all':
    case 'empty':
      return { kind: predicate.kind };
    case 'in':
    case 'notIn': {
      predicate.values.forEach(checkValue);
      const values = sortedDistinct(predicate.values, compareLiterals);
      if (values.length === 0) return { kind: predicate.kind === 'in' ? 'empty' : 'all' };
      return { kind: predicate.kind, values };
    }
    case 'range': {
      const { min, max } = predicate;
      const keepNull = predicate.keepNull === true;
      for (const v of [min, max]) if (v !== undefined) checkValue(v);
      if (min !== undefined && max !== undefined && exceeds(min, max)) throw new FilterStateError('a range whose minimum exceeds its maximum');
      if (min === undefined && max === undefined && keepNull) return { kind: 'all' };
      return { kind: 'range', ...(min === undefined ? {} : { min }), ...(max === undefined ? {} : { max }), ...(keepNull ? { keepNull } : {}) };
    }
    case 'tuples': {
      predicate.rows.forEach((row) => row.forEach(checkValue));
      const rows = sortedDistinct(predicate.rows, compareRows);
      return rows.length === 0 ? { kind: 'empty' } : { kind: 'tuples', rows };
    }
  }
  throw new FilterStateError(`not a filter input's state: ${String((predicate as { kind?: unknown }).kind)}`);
}

/** Whether a normalised state keeps every row. */
export function keepsAll(predicate: FilterPredicate): boolean {
  return predicate.kind === 'all';
}

/** A Measure Names selection normalised against the domain's ids and in their order. */
export function measureNamesState(
  predicate: FilterPredicate,
  members: readonly string[],
): { readonly kind: 'all' | 'empty' } | { readonly kind: 'in'; readonly values: readonly Extract<Literal, { kind: 'string' }>[] } {
  if (predicate.kind === 'all' || (predicate.kind === 'notIn' && predicate.values.length === 0)) return { kind: 'all' };
  if (predicate.kind !== 'in' && predicate.kind !== 'notIn') return { kind: 'empty' };
  const ids = new Set(predicate.values.flatMap((v) => (v.kind === 'string' ? [v.value] : [])));
  const selected = members.filter((id) => ids.has(id) === (predicate.kind === 'in'));
  if (selected.length === 0) return { kind: 'empty' };
  if (selected.length === members.length) return { kind: 'all' };
  return { kind: 'in', values: selected.map((value) => ({ kind: 'string', value })) };
}

/** Whether a state holds a null member: in a list or in a tuple (a range's open bound never counts). */
export function hasNull(predicate: FilterPredicate): boolean {
  if (predicate.kind === 'in' || predicate.kind === 'notIn') return predicate.values.some((v) => v.kind === 'null');
  if (predicate.kind === 'tuples') return predicate.rows.some((row) => row.some((v) => v.kind === 'null'));
  return false;
}

/** Whether a filter input of `shape` takes `predicate` (normalised) as its state. */
export function shapeTakes(shape: FilterShape, predicate: FilterPredicate): boolean {
  switch (predicate.kind) {
    case 'all':
    case 'empty':
      return true;
    case 'in':
      return shape === 'members' || ((shape === 'range' || shape === 'measureRange') && predicate.values.length === 1 && predicate.values[0]?.kind === 'null');
    case 'notIn':
      return shape === 'members';
    case 'tuples':
      return shape === 'tuples';
    case 'range':
      return shape === 'range' || shape === 'measureRange';
  }
}

/** The shape a slot form writes; none for `literal`. */
export function formShape(form: SlotForm): FilterShape | undefined {
  if (form.kind === 'literal') return undefined;
  if (form.kind === 'memberCondition') return 'members';
  return form.kind === 'rankEnds' ? 'range' : form.kind;
}

const OF_TYPE: Readonly<Record<ScalarType, Literal['kind']>> = { boolean: 'boolean', integer: 'integer', real: 'real', string: 'string', date: 'date', dateTime: 'dateTime' };

function ofType(v: Literal, t: ScalarType): boolean {
  return v.kind === 'null' || v.kind === OF_TYPE[t];
}

/**
 * The number of values of a filter input's state (a tuple counts each of its values), after
 * checking that it is one of the input's: it normalises, the shape takes it, and each value is
 * null or of the input's type (a whole-number column's range may have a fractional bound).
 * @throws {FilterStateError} when it is not.
 */
export function filterStateSize(shape: FilterShape, valueTypes: readonly ScalarType[], state: FilterPredicate): number {
  const p = normalise(state);
  if (!shapeTakes(shape, p)) throw new FilterStateError(`the input's shape ${shape} does not take the state`);
  const [t] = valueTypes;
  const one = (v: Literal): void => {
    if (t === undefined) throw new FilterStateError('the input has no value type');
    if (!ofType(v, t)) throw new FilterStateError(`a value not of type ${t}`);
  };
  switch (p.kind) {
    case 'all':
    case 'empty':
      return 0;
    case 'in':
    case 'notIn':
      p.values.forEach(one);
      return p.values.length;
    case 'range': {
      const bounds = [p.min, p.max].filter((v): v is Literal => v !== undefined);
      for (const v of bounds) if (!(t === 'integer' && v.kind === 'real')) one(v);
      return bounds.length;
    }
    case 'tuples':
      for (const row of p.rows) {
        if (row.length !== valueTypes.length || !row.every((v, i) => ofType(v, valueTypes[i] as ScalarType))) {
          throw new FilterStateError("a tuple not of the input's types");
        }
      }
      return p.rows.length * valueTypes.length;
  }
}

function list(values: readonly Literal[]): string {
  return `{${values.map(literalText).join(', ')}}`;
}

/** The condition `subject` meets to pass `predicate`: `IN` compares strictly, and a range tests blank first (its comparisons would read blank as zero or the empty string). */
function condition(subject: string, p: FilterPredicate): string {
  switch (p.kind) {
    case 'all':
      return 'TRUE()';
    case 'empty':
      return 'FALSE()';
    case 'in':
      return `${subject} IN ${list(p.values)}`;
    case 'notIn':
      return `NOT ${subject} IN ${list(p.values)}`;
    case 'range': {
      const bounds: string[] = [];
      if (p.min !== undefined) bounds.push(`${subject} >= ${literalText(p.min)}`);
      if (p.max !== undefined) bounds.push(`${subject} <= ${literalText(p.max)}`);
      const keepNull = p.keepNull === true;
      if (bounds.length === 0) return keepNull ? 'TRUE()' : `NOT ISBLANK(${subject})`;
      return keepNull ? `ISBLANK(${subject}) || (${bounds.join(' && ')})` : `NOT ISBLANK(${subject}) && ${bounds.join(' && ')}`;
    }
    case 'tuples':
      throw new FilterStateError('a tuple filter as a condition');
  }
}

/** Whether a range state has a text bound. */
function hasTextBound(p: FilterPredicate): p is FilterPredicate & { kind: 'range' } {
  return p.kind === 'range' && (p.min?.kind === 'string' || p.max?.kind === 'string');
}

/** A range with a text bound by `rank`: each bound's rank read once (`__runEnd1`, ...) with the other filters removed, the rank column filtered directly, and the column's values those of the rows it keeps, with the other filters removed; a bound that is no member holds, so the table keeps a superset that the query's guard refuses. */
function rankedText(column: string, rank: RankForm, p: FilterPredicate & { kind: 'range' }): string {
  const ends: string[] = [];
  const end = (v: Literal): string => {
    ends.push(`CALCULATE(MIN(${rank.column}), REMOVEFILTERS(${rank.table}), ${column} == ${literalText(v)})`);
    return `__runEnd${ends.length}`;
  };
  const bound = (op: string, v: string): string => `(ISBLANK(${v}) || ${rank.column} ${op} ${v})`;
  const bounds: string[] = [];
  if (p.min !== undefined) bounds.push(bound('>=', end(p.min)));
  if (p.max !== undefined) bounds.push(bound('<=', end(p.max)));
  const joined = bounds.join(' && ');
  const cond = p.keepNull === true ? `ISBLANK(${rank.column}) || (${joined})` : `NOT ISBLANK(${rank.column}) && ${joined}`;
  const vars = ends.map((e, i) => `VAR __runEnd${i + 1} = ${e}`);
  return `${vars.join(' ')} RETURN CALCULATETABLE(VALUES(${column}), REMOVEFILTERS(${rank.table}), FILTER(ALL(${rank.column}), ${cond}))`;
}

/** The guard of a ranked range: each distinct text bound has a rank; `TRUE()` for a state with no text bound. */
function rankEndsText(column: string, rank: RankForm, p: FilterPredicate): string {
  if (!hasTextBound(p)) return 'TRUE()';
  const tests: string[] = [];
  for (const v of [p.min, p.max]) {
    if (v === undefined) continue;
    const test = `NOT ISBLANK(CALCULATE(MIN(${rank.column}), REMOVEFILTERS(${rank.table}), ${column} == ${literalText(v)}))`;
    if (!tests.includes(test)) tests.push(test);
  }
  return tests.join(' && ');
}

/**
 * The text a filter slot of `form` writes for a normalised state that does not keep every row:
 * `members` and `range` a filter table (`TREATAS({…}, column)` for a list without null,
 * `FILTER(ALL(column), <condition>)` otherwise; a `range` with a rank and a text bound
 * compares ranks), `measureRange` the condition alone, `rankEnds` the condition that each text
 * bound of a ranked range is a member, `tuples`
 * `TREATAS({(…), …}, c1, c2, …)` or `FILTER(ALL(c1), FALSE())` when empty. `memberCondition`
 * writes the Measure Names selection as a condition, `TRUE()` for all or a refusal for empty.
 * @throws {FilterStateError} for a state that keeps every row, that the form's shape does not
 *   take, or a tuple with a null or of another width than the form's columns.
 * @throws {DaxLiteralError} for a value with no DAX literal.
 */
export function formText(form: SlotForm, predicate: FilterPredicate): string {
  if (form.kind === 'memberCondition') {
    const state = measureNamesState(predicate, form.members);
    if (state.kind === 'all') return 'TRUE()';
    if (state.kind === 'in') return `${form.column} IN ${list(state.values)}`;
    throw new FilterStateError('a Measure Names condition cannot write an empty selection');
  }
  const shape = formShape(form);
  if (shape === undefined) throw new FilterStateError('a literal slot writes no filter');
  if (keepsAll(predicate)) throw new FilterStateError('a filter slot writes no state that keeps every row');
  if (!shapeTakes(shape, predicate)) throw new FilterStateError("the state is not one of the slot's shape");
  switch (form.kind) {
    case 'members':
    case 'range':
      if (form.kind === 'range' && form.rank !== undefined && hasTextBound(predicate)) {
        return rankedText(form.column, form.rank, predicate);
      }
      if (predicate.kind === 'in' && !predicate.values.some((v) => v.kind === 'null')) return `TREATAS(${list(predicate.values)}, ${form.column})`;
      return `FILTER(ALL(${form.column}), ${condition(form.column, predicate)})`;
    case 'measureRange':
      return condition(form.column, predicate);
    case 'rankEnds':
      return rankEndsText(form.column, form.rank, predicate);
    case 'tuples': {
      if (predicate.kind === 'empty') {
        const [first] = form.columns;
        if (first === undefined) throw new FilterStateError('tuples over no column');
        return `FILTER(ALL(${first}), FALSE())`;
      }
      if (predicate.kind !== 'tuples') throw new FilterStateError("the state is not one of the slot's shape");
      const tuples = predicate.rows.map((row) => {
        if (row.length !== form.columns.length || row.some((v) => v.kind === 'null')) {
          throw new FilterStateError('a tuple with a null or of the wrong width has no verified DAX form');
        }
        return `(${row.map(literalText).join(', ')})`;
      });
      return `TREATAS({${tuples.join(', ')}}, ${form.columns.join(', ')})`;
    }
  }
  throw new FilterStateError('a literal slot writes no filter');
}
