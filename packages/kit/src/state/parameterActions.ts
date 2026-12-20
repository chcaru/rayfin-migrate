/**
 * Parameter actions: a selection of marks on a source sheet sets a parameter. `selectOn`
 * hands the selected marks; the action takes the value of its field from each mark
 * and combines them by its aggregation, as the planner's scenario rule does
 * (`crates/pipeline/src/scenario.rs`, `selected_value`): `attr` takes the one value every mark
 * has; `sum`, `min` and `max` combine the marks' numbers (exactly when every one is an integer),
 * skipping nulls; `count` counts them. Selecting nothing clears the action: the parameter keeps
 * its value, or takes the value the workbook assigns. What Tableau does with several distinct
 * values under `attr`, a null under `attr`, or no number to combine is not established, so
 * those are refused and the parameter keeps its value.
 *
 * An action is declared only for a source whose marks carry its field: Tableau's action on a
 * field the marks do not carry sets nothing. Tableau can drop a selection once a parameter
 * action has taken it, and a later clearing then assigns nothing; when it does so is not
 * established, so the planner gates no clearing after a selection, and the app clears as the
 * workbook says when the viewer clears a selection the app still holds.
 */

import type { Selection } from '../grammar/Chart.js';
import type { Member } from '../grammar/scales.js';
import { InputValueError, fromLiteral, valueKey, type Input, type InputType, type InputValue } from './inputs.js';
import { memberLiteral, type InputChanges, type PaneMark, type SelectionAction } from './selection.js';

/** How the selected marks' values combine into the parameter's value. */
export type ParameterCombine = 'attr' | 'sum' | 'min' | 'max' | 'count';

/** What clearing the selection does to the parameter: keep its value, or take a value of its type. */
export type ParameterClearing<T extends InputType = InputType> = { readonly kind: 'keep' } | { readonly kind: 'assign'; readonly value: InputValue<T> };

/** A parameter action as `state/actions.ts` declares it. */
export interface ParameterActionSpec<T extends InputType = InputType> {
  readonly id: string;
  /** The action's name in the workbook. */
  readonly caption: string;
  /** Each source chart whose marks a viewer selects, with the field (the chart's field name) that gives the value. */
  readonly sources: Readonly<Record<string, string>>;
  /** The parameter it sets. */
  readonly parameter: Input<T>;
  readonly combine: ParameterCombine;
  readonly clearing: ParameterClearing<T>;
}

/** A parameter action of the app, as {@link selectOn} applies it. */
export interface ParameterAction<T extends InputType = InputType> extends ParameterActionSpec<T>, SelectionAction {}

const I64_MIN = -(2n ** 63n);
const I64_MAX = 2n ** 63n - 1n;

function numberOf(value: Member, combine: ParameterCombine): number | undefined {
  if (value === null) return undefined;
  if (typeof value === 'number' && Number.isFinite(value)) return value;
  throw new InputValueError(`\`${combine}\` of the selected marks' value ${String(value)} is not planned`);
}

/** `sum`, `min` or `max` of numbers: exactly, as an integer, when every one is an integer. */
function combineNumbers(combine: 'sum' | 'min' | 'max', numbers: readonly number[]): number | bigint {
  if (numbers.every((n) => Number.isSafeInteger(n))) {
    const big = numbers.map((n) => BigInt(n));
    let out: bigint;
    if (combine === 'sum') {
      out = big.reduce((a, b) => a + b, 0n);
      if (out < I64_MIN || out > I64_MAX) throw new InputValueError('the sum of the selected marks\' values overflows');
    } else {
      out = big.reduce((a, b) => ((combine === 'min' ? b < a : b > a) ? b : a));
    }
    return Number.isSafeInteger(Number(out)) ? Number(out) : out;
  }
  if (combine === 'sum') return numbers.reduce((a, b) => a + b, 0);
  return combine === 'min' ? Math.min(...numbers) : Math.max(...numbers);
}

/**
 * The value a parameter action takes from at least one selected mark, before the parameter's
 * domain is checked. @throws {InputValueError} for a mark without the field, a value not of the
 * parameter's type, or a selection the rule refuses.
 */
export function selectedValue<T extends InputType>(spec: Pick<ParameterActionSpec<T>, 'parameter' | 'combine'> & { readonly field: string }, selection: Selection): InputValue<T> {
  const { parameter, field, combine } = spec;
  if (selection.length === 0) throw new InputValueError(`${parameter.caption}: no mark is selected`);
  const values = selection.map((mark) => {
    if (!Object.hasOwn(mark, field)) throw new InputValueError(`${parameter.caption}: a selected mark has no field ${field}`);
    return mark[field] as Member;
  });
  if (combine === 'attr') {
    const distinct = new Map(values.map((v) => [valueKey(v instanceof Date ? v.toISOString() : v), v] as const));
    if (distinct.size > 1) throw new InputValueError(`${parameter.caption}: the selected marks have ${distinct.size} distinct values of ${field}, and what \`attr\` sets then is not established`);
    const [one] = distinct.values();
    if (one === null || one === undefined) throw new InputValueError(`${parameter.caption}: the selected marks' value of ${field} is null`);
    return fromLiteral(parameter.type, memberLiteral(parameter.type, one));
  }
  const numbers = values.map((v) => numberOf(v, combine)).filter((n): n is number => n !== undefined);
  if (combine === 'count') return fromLiteral(parameter.type, memberLiteral(parameter.type, numbers.length));
  if (numbers.length === 0) throw new InputValueError(`${parameter.caption}: the selected marks have no value of ${field} to combine`);
  const out = combineNumbers(combine, numbers);
  if (typeof out === 'bigint') {
    if (parameter.type !== 'integer') throw new InputValueError(`${parameter.caption}: ${out} is not a value of type ${parameter.type}`);
    return out as InputValue<T>;
  }
  return fromLiteral(parameter.type, memberLiteral(parameter.type, out));
}

/** Declares a parameter action over a parameter of the store (`state/actions.ts`). */
export function defineParameterAction<T extends InputType>(spec: ParameterActionSpec<T>): ParameterAction<T> {
  const id = spec.parameter.id;
  const changes = (chart: string, marks: readonly PaneMark[]): InputChanges => {
    if (marks.length === 0) return spec.clearing.kind === 'assign' ? [[id, spec.clearing.value]] : [];
    const field = spec.sources[chart];
    if (field === undefined) throw new InputValueError(`${spec.caption}: ${chart} is not a source of the action`);
    return [[id, selectedValue({ parameter: spec.parameter, field, combine: spec.combine }, marks.map((m) => m.values))]];
  };
  return Object.freeze({ ...spec, changes });
}
