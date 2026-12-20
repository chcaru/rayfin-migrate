/**
 * A query module that reads inputs, as a generated app holds it: code a person can read and
 * change. `query` gets the values of the inputs it names and returns the query for them (a `dax`
 * text) or why there is none (`unserved`); `defineQuery` wraps it so that `useQuery` re-runs the
 * sheet's query exactly when one of those inputs changes.
 */

import { isPredicate, type FilterPredicate, type State } from './contract.js';
import { FILTER_SIZE, FilterStateError, MAX_FILTER_VALUES, filterStateSize, normalise } from './filter.js';
import { unserved, type DaxQuery, type EmptyQuery, type Unserved } from './fragment.js';
import { RenderError, sizeCheck } from './render.js';
import { checkFilterState, fromLiteral, InputPendingError, InputValueError, isFilter, type Filter, type Input, type InputValue, type StoreInput } from '../state/inputs.js';

/** The inputs a module reads, by the key its `query` names them with: parameters, the clock, filters. */
export type ModuleInputs = Readonly<Record<string, StoreInput>>;

/** The values of a module's inputs, by key: a filter's state normalised. */
export type ValuesOf<I extends ModuleInputs> = {
  readonly [K in keyof I]: I[K] extends Filter ? FilterPredicate : I[K] extends Input<infer T> ? InputValue<T> : never;
};

/** A module's query for some values: the text and the columns its result names otherwise, or why there is none. */
export type QueryRendering = DaxQuery | EmptyQuery | Unserved;

/** No variant of the module applies to the values: the module was written for states it does not cover. */
export function noVariant(name: string): never {
  throw new RenderError(`query ${name}: no variant applies to the state`);
}

function filterValue(input: Filter, value: unknown): FilterPredicate {
  try {
    checkFilterState(input, value);
    return normalise(value as FilterPredicate);
  } catch (error) {
    if (!(error instanceof InputValueError || error instanceof FilterStateError)) throw error;
    throw new RenderError(`the state of ${input.id} is not one of its ${input.shape} states: ${error.message}`);
  }
}

/**
 * The values for `inputs`: from `state` (values by input id) when given, otherwise the store's.
 * A filter's state is checked against its shape and types and normalised (sorted in the plan's
 * order, each value once), so that the module's text is one for every order of one selection.
 * @throws {RenderError} for a value missing or not of its input.
 * @throws {InputValueError} reading the store, for an input that holds a refused default (its
 * reason): the sheet's error, while its neighbours render.
 * @throws {InputPendingError} reading the store, for a parameter that waits for its opening value:
 * the sheet is loading.
 */
export function valuesOf<I extends ModuleInputs>(inputs: I, state?: State): ValuesOf<I> {
  const out: Record<string, unknown> = {};
  if (state === undefined) {
    for (const input of Object.values(inputs)) {
      if (!isFilter(input) && input.pending()) throw new InputPendingError(`${input.id} waits for its opening value`);
    }
    for (const input of Object.values(inputs)) {
      const reason = input.refusal();
      if (reason !== undefined) throw new InputValueError(`the saved state is refused: ${reason}`);
    }
  }
  for (const [key, input] of Object.entries(inputs)) {
    if (isFilter(input)) {
      const value = state === undefined ? input.get() : state[input.id];
      if (value === undefined || (state !== undefined && !isPredicate(value))) throw new RenderError(`the state has no filter state for ${input.id}`);
      out[key] = filterValue(input, value);
      continue;
    }
    if (state === undefined) {
      out[key] = input.get();
      continue;
    }
    const literal = state[input.id];
    try {
      if (literal === undefined || isPredicate(literal)) throw new InputValueError('missing');
      out[key] = fromLiteral(input.type, literal);
    } catch (error) {
      if (!(error instanceof InputValueError)) throw error;
      throw new RenderError(`the state has no value of type ${input.type} for ${input.id}`);
    }
  }
  return out as ValuesOf<I>;
}

/**
 * The size rule, checked before a module's query runs: the first filter input (in the module's
 * order) whose state holds more than {@link MAX_FILTER_VALUES} values makes the state unserved,
 * whatever the variants say. `values` are {@link valuesOf}'s.
 */
export function oversized(inputs: ModuleInputs, values: Readonly<Record<string, unknown>>): Unserved | undefined {
  for (const [key, input] of Object.entries(inputs)) {
    if (!isFilter(input)) continue;
    if (filterStateSize(input.shape, input.valueTypes, values[key] as FilterPredicate) > MAX_FILTER_VALUES) {
      return unserved(sizeCheck(input.id), [FILTER_SIZE]);
    }
  }
  return undefined;
}

/** A rendering as the query function returned it, checked: a `dax` text, empty or unserved. */
export function checkRendering(name: string, rendering: unknown): QueryRendering {
  const r = rendering as Partial<QueryRendering> | null | undefined;
  if (r !== null && typeof r === 'object' && (r.kind === 'query' || r.kind === 'empty' || r.kind === 'unserved')) return r as QueryRendering;
  throw new RenderError(`query ${name}: the query function returned no dax text, empty state or unserved(...)`);
}
