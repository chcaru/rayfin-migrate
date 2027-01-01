/**
 * The app's inputs: one store per app holding the value of every input that a query module
 * reads: a parameter's value, the clock's reading, a filter's state. `state/parameters.ts` and
 * `state/filters.ts` define them with {@link defineParameters} and {@link defineFilters}; sheets
 * read them through `useQuery`, controls through {@link useInput}. Typed get, set and subscribe;
 * a value outside the input's type or domain, or a filter state not of its shape, is refused,
 * never stored.
 */

import { useCallback, useSyncExternalStore } from 'react';
import type { FilterPredicate, FilterShape, Literal, ScalarType } from '../dax/contract.js';
import { FilterStateError, filterStateSize, normalise } from '../dax/filter.js';
import { formatReal, inPlanForm, readReal } from '../dax/literal.js';
import type { Formatter } from '../format.js';
import type { TabularResult } from '../query.js';

/** An input's value type. */
export type InputType = ScalarType;

/**
 * The JavaScript value of a type: text for strings, dates (`YYYY-MM-DD`) and date-times
 * (`YYYY-MM-DDTHH:MM:SS`); a number for numbers (a `bigint` for an integer beyond 2^53); a
 * boolean.
 */
export type InputValue<T extends InputType = InputType> = T extends 'string' | 'date' | 'dateTime'
  ? string
  : T extends 'integer'
    ? number | bigint
    : T extends 'real'
      ? number
      : T extends 'boolean'
        ? boolean
        : never;

/** The values a viewer can choose: any of the type, one of a list, or within a range (bounds included). */
export type InputDomain<T extends InputType = InputType> =
  | { readonly kind: 'any' }
  | { readonly kind: 'list'; readonly values: readonly InputValue<T>[] }
  | {
      readonly kind: 'range';
      readonly min?: InputValue<T>;
      readonly max?: InputValue<T>;
      /** The step a control offers; a value off the step is still accepted, as Tableau accepts it. */
      readonly step?: number | bigint;
    };

/** A parameter of the workbook, as `state/parameters.ts` declares it. */
export interface ParameterSpec<T extends InputType = InputType> {
  /** The input id the plan and its query modules use (the parameter's field). */
  readonly id: string;
  /** The parameter's caption, as the workbook shows it. */
  readonly caption: string;
  readonly type: T;
  readonly domain: InputDomain<T>;
  /** The value in the workbook's saved state. */
  readonly default: InputValue<T>;
  /** How controls and text show a number's value (the parameter's format); default Tableau's automatic format. */
  readonly format?: Formatter;
  /**
   * Where the parameter opens when the workbook opens it on a field's value: a query the app runs
   * against the model at load ({@link openParameters}), or why it cannot (the parameter then holds
   * its saved value refused). Absent, it opens on `default`.
   */
  readonly opening?: ParameterOpening;
}

/** A parameter's opening on a field's value: the query that reads it, or why there is none. */
export type ParameterOpening =
  | {
      readonly kind: 'query';
      /** The query's name (`queries/<query>.dax`). */
      readonly query: string;
      readonly dax: string;
      /** The result column holding the value, as the service names it (`[name]`). */
      readonly column: string;
    }
  | { readonly kind: 'refused'; readonly reason: string };

/** One input of the app's store. */
export interface Input<T extends InputType = InputType> extends ParameterSpec<T> {
  /** The key it is declared under in `state/parameters.ts`. */
  readonly key: string;
  /** The current value. */
  readonly get: () => InputValue<T>;
  /** Sets the value; a value equal to the current one changes nothing and notifies no one. @throws {InputValueError} */
  readonly set: (value: InputValue<T>) => void;
  /** Calls `listener` after each change of this input's value; returns the unsubscribe. */
  readonly subscribe: (listener: () => void) => () => void;
  /** Why the current value is refused, while it is a default outside the input's type or domain; `undefined` otherwise. */
  readonly refusal: () => string | undefined;
  /** Whether the input waits for its opening value ({@link ParameterSpec.opening}): no query reads it until then. */
  readonly pending: () => boolean;
}

/** What sets a filter: a control (one state for every sheet of its filter group), or the filter actions that target one sheet. */
export type FilterSourceSpec = { readonly kind: 'control'; readonly group?: string } | { readonly kind: 'action' };

/** A filter a viewer can change, as `state/filters.ts` declares it. */
export interface FilterSpec<S extends FilterShape = FilterShape> {
  /** The input id the plan and its query modules use (`control:<group>`, `control:<filter>`). */
  readonly id: string;
  /** The filtered field's caption, as the workbook shows it. */
  readonly caption: string;
  /** The states it takes: a member list, tuples of selected marks, a range of a dimension or of an aggregate. */
  readonly shape: S;
  /** The type of a state's values: one per column of a tuple, one otherwise. */
  readonly valueTypes: readonly ScalarType[];
  readonly source: FilterSourceSpec;
  /** The state in the workbook's saved state. */
  readonly default: FilterPredicate;
}

/**
 * One filter of the app's store. Its state is a predicate (`all`, `in`, `notIn`, `empty`,
 * `range`, `tuples`) kept as it was set, in the order of the selection: a module normalises it
 * before it reads it, and a change is a change of the normalised state.
 */
export interface Filter<S extends FilterShape = FilterShape> extends FilterSpec<S> {
  readonly kind: 'filter';
  /** The key it is declared under in `state/filters.ts`. */
  readonly key: string;
  /** The current state. */
  readonly get: () => FilterPredicate;
  /** Sets the state; one that normalises to the current one changes nothing and notifies no one. @throws {InputValueError} */
  readonly set: (state: FilterPredicate) => void;
  /** Calls `listener` after each change of this filter's state; returns the unsubscribe. */
  readonly subscribe: (listener: () => void) => () => void;
  /** Why the current state is refused, while it is a default that is not a state of its shape; `undefined` otherwise. */
  readonly refusal: () => string | undefined;
}

/** Anything a module reads from the store: a parameter or the clock ({@link Input}), or a filter. */
export type StoreInput = Input | Filter;

/** Whether `input` is a filter. */
export function isFilter(input: StoreInput): input is Filter {
  return (input as Partial<Filter>).kind === 'filter';
}

/** A value outside an input's type or domain. */
export class InputValueError extends Error {
  override readonly name: string = 'InputValueError';
}

/** A sheet reads a parameter whose opening value the app has not read yet: the sheet is loading, not failed. */
export class InputPendingError extends InputValueError {
  override readonly name: string = 'InputPendingError';
}

/** A key that is equal exactly for equal values: an integer alike as `number` or `bigint`, `-0` apart from `0`. */
export function valueKey(value: unknown): string {
  return JSON.stringify(value, (_k, v: unknown) => {
    if (typeof v === 'bigint') return { int: v.toString() };
    if (typeof v === 'number') return Object.is(v, -0) ? { neg0: true } : Number.isInteger(v) ? { int: String(v) } : v;
    return v;
  });
}

/** Checks a state against a filter's shape and types. @throws {InputValueError} */
export function checkFilterState(spec: FilterSpec, state: unknown): void {
  try {
    if (state === null || typeof state !== 'object') throw new FilterStateError('not a filter state');
    filterStateSize(spec.shape, spec.valueTypes, state as FilterPredicate);
  } catch (error) {
    if (error instanceof FilterStateError) throw new InputValueError(`${spec.caption}: ${error.message}`);
    throw error;
  }
}

/** Whether two states of a filter are the same once normalised. */
export function sameFilterState(a: FilterPredicate, b: FilterPredicate): boolean {
  return valueKey(normalise(a)) === valueKey(normalise(b));
}

/** Whether two values of an input are the same value (`-0` is not `0`; an integer as number or bigint alike). */
export function sameValue(a: unknown, b: unknown): boolean {
  if ((typeof a === 'bigint' || typeof a === 'number') && (typeof b === 'bigint' || typeof b === 'number')) {
    if (typeof a === 'number' && typeof b === 'number') return Object.is(a, b);
    const ai = typeof a === 'bigint' || Number.isInteger(a);
    const bi = typeof b === 'bigint' || Number.isInteger(b);
    return ai && bi && BigInt(a) === BigInt(b);
  }
  return Object.is(a, b);
}

/** The literal of a value of type `type`, in the plan's form. @throws {InputValueError} when it is not one. */
export function toLiteral(type: InputType, value: unknown): Literal {
  const bad = (): never => {
    throw new InputValueError(`not a value of type ${type}: ${String(value)}`);
  };
  let out: Literal;
  switch (type) {
    case 'string':
      out = typeof value === 'string' ? { kind: 'string', value } : bad();
      break;
    case 'integer':
      out = typeof value === 'bigint' || typeof value === 'number' ? { kind: 'integer', value } : bad();
      break;
    case 'real':
      out = typeof value === 'number' && Number.isFinite(value) ? { kind: 'real', value: formatReal(value) } : bad();
      break;
    case 'boolean':
      out = typeof value === 'boolean' ? { kind: 'boolean', value } : bad();
      break;
    case 'date':
      out = typeof value === 'string' ? { kind: 'date', value } : bad();
      break;
    case 'dateTime':
      out = typeof value === 'string' ? { kind: 'dateTime', value } : bad();
      break;
  }
  return inPlanForm(out, type) ? out : bad();
}

function bigintText(_key: string, value: unknown): unknown {
  return typeof value === 'bigint' ? value.toString() : value;
}

/** The value of a literal of type `type`. @throws {InputValueError} when it is not one in the plan's form. */
export function fromLiteral<T extends InputType>(type: T, literal: Literal): InputValue<T> {
  if (!inPlanForm(literal, type)) throw new InputValueError(`not a value of type ${type}: ${JSON.stringify(literal, bigintText)}`);
  switch (literal.kind) {
    case 'integer':
      return (typeof literal.value === 'bigint' && Number.isSafeInteger(Number(literal.value)) ? Number(literal.value) : literal.value) as InputValue<T>;
    case 'real':
      return readReal(literal.value) as InputValue<T>;
    case 'null':
      throw new InputValueError(`not a value of type ${type}: null`);
    default:
      return literal.value as InputValue<T>;
  }
}

function order(type: InputType, a: unknown, b: unknown): number {
  if (type === 'integer' || type === 'real') {
    if (typeof a === 'bigint' || typeof b === 'bigint') {
      const x = BigInt(a as bigint | number);
      const y = BigInt(b as bigint | number);
      return x < y ? -1 : x > y ? 1 : 0;
    }
    return (a as number) - (b as number);
  }
  const x = String(a);
  const y = String(b);
  return x < y ? -1 : x > y ? 1 : 0;
}

/** Checks `value` against an input's type and domain. @throws {InputValueError} */
export function checkValue(spec: ParameterSpec, value: unknown): void {
  toLiteral(spec.type, value);
  const domain = spec.domain;
  if (domain.kind === 'list' && !domain.values.some((v) => sameValue(v, value))) {
    throw new InputValueError(`${spec.caption}: ${String(value)} is not one of its values`);
  }
  if (domain.kind === 'range') {
    if (domain.min !== undefined && order(spec.type, value, domain.min) < 0) throw new InputValueError(`${spec.caption}: ${String(value)} is below ${String(domain.min)}`);
    if (domain.max !== undefined && order(spec.type, value, domain.max) > 0) throw new InputValueError(`${spec.caption}: ${String(value)} is above ${String(domain.max)}`);
  }
}

function specOf(spec: ParameterSpec): ParameterSpec {
  const { id, caption, type, domain, default: saved, format, opening } = spec;
  return { id, caption, type, domain, default: saved, ...(format === undefined ? {} : { format }), ...(opening === undefined ? {} : { opening }) };
}

/** A date or date-time as the service returns it: `YYYY-MM-DD`, then optionally `THH:MM:SS` and a fraction of zeros, no zone. */
const SERVICE_DATE_TIME = /^(\d{4}-\d{2}-\d{2})(?:T(\d{2}:\d{2}:\d{2})(?:\.0*)?)?$/;

/** The value of type `type` an opening query's cell holds. @throws {InputValueError} when it holds none. */
function openingValue(type: InputType, cell: unknown): unknown {
  const bad = (): never => {
    throw new InputValueError(`the opening query returned ${JSON.stringify(cell, bigintText)}, not a value of type ${type}`);
  };
  switch (type) {
    case 'date':
    case 'dateTime': {
      const match = typeof cell === 'string' ? SERVICE_DATE_TIME.exec(cell) : null;
      if (match === null) return bad();
      const day = match[1] ?? '';
      const time = match[2];
      if (type === 'date') return time === undefined || time === '00:00:00' ? day : bad();
      return `${day}T${time ?? '00:00:00'}`;
    }
    case 'integer':
      return typeof cell === 'bigint' || (typeof cell === 'number' && Number.isInteger(cell)) ? cell : bad();
    case 'real':
      return typeof cell === 'number' && Number.isFinite(cell) ? cell : bad();
    case 'string':
      return typeof cell === 'string' ? cell : bad();
    case 'boolean':
      return typeof cell === 'boolean' ? cell : bad();
  }
}

/** What an opening query answered: its result, or the error it failed with. */
export type OpeningAnswer = { readonly table: TabularResult } | { readonly error: unknown };

/** The input id of the clock's date, `TODAY()`. */
export const CLOCK_TODAY = 'clock:TODAY';
/** The input id of the clock's date-time, `NOW()`. */
export const CLOCK_NOW = 'clock:NOW';

/** The wall-clock reading of `at` in the IANA time zone `timeZone`, to the second: `YYYY-MM-DDTHH:MM:SS`. @throws {RangeError} for a zone the runtime does not know. */
export function clockReading(at: Date, timeZone: string): string {
  const parts = new Intl.DateTimeFormat('en-US', {
    timeZone,
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hourCycle: 'h23',
  }).formatToParts(at);
  const part = (type: Intl.DateTimeFormatPartTypes): string => parts.find((p) => p.type === type)?.value ?? '';
  return `${part('year').padStart(4, '0')}-${part('month')}-${part('day')}T${part('hour')}:${part('minute')}:${part('second')}`;
}

/** `timeZone` as the runtime names it (`utc` is `UTC`). @throws {RangeError} for a zone the runtime does not know. */
function canonicalZone(timeZone: string): string {
  return new Intl.DateTimeFormat('en-US', { timeZone }).resolvedOptions().timeZone;
}

/** The app's inputs. One per app: {@link inputs}. */
export class InputStore {
  readonly #inputs = new Map<string, StoreInput>();
  readonly #values = new Map<string, unknown>();
  readonly #listeners = new Map<string, Set<() => void>>();
  /** The listeners to every input, whenever it was defined ({@link InputStore.subscribeAll}). */
  readonly #every = new Set<() => void>();
  /** Why each default the store refused is refused, by input id: the input holds it until a valid value is set. */
  readonly #refused = new Map<string, string>();
  /** The opening queries not answered yet, by input id: each sheet that reads one waits. */
  readonly #pending = new Map<string, Extract<ParameterOpening, { kind: 'query' }>>();
  /** The opening queries sent ({@link InputStore.openings}), by input id. */
  readonly #sent = new Set<string>();
  /** The value each opening query answered, by input id: where the input opens and resets to. */
  readonly #opened = new Map<string, unknown>();
  /** The clock, once a module reads it: where readings come from, and whether a fixture or gate pinned it. */
  #clock: { now: () => Date; pinned: boolean } | undefined;
  /** The IANA time zone the clock is read in: the Tableau site's, which the app sets. */
  #zone: string | undefined;

  /**
   * Adds an input; defining the same input again (a module reloaded) returns the one already there.
   * A default outside the domain does not throw, so the page still loads: the input holds it
   * refused ({@link InputStore.refusal}), and each module that reads it reports that sheet's
   * error, until a valid value is set.
   * @throws {Error} when the key or id is taken by another input.
   */
  define<T extends InputType>(key: string, spec: ParameterSpec<T>): Input<T> {
    const existing = this.#inputs.get(spec.id);
    if (existing !== undefined) {
      const same = !isFilter(existing) && existing.key === key && JSON.stringify(specOf(existing), bigintText) === JSON.stringify(specOf(spec), bigintText);
      if (same) return existing as unknown as Input<T>;
      throw new Error(`input ${spec.id} is already defined differently`);
    }
    if ([...this.#inputs.values()].some((i) => i.key === key)) throw new Error(`an input is already defined as ${key}`);
    this.#check(spec.id, () => checkValue(spec, spec.default));
    if (spec.opening?.kind === 'query') this.#pending.set(spec.id, spec.opening);
    if (spec.opening?.kind === 'refused') this.#refused.set(spec.id, spec.opening.reason);
    const input: Input<T> = Object.freeze({
      ...spec,
      key,
      get: () => this.get(spec.id) as InputValue<T>,
      set: (value: InputValue<T>) => this.set(spec.id, value),
      subscribe: (listener: () => void) => this.subscribe([spec.id], listener),
      refusal: () => this.refusal(spec.id),
      pending: () => this.pending(spec.id),
    });
    this.#inputs.set(spec.id, input);
    this.#values.set(spec.id, spec.default);
    return input;
  }

  /**
   * Adds a filter; defining the same filter again (a module reloaded) returns the one already there.
   * A default that is not a state of its shape is held refused, as {@link InputStore.define}.
   * @throws {Error} when the key or id is taken by another input.
   */
  defineFilter<S extends FilterShape>(key: string, spec: FilterSpec<S>): Filter<S> {
    const existing = this.#inputs.get(spec.id);
    const specKey = (s: FilterSpec): string => valueKey([s.id, s.caption, s.shape, s.valueTypes, s.source, s.default]);
    if (existing !== undefined) {
      if (isFilter(existing) && existing.key === key && specKey(existing) === specKey(spec)) return existing as unknown as Filter<S>;
      throw new Error(`input ${spec.id} is already defined differently`);
    }
    if ([...this.#inputs.values()].some((i) => i.key === key)) throw new Error(`an input is already defined as ${key}`);
    this.#check(spec.id, () => checkFilterState(spec, spec.default));
    const filter: Filter<S> = Object.freeze({
      ...spec,
      kind: 'filter' as const,
      key,
      get: () => this.get(spec.id) as FilterPredicate,
      set: (state: FilterPredicate) => this.set(spec.id, state),
      subscribe: (listener: () => void) => this.subscribe([spec.id], listener),
      refusal: () => this.refusal(spec.id),
    });
    this.#inputs.set(spec.id, filter);
    this.#values.set(spec.id, spec.default);
    return filter;
  }

  /** Runs a default's check; an {@link InputValueError} is recorded as the input's refusal. */
  #check(id: string, check: () => void): void {
    try {
      check();
    } catch (error) {
      if (!(error instanceof InputValueError)) throw error;
      this.#refused.set(id, error.message);
    }
  }

  /** Why input `id`'s current value is refused: while it holds a default outside its type or domain, or the saved value of an opening that failed. `undefined` otherwise. */
  refusal(id: string): string | undefined {
    const reason = this.#refused.get(id);
    const input = this.#inputs.get(id);
    if (reason === undefined || input === undefined) return undefined;
    return this.#same(id, this.#values.get(id), input.default) ? reason : undefined;
  }

  /** Whether input `id` waits for its opening value: until its opening query answers or a value is set. */
  pending(id: string): boolean {
    return this.#pending.has(id);
  }

  /**
   * The opening queries to send, each once (a second call, as under React's strict mode, returns
   * none of those already returned): the inputs that wait for one, by id.
   */
  openings(): readonly (readonly [string, Extract<ParameterOpening, { kind: 'query' }>])[] {
    const out = [...this.#pending].filter(([id]) => !this.#sent.has(id));
    for (const [id] of out) this.#sent.add(id);
    return out;
  }

  /**
   * Opens input `id` on its opening query's answer: one row whose column holds a value of the
   * input's type and domain. Any other answer (no row, several, a blank, an error) never falls back
   * to the saved value in silence: the input holds it refused (`parameter:fieldDefault`), so each
   * sheet that reads it reports why, while it holds that value. An answer after a viewer's change
   * is ignored: the change wins. Either way its subscribers are called.
   */
  open(id: string, answer: OpeningAnswer): void {
    const opening = this.#pending.get(id);
    const input = this.#inputs.get(id);
    if (opening === undefined || input === undefined || isFilter(input)) return;
    this.#pending.delete(id);
    let value: unknown;
    try {
      value = this.#openingValue(input, opening, answer);
    } catch (error) {
      const why = error instanceof Error ? error.message : String(error);
      this.#refused.set(id, `parameter:fieldDefault: ${input.caption} opens on a field's value, which the model did not give: ${why}`);
      this.#notify([id]);
      return;
    }
    this.#opened.set(id, value);
    if (this.#same(id, this.#values.get(id), value)) this.#notify([id]);
    else this.#apply([[id, value]]);
  }

  #openingValue(input: Input, opening: Extract<ParameterOpening, { kind: 'query' }>, answer: OpeningAnswer): unknown {
    if ('error' in answer) throw answer.error instanceof Error ? answer.error : new Error(String(answer.error));
    const { table } = answer;
    const missing = (table as { readonly missing?: { readonly message?: unknown } }).missing;
    if (missing !== undefined && typeof missing.message === 'string') throw new InputValueError(`the opening query has no answer: ${missing.message}`);
    const column = table.columns.findIndex((c) => c.name === opening.column);
    if (column < 0) throw new InputValueError(`the opening query returned no column ${opening.column}`);
    if (table.rows.length !== 1) throw new InputValueError(`the opening query returned ${table.rows.length} rows, not one`);
    const cell = table.rows[0]?.[column];
    if (cell === null || cell === undefined) throw new InputValueError('the opening query returned a blank');
    const value = openingValue(input.type, cell);
    checkValue(input, value);
    return value;
  }

  /** Calls each subscriber of any of `ids` once, with no value changed: a pending input opened on its value, or refused. */
  #notify(ids: readonly string[]): void {
    const called = new Set<() => void>();
    for (const id of ids) for (const listener of this.#listeners.get(id) ?? []) called.add(listener);
    for (const listener of called) listener();
  }

  /** Where input `id` opens: its opening value once read, its default otherwise. */
  #base(input: StoreInput): unknown {
    return this.#opened.has(input.id) ? this.#opened.get(input.id) : input.default;
  }

  /** The input of id `id`. */
  byId(id: string): StoreInput | undefined {
    return this.#inputs.get(id);
  }

  /** Every input, in the order defined. */
  all(): readonly StoreInput[] {
    return [...this.#inputs.values()];
  }

  /** Whether `a` and `b` are the same value of input `id`: for a filter, the same state normalised (a refused default compared as written). */
  #same(id: string, a: unknown, b: unknown): boolean {
    const input = this.#inputs.get(id);
    if (input !== undefined && isFilter(input)) {
      try {
        return sameFilterState(a as FilterPredicate, b as FilterPredicate);
      } catch {
        return valueKey(a) === valueKey(b);
      }
    }
    return sameValue(a, b);
  }

  /** The value of input `id`. @throws {Error} when there is no such input. */
  get(id: string): unknown {
    if (!this.#inputs.has(id)) throw new Error(`no input ${id}`);
    return this.#values.get(id);
  }

  /**
   * Sets input `id` and notifies its subscribers, unless the value is the current one. The first
   * change after midnight (in the clock's zone) also reads the clock again, in the same change.
   * @throws {InputValueError}
   * @throws {Error} for the clock's inputs, which only {@link InputStore.readClock} and {@link InputStore.pinClock} set.
   */
  set(id: string, value: unknown): void {
    const input = this.#inputs.get(id);
    if (input === undefined) throw new Error(`no input ${id}`);
    if (id === CLOCK_TODAY || id === CLOCK_NOW) throw new Error(`${id} is the clock's: read it with clock.read()`);
    if (isFilter(input)) checkFilterState(input, value);
    else checkValue(input, value);
    const waited = this.#pending.delete(id);
    if (this.#same(id, this.#values.get(id), value)) {
      if (waited) this.#notify([id]);
      return;
    }
    this.#apply([[id, value], ...this.#rollover()]);
  }

  /** Sets several inputs (each checked first) as one change: each subscriber of any of them is called once. @throws {InputValueError} */
  setMany(changes: readonly (readonly [string, unknown])[]): void {
    for (const [id, value] of changes) {
      const input = this.#inputs.get(id);
      if (input === undefined) throw new Error(`no input ${id}`);
      if (id === CLOCK_TODAY || id === CLOCK_NOW) throw new Error(`${id} is the clock's: read it with clock.read()`);
      if (isFilter(input)) checkFilterState(input, value);
      else checkValue(input, value);
    }
    const waited = changes.filter(([id]) => this.#pending.delete(id)).map(([id]) => id);
    const changed = changes.filter(([id, value]) => !this.#same(id, this.#values.get(id), value));
    if (changed.length > 0) this.#apply([...changed, ...this.#rollover()]);
    const unchanged = waited.filter((id) => !changed.some(([c]) => c === id));
    if (unchanged.length > 0) this.#notify(unchanged);
  }

  /** Sets every value of `changes` (checked), then calls each subscriber of any of them once. */
  #apply(changes: readonly (readonly [string, unknown])[]): void {
    const called = new Set<() => void>();
    for (const [id, value] of changes) {
      if (this.#same(id, this.#values.get(id), value)) continue;
      this.#values.set(id, value);
      for (const listener of this.#listeners.get(id) ?? []) called.add(listener);
      for (const listener of this.#every) called.add(listener);
    }
    for (const listener of called) listener();
  }

  /** The clock's inputs for a reading: `clock:NOW`, and `clock:TODAY` its date. */
  #reading(reading: string): (readonly [string, unknown])[] {
    const out: (readonly [string, unknown])[] = [];
    if (this.#inputs.has(CLOCK_NOW)) out.push([CLOCK_NOW, reading]);
    if (this.#inputs.has(CLOCK_TODAY)) out.push([CLOCK_TODAY, reading.slice(0, 10)]);
    return out;
  }

  /** A new reading when a day has begun in the clock's zone since the last one (and the clock is not pinned); none otherwise. */
  #rollover(): (readonly [string, unknown])[] {
    const clock = this.#clock;
    if (clock === undefined || clock.pinned) return [];
    const reading = this.#read(clock.now());
    const last = this.#values.get(CLOCK_TODAY) ?? String(this.#values.get(CLOCK_NOW)).slice(0, 10);
    return reading.slice(0, 10) === last ? [] : this.#reading(reading);
  }

  /** `at` on the wall clock of the clock's zone. @throws {Error} when the app has not set the zone. */
  #read(at: Date): string {
    if (this.#zone === undefined) {
      throw new Error("the clock has no time zone: TODAY() and NOW() read it in the Tableau site's zone, which the app sets with clock.setZone()");
    }
    return clockReading(at, this.#zone);
  }

  /**
   * Sets the IANA time zone the clock is read in: the Tableau site's (the plan's), never the
   * viewer's. Setting the zone it has again does nothing.
   * @throws {RangeError} for a zone the runtime does not know.
   * @throws {Error} when the clock already has another zone.
   */
  setClockZone(timeZone: string): void {
    const zone = canonicalZone(timeZone);
    if (this.#zone !== undefined && this.#zone !== zone) throw new Error(`the clock's time zone is ${this.#zone}, not ${zone}`);
    this.#zone = zone;
  }

  /** The IANA time zone the clock is read in, once the app has set it. */
  get clockZone(): string | undefined {
    return this.#zone;
  }

  /**
   * Adds the clock's inputs, `clock:TODAY` (a date) and `clock:NOW` (a date-time), both from one
   * reading of `now` in the clock's zone; defining them again returns the ones there.
   * @throws {Error} when the app has not set the clock's zone ({@link InputStore.setClockZone}).
   */
  defineClock(now: () => Date = () => new Date()): { readonly today: Input<'date'>; readonly now: Input<'dateTime'> } {
    const existing = { today: this.#inputs.get(CLOCK_TODAY), now: this.#inputs.get(CLOCK_NOW) };
    if (existing.today !== undefined && existing.now !== undefined) {
      return existing as unknown as { today: Input<'date'>; now: Input<'dateTime'> };
    }
    const reading = this.#read(now());
    this.#clock = { now, pinned: false };
    return this.#defineClockInputs(reading);
  }

  #defineClockInputs(reading: string): { readonly today: Input<'date'>; readonly now: Input<'dateTime'> } {
    const today = this.define('clock.today', { id: CLOCK_TODAY, caption: 'TODAY()', type: 'date', domain: { kind: 'any' }, default: reading.slice(0, 10) });
    const nowInput = this.define('clock.now', { id: CLOCK_NOW, caption: 'NOW()', type: 'dateTime', domain: { kind: 'any' }, default: reading });
    return { today, now: nowInput };
  }

  /** Reads the clock again (a refresh), unless it is pinned: one change of both its inputs. */
  readClock(): void {
    const clock = this.#clock;
    if (clock === undefined || clock.pinned) return;
    this.#apply(this.#reading(this.#read(clock.now())));
  }

  /** Fixes the clock at `reading` (`YYYY-MM-DDTHH:MM:SS`, the wall clock of the plan's zone), as the plan read it: for fixtures and gates. @throws {InputValueError} */
  pinClock(reading: string): void {
    toLiteral('dateTime', reading);
    if (this.#clock === undefined) {
      this.#clock = { now: () => new Date(), pinned: true };
      this.#defineClockInputs(reading);
    }
    this.#clock.pinned = true;
    this.#apply(this.#reading(reading));
  }

  /** Calls `listener` after a change of any of the inputs `ids`; returns the unsubscribe. */
  subscribe(ids: readonly string[], listener: () => void): () => void {
    const wrapped = (): void => listener();
    for (const id of ids) {
      let set = this.#listeners.get(id);
      if (set === undefined) {
        set = new Set();
        this.#listeners.set(id, set);
      }
      set.add(wrapped);
    }
    return () => {
      for (const id of ids) this.#listeners.get(id)?.delete(wrapped);
    };
  }

  /** Calls `listener` after a change of any input's value, also of an input defined later; returns the unsubscribe. */
  subscribeAll(listener: () => void): () => void {
    this.#every.add(listener);
    return () => { this.#every.delete(listener); };
  }

  /** The current value of every input, by id. */
  snapshot(): Readonly<Record<string, unknown>> {
    return Object.fromEntries(this.#values);
  }

  /** Every parameter and filter back to where it opens (its opening value once read, else the workbook's saved state), in one change; the clock keeps its reading. */
  reset(): void {
    const changes = [...this.#inputs.values()].filter((i) => i.id !== CLOCK_TODAY && i.id !== CLOCK_NOW).map((i) => [i.id, this.#base(i)] as const);
    this.#apply([...changes, ...this.#rollover()]);
  }

  /** Whether a parameter or filter holds another value than {@link InputStore.reset} gives it; the clock's reading is none. */
  get moved(): boolean {
    return [...this.#inputs.values()].some((i) => i.id !== CLOCK_TODAY && i.id !== CLOCK_NOW && !this.#same(i.id, this.#values.get(i.id), this.#base(i)));
  }
}

/** The app's store. */
export const inputs = new InputStore();

/**
 * The clock, as the app reads it: `today` (`TODAY()`, the date) and `now` (`NOW()`, to the
 * second), from one reading at page load on the wall clock of the Tableau site's time zone, which
 * the app sets first (`setZone`, the plan's; reading the clock without it throws). The reading stays until the viewer refreshes
 * (`read()`) or, after midnight, changes any input: nothing re-queries by itself. A module names
 * `clock.today` or `clock.now` among its inputs as it names a parameter.
 */
export const clock = {
  get today(): Input<'date'> {
    return inputs.defineClock().today;
  },
  get now(): Input<'dateTime'> {
    return inputs.defineClock().now;
  },
  /** Reads the clock again: the sheets that read it query again. */
  read(): void {
    inputs.readClock();
  },
  /** Sets the IANA time zone the clock is read in: the Tableau site's, as the plan says (`state/clock.ts`). @throws {RangeError} @throws {Error} */
  setZone(timeZone: string): void {
    inputs.setClockZone(timeZone);
  },
  /** Fixes the clock at a reading (`YYYY-MM-DDTHH:MM:SS`, the zone's wall clock): the fixture build pins the plan's. */
  pin(reading: string): void {
    inputs.pinClock(reading);
  },
};

/** The handles of {@link defineParameters}, typed by each declaration's `type`. */
export type ParametersOf<S extends Readonly<Record<string, ParameterSpec>>> = {
  readonly [K in keyof S & string]: Input<S[K]['type']>;
};

/**
 * Declares the workbook's parameters in the app's store (`state/parameters.ts`) and returns a
 * typed handle for each. A default outside its domain is held refused, not thrown: the page
 * loads, and each sheet that reads it shows its error ({@link InputStore.define}).
 */
export function defineParameters<const S extends Readonly<Record<string, ParameterSpec>>>(specs: S): ParametersOf<S> {
  const out: Record<string, Input> = {};
  for (const [key, spec] of Object.entries(specs)) out[key] = inputs.define(key, spec);
  return Object.freeze(out) as ParametersOf<S>;
}

/** The handles of {@link defineFilters}, typed by each declaration's `shape`. */
export type FiltersOf<S extends Readonly<Record<string, FilterSpec>>> = {
  readonly [K in keyof S & string]: Filter<S[K]['shape']>;
};

/**
 * Declares the filters a viewer can change in the app's store (`state/filters.ts`), one per
 * filter control (shared by every sheet of its filter group) and one per target of filter
 * actions, and returns a typed handle for each. A default that is not a state of its shape is
 * held refused, as {@link defineParameters}.
 */
export function defineFilters<const S extends Readonly<Record<string, FilterSpec>>>(specs: S): FiltersOf<S> {
  const out: Record<string, Filter> = {};
  for (const [key, spec] of Object.entries(specs)) out[key] = inputs.defineFilter(key, spec);
  return Object.freeze(out) as FiltersOf<S>;
}

/**
 * An input's value (a filter's state) and its setter, for a control: re-renders on a change of
 * this input only.
 */
export function useInput<T extends InputType>(input: Input<T>): readonly [InputValue<T>, (value: InputValue<T>) => void];
export function useInput<S extends FilterShape>(input: Filter<S>): readonly [FilterPredicate, (state: FilterPredicate) => void];
export function useInput(input: StoreInput): readonly [unknown, (value: never) => void] {
  const get = input.get as () => unknown;
  const value = useSyncExternalStore(input.subscribe, get, get);
  const set = useCallback((v: never) => (input.set as (value: unknown) => void)(v), [input]);
  return [value, set] as const;
}
