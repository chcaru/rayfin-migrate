/**
 * Query text as code: the `dax` tag, whose holes take only typed fragments, the encoders that make
 * them from values (each writing what the planner writes, and refusing what it refuses), and the
 * pieces a generated query module is written in (`optional`, `unserved`, the tests).
 *
 * ```ts
 * query: ({ period, area }) => {
 *   switch (period) {
 *     case 'YTD':
 *       return dax`EVALUATE ... ${dax.string(period)} ...${optional(!keepsAll(area), () => dax`, ${dax.members("'Shop'[Area]", area)}`)} ...`;
 *     default:
 *       return unserved('module:otherwise', ['parameter:computedDimension']);
 *   }
 * }
 * ```
 */

import type { CompareOp, CompareOutcome, FilterPredicate, Literal, RankForm, SlotForm } from './contract.js';
import { formText, hasNull as normalHasNull, keepsAll as normalKeepsAll, normalise } from './filter.js';
import { DaxLiteralError, formatReal, literalText, readDate, readDateTime } from './literal.js';
import { compare as compareLiterals } from './render.js';

const FRAGMENT: unique symbol = Symbol('DaxFragment');

/** A piece of DAX made by the `dax` tag or an encoder: the only thing a hole of the tag takes. */
export interface DaxFragment {
  readonly [FRAGMENT]: true;
  readonly text: string;
}

/** A query: its text and, where they differ from the fields' declared columns, the columns its result carries them in. */
export interface DaxQuery extends DaxFragment {
  readonly kind: 'query';
  /** Result column names by field key, for the fields this query's result names otherwise. */
  readonly columnNames: Readonly<Record<string, string>>;
  /** The same query, its result carrying these fields under these column names (`[name]`). */
  columns(names: Readonly<Record<string, string>>): DaxQuery;
}

/** No query for this state: the check that names it and the constructs why (a developer replaces it with a query to serve it). */
export interface Unserved {
  readonly kind: 'unserved';
  readonly check: string;
  readonly constructs: readonly string[];
}

/** The module answers the state with no rows, without a query. */
export interface EmptyQuery {
  readonly kind: 'empty';
}

const EMPTY_QUERY: EmptyQuery = Object.freeze({ kind: 'empty' });

function fragment(text: string): DaxFragment {
  return Object.freeze({ [FRAGMENT]: true as const, text });
}

function isFragment(value: unknown): value is DaxFragment {
  return typeof value === 'object' && value !== null && (value as Partial<DaxFragment>)[FRAGMENT] === true;
}

function query(text: string, columnNames: Readonly<Record<string, string>>): DaxQuery {
  return Object.freeze({
    [FRAGMENT]: true as const,
    kind: 'query' as const,
    text,
    columnNames,
    columns: (names: Readonly<Record<string, string>>) => query(text, { ...columnNames, ...names }),
  });
}

function tag(strings: TemplateStringsArray, ...holes: readonly DaxFragment[]): DaxQuery {
  let text = strings[0] ?? '';
  holes.forEach((hole, i) => {
    if (!isFragment(hole)) {
      throw new TypeError(`a hole of a dax template takes a typed fragment (dax.string(…), dax.integer(…), …), not ${typeof hole}`);
    }
    text += hole.text + (strings[i + 1] ?? '');
  });
  return query(text, {});
}

const encode = (value: Literal): DaxFragment => fragment(literalText(value));

/** A filter slot's text for a state (normalised here, as the renderer normalises it), as a fragment. */
const filterSlot = (form: SlotForm, state: FilterPredicate): DaxFragment => fragment(formText(form, normalise(state)));

/**
 * A DAX query written as a tagged template: `dax\`EVALUATE ... ${dax.string(region)}\``. A hole
 * takes only a fragment: an encoder's value, another `dax` text, or `optional(...)`.
 */
export const dax = Object.assign(tag, {
  /** A string, in double quotes, a quote doubled. */
  string: (value: string): DaxFragment => {
    if (typeof value !== 'string') throw new DaxLiteralError(`not a string: ${String(value)}`);
    return encode({ kind: 'string', value });
  },
  /** A 64-bit integer: a safe `number`, or a `bigint`; parenthesised when negative. */
  integer: (value: number | bigint): DaxFragment => encode({ kind: 'integer', value }),
  /** A finite number, in plain decimal notation (`0.0000001`, `1000000000000000000000.0`); parenthesised when negative. */
  real: (value: number): DaxFragment => {
    if (typeof value !== 'number') throw new DaxLiteralError(`not a number: ${String(value)}`);
    return encode({ kind: 'real', value: formatReal(value) });
  },
  /** `TRUE()` or `FALSE()`. */
  boolean: (value: boolean): DaxFragment => {
    if (typeof value !== 'boolean') throw new DaxLiteralError(`not a boolean: ${String(value)}`);
    return encode({ kind: 'boolean', value });
  },
  /** A calendar date `YYYY-MM-DD` from 1900 on, as `DATE(y, m, d)`. */
  date: (value: string): DaxFragment => {
    if (typeof value !== 'string' || readDate(value) === undefined) throw new DaxLiteralError(`not a date: ${String(value)}`);
    return encode({ kind: 'date', value });
  },
  /** A date and time `YYYY-MM-DDTHH:MM:SS` from 1900 on, as `DATE(y, m, d) + TIME(h, m, s)`. */
  dateTime: (value: string): DaxFragment => {
    if (typeof value !== 'string' || value.indexOf('T') !== 10 || readDateTime(value) === undefined) {
      throw new DaxLiteralError(`not a date-time: ${String(value)}`);
    }
    return encode({ kind: 'dateTime', value });
  },
  /**
   * A member list's filter table over column (finished DAX, 'Table'[Column]):
   * TREATAS({…}, column), or FILTER(ALL(column), …) with null or an exclusion. Never for a
   * state that keeps every row: the query leaves the filter out there (optional(!keepsAll(…), …)).
   * @throws {FilterStateError} for a state that keeps every row or is not a member list's.
   */
  members: (column: string, state: FilterPredicate): DaxFragment => filterSlot({ kind: 'members', column }, state),
  /** A Measure Names condition over its result column, using only the supplied domain ids. */
  memberCondition: (column: string, state: FilterPredicate, members: readonly string[]): DaxFragment =>
    fragment(formText({ kind: 'memberCondition', column, members }, state)),
  /** A served state that shows no rows and sends no query. */
  empty: (): EmptyQuery => EMPTY_QUERY,
  /**
   * Selected marks' filter table over columns, in the order of each tuple's values:
   * TREATAS({(…), …}, c1, c2, …). Never for a state that keeps every row.
   * @throws {FilterStateError} for a state that keeps every row, a tuple with a null, or one of another width.
   */
  tuples: (columns: readonly string[], state: FilterPredicate): DaxFragment => filterSlot({ kind: 'tuples', columns: [...columns] }, state),
  /**
   * A range's filter table over column: FILTER(ALL(column), …), null kept or not as the
   * state says; with `rank`, a text bound compares by the rank column (the declared collation's
   * order). Never for a state that keeps every row.
   * @throws {FilterStateError} for a state that keeps every row or is not a range's.
   */
  range: (column: string, state: FilterPredicate, rank?: RankForm): DaxFragment =>
    filterSlot(rank === undefined ? { kind: 'range', column } : { kind: 'range', column, rank }, state),
  /**
   * A range of an aggregate as the condition on its column ([@m1]) in the query's filter of
   * marks. Never for a state that keeps every row.
   * @throws {FilterStateError} for a state that keeps every row or is not a range's.
   */
  measureRange: (column: string, state: FilterPredicate): DaxFragment => filterSlot({ kind: 'measureRange', column }, state),
  /**
   * The guard of a range over column compared by `rank`: the condition that each text bound
   * is a member of the column (so it has a rank), `TRUE()` for a state with no text bound. The
   * query raises an error where it does not hold. Never for a state that keeps every row.
   * @throws {FilterStateError} for a state that keeps every row or is not a range's.
   */
  rankEnds: (column: string, state: FilterPredicate, rank: RankForm): DaxFragment => filterSlot({ kind: 'rankEnds', column, rank }, state),
});

/** Whether a filter's state keeps every row (normalised: `notIn []` keeps every row). @throws {FilterStateError} when it does not normalise. */
export function keepsAll(state: FilterPredicate): boolean {
  return normalKeepsAll(normalise(state));
}

/** Whether a filter's state holds a null member, in a list or in a selected mark. @throws {FilterStateError} when it does not normalise. */
export function hasNull(state: FilterPredicate): boolean {
  return normalHasNull(normalise(state));
}

/**
 * `part` when `when` holds, and nothing otherwise. Give `part` as a function where writing it
 * would throw in the states the group leaves out: a filter slot refuses a state that keeps every
 * row, so `optional(!keepsAll(f), () => dax`…${dax.members(c, f)}`)` writes it only when it holds.
 */
export function optional(when: boolean, part: DaxFragment | (() => DaxFragment)): DaxFragment {
  if (typeof part === 'function') {
    if (!when) return fragment('');
    part = part();
  }
  if (!isFragment(part)) throw new TypeError('optional takes a typed fragment');
  return when ? fragment(part.text) : fragment('');
}

/** No query for a state: `check` names it (`module:…`) and `constructs` say why. */
export function unserved(check: string, constructs: readonly string[]): Unserved {
  return Object.freeze({ kind: 'unserved' as const, check, constructs: Object.freeze([...constructs]) });
}

/** Whether `value` is one of `values`, as the same value (`-0` is not `0`). */
export function oneOf<V>(value: V, values: readonly V[]): boolean {
  return values.some((v) => Object.is(v, value));
}

/**
 * Tableau's comparison of a value with a constant, as the planner folds it: `true`, `false` or
 * `undecided` (text equal only ignoring case; an order of text or booleans). One function per
 * type, so that a date compares by date and text only for equality.
 */
export const compare = {
  string: (value: string, op: CompareOp, constant: string): CompareOutcome =>
    compareLiterals(op, { kind: 'string', value }, { kind: 'string', value: constant }),
  /** Integers, exactly (a `bigint` beyond 2^53). */
  integer: (value: number | bigint, op: CompareOp, constant: number | bigint): CompareOutcome =>
    compareLiterals(op, { kind: 'integer', value }, { kind: 'integer', value: constant }),
  /** Numbers, as reals. */
  real: (value: number | bigint, op: CompareOp, constant: number | bigint): CompareOutcome =>
    compareLiterals(op, { kind: 'real', value: formatReal(Number(value)) }, { kind: 'real', value: formatReal(Number(constant)) }),
  boolean: (value: boolean, op: CompareOp, constant: boolean): CompareOutcome =>
    compareLiterals(op, { kind: 'boolean', value }, { kind: 'boolean', value: constant }),
  date: (value: string, op: CompareOp, constant: string): CompareOutcome =>
    compareLiterals(op, { kind: 'date', value }, { kind: 'date', value: constant }),
  dateTime: (value: string, op: CompareOp, constant: string): CompareOutcome =>
    compareLiterals(op, { kind: 'dateTime', value }, { kind: 'dateTime', value: constant }),
};
