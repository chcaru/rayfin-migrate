/**
 * Rendering a query module for a state, as the planner does (`crates/plan/src/template.rs`):
 * the first variant whose case holds, its template with each slot written from the state, or the
 * constructs that leave the state unserved. No query logic of its own beyond that.
 */

import { isPredicate, type CompareOp, type CompareOutcome, type FilterPredicate, type InputTest, type Literal, type PlanInput, type QueryModule, type ResultColumn, type State, type TemplateSegment } from './contract.js';
import { FILTER_SIZE, FilterStateError, filterStateSize, formText, hasNull, keepsAll, MAX_FILTER_VALUES, measureNamesState, normalise } from './filter.js';
import { DaxLiteralError, inPlanForm, literalText, readReal, sameLiteral, valueText } from './literal.js';

/** A module's query for a state, or why it has none. */
export type Rendering =
  /** The query and the columns of its result. */
  | { readonly kind: 'query'; readonly text: string; readonly result: readonly ResultColumn[] }
  /** The state shows no rows and requires no query. */
  | { readonly kind: 'empty' }
  /** The state is one the module does not serve: the check that names it and the constructs why. */
  | { readonly kind: 'unserved'; readonly check: string; readonly constructs: readonly string[] };

/** The module cannot be rendered for the state: a value is missing or not of its input's type, or no variant applies. */
export class RenderError extends Error {
  override readonly name = 'RenderError';
}

function number(v: Literal): number | undefined {
  if (v.kind === 'integer') return Number(v.value);
  if (v.kind === 'real') return readReal(v.value);
  return undefined;
}

/**
 * Tableau's comparison of two constants: `true`, `false`, or `undecided` when either is null, the
 * types do not compare, or text is equal only ignoring case (Tableau's answer then depends on the
 * data source's collation). Text compares only for equality.
 */
export function compare(op: CompareOp, l: Literal, r: Literal): CompareOutcome {
  if (l.kind === 'null' || r.kind === 'null') return 'undecided';
  let order: number;
  if (l.kind === 'integer' && r.kind === 'integer') {
    const a = BigInt(l.value);
    const b = BigInt(r.value);
    order = a < b ? -1 : a > b ? 1 : 0;
  } else if ((l.kind === 'integer' || l.kind === 'real') && (r.kind === 'integer' || r.kind === 'real')) {
    const a = number(l);
    const b = number(r);
    if (a === undefined || b === undefined) return 'undecided';
    order = a < b ? -1 : a > b ? 1 : 0;
  } else if (l.kind === 'boolean' && r.kind === 'boolean') {
    if (op !== 'eq' && op !== 'ne') return 'undecided';
    order = l.value === r.value ? 0 : 1;
  } else if ((l.kind === 'date' && r.kind === 'date') || (l.kind === 'dateTime' && r.kind === 'dateTime')) {
    order = l.value < r.value ? -1 : l.value > r.value ? 1 : 0;
  } else if (l.kind === 'string' && r.kind === 'string') {
    if (op !== 'eq' && op !== 'ne') return 'undecided';
    if (l.value === r.value) order = 0;
    else if (l.value.toLowerCase() === r.value.toLowerCase()) return 'undecided';
    else order = -1;
  } else {
    return 'undecided';
  }
  const holds = { eq: order === 0, ne: order !== 0, lt: order < 0, le: order <= 0, gt: order > 0, ge: order >= 0 }[op];
  return holds ? 'true' : 'false';
}

/** A filter's state normalised, or `undefined` when it does not normalise. */
function normalised(value: FilterPredicate): FilterPredicate | undefined {
  try {
    return normalise(value);
  } catch (error) {
    if (error instanceof FilterStateError) return undefined;
    throw error;
  }
}

/**
 * Whether `state` passes `test`; a state without a value for the test's input, or with a value of
 * the other kind (a literal for a filter's test, a predicate for a parameter's), does not. A
 * filter's state is tested normalised.
 */
export function holds(test: InputTest, state: State): boolean {
  const value = state[test.input];
  if (value === undefined) return false;
  if (test.kind === 'isEmpty') {
    return isPredicate(value) && (measureNamesState(value, test.members).kind === 'empty') === test.outcome;
  }
  if (test.kind === 'keepsAll' || test.kind === 'hasNull') {
    const p = isPredicate(value) ? normalised(value) : undefined;
    if (p === undefined) return false;
    return (test.kind === 'keepsAll' ? keepsAll(p) : hasNull(p)) === test.outcome;
  }
  if (isPredicate(value)) return false;
  if (test.kind === 'oneOf') return test.values.some((v) => sameLiteral(v, value));
  return compare(test.op, value, test.value) === test.outcome;
}

/** The variant of `module` that applies to `state`: the first with no case, or with a case whose every test holds. */
export function select(module: QueryModule, state: State): QueryModule['variants'][number] | undefined {
  return module.variants.find((v) => {
    const when = v.when ?? [];
    return when.length === 0 || when.some((c) => c.tests.every((t) => holds(t, state)));
  });
}

const OPS: Readonly<Record<CompareOp, string>> = { eq: '=', ne: '<>', lt: '<', le: '<=', gt: '>', ge: '>=' };

/**
 * A test as an unserved check names it: `<id> in {<values>}`, `<id> <op> <value> is <outcome>`,
 * `<id> keeps all is <outcome>` or `<id> has null is <outcome>`.
 */
export function testText(test: InputTest): string {
  const value = (v: Literal): string => valueText(v) ?? 'null';
  switch (test.kind) {
    case 'oneOf':
      return `${test.input} in {${test.values.map(value).join(', ')}}`;
    case 'compare':
      return `${test.input} ${OPS[test.op]} ${value(test.value)} is ${test.outcome}`;
    case 'keepsAll':
      return `${test.input} keeps all is ${String(test.outcome)}`;
    case 'hasNull':
      return `${test.input} has null is ${String(test.outcome)}`;
    case 'isEmpty':
      return `${test.input} is empty is ${String(test.outcome)}`;
  }
}

/** The check that names the states of a module unserved because a filter input's state is past the size bound. */
export function sizeCheck(input: string): string {
  return `module:${input} size`;
}

/**
 * The check that names the states an unserved case covers, as the planner names it
 * (`template::unserved_checks`): `module:` and the case's tests joined by ` and `, or
 * `module:otherwise` for a variant without a case.
 */
export function checkName(tests: readonly InputTest[] | undefined): string {
  return tests === undefined ? 'module:otherwise' : `module:${tests.map(testText).join(' and ')}`;
}

function write(segments: readonly TemplateSegment[], state: State, out: string[]): void {
  for (const segment of segments) {
    switch (segment.kind) {
      case 'text':
        out.push(segment.text);
        break;
      case 'slot': {
        const value = state[segment.input];
        if (value === undefined) throw new RenderError(`the state has no value for ${segment.input}`);
        const wrong = (): never => {
          throw new RenderError(`the state's value for ${segment.input} is not of its slot's kind`);
        };
        if (segment.form.kind === 'literal') {
          out.push(literalText(isPredicate(value) ? wrong() : value));
        } else {
          const p = isPredicate(value) ? value : wrong();
          try {
            out.push(formText(segment.form, p));
          } catch (error) {
            if (error instanceof FilterStateError) throw new RenderError(`${segment.input}: ${error.message}`);
            throw error;
          }
        }
        break;
      }
      case 'optional':
        if (segment.when.every((t) => holds(t, state))) write(segment.segments, state, out);
        break;
    }
  }
}

/**
 * The query of `module` (whose inputs `inputs`, its plan's, describe) in `state`, or the check
 * and constructs that leave the state unserved.
 *
 * A filter's state is normalised first (whoever set it may have left it unsorted, with
 * duplicates); one past {@link MAX_FILTER_VALUES} values is unserved (`module:<id> size`), whatever
 * the variants say.
 *
 * @throws {RenderError} when the module reads an input the plan does not have, the state has no
 *   value of an input's type in the plan's form (no state of a filter's shape and types), no variant
 *   applies, or a filter slot cannot write its state.
 * @throws {DaxLiteralError} when a value has no DAX literal (a date before 1900).
 */
export function render(inputs: readonly PlanInput[], module: QueryModule, state: State): Rendering {
  const normal: Record<string, State[string]> = { ...state };
  let tooLarge: string | undefined;
  for (const { input: id } of module.inputs) {
    const input = inputs.find((i) => i.id === id);
    if (input === undefined) throw new RenderError(`${id} is not an input of the plan`);
    const value = state[id];
    if (input.kind === 'filter') {
      if (value === undefined || !isPredicate(value)) throw new RenderError(`the state has no filter state for ${id}`);
      try {
        if (filterStateSize(input.shape, input.valueTypes, value) > MAX_FILTER_VALUES) tooLarge ??= id;
        normal[id] = normalise(value);
      } catch (error) {
        if (error instanceof FilterStateError) throw new RenderError(`${id}: ${error.message}`);
        throw error;
      }
      continue;
    }
    if (value === undefined || isPredicate(value) || !inPlanForm(value, input.valueType)) {
      throw new RenderError(`the state has no value of type ${input.valueType} for ${id}`);
    }
  }
  if (tooLarge !== undefined) return { kind: 'unserved', check: sizeCheck(tooLarge), constructs: [FILTER_SIZE] };
  state = normal;
  const variant = select(module, state);
  if (variant === undefined) throw new RenderError('no variant applies to the state');
  if (variant.status === 'empty') return { kind: 'empty' };
  if (variant.status === 'unserved') {
    const when = variant.when ?? [];
    const matched = when.find((c) => c.tests.every((t) => holds(t, state)));
    return { kind: 'unserved', check: checkName(when.length === 0 ? undefined : matched?.tests), constructs: variant.constructs };
  }
  const out: string[] = [];
  write(variant.template.segments, state, out);
  return { kind: 'query', text: out.join(''), result: variant.result };
}

export { DaxLiteralError };
