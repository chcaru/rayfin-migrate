/**
 * The query-module contract as the planner writes it (`rfm_ir::plan`: `PlanInput`, `QueryModule`
 * and what they hold), in its JSON form. `render` in `./render.ts` reads it; generated apps hold
 * the same thing as code (see `./fragment.ts`).
 */

/** A value's type. */
export type ScalarType = 'string' | 'integer' | 'real' | 'boolean' | 'date' | 'dateTime';

/**
 * A typed value. An integer is a `number` when it is a safe integer and a `bigint` otherwise (read
 * the JSON with {@link parseContract} to keep every digit); a real is its text in the plan's one
 * form (`1.5`, `1e-7`, `-0.0`); a date is `YYYY-MM-DD`; a date-time `YYYY-MM-DDTHH:MM:SS`.
 */
export type Literal =
  | { readonly kind: 'null' }
  | { readonly kind: 'boolean'; readonly value: boolean }
  | { readonly kind: 'integer'; readonly value: number | bigint }
  | { readonly kind: 'real'; readonly value: string }
  | { readonly kind: 'string'; readonly value: string }
  | { readonly kind: 'date'; readonly value: string }
  | { readonly kind: 'dateTime'; readonly value: string };

/** The values a viewer can choose. */
export type ParameterDomain =
  | { readonly kind: 'any' }
  | { readonly kind: 'list'; readonly values: readonly Literal[] }
  | { readonly kind: 'range'; readonly min?: Literal; readonly max?: Literal; readonly step?: Literal };

/** A parameter of the workbook. */
export interface ParameterInput {
  readonly kind: 'parameter';
  readonly id: string;
  readonly parameter: string;
  readonly caption: string;
  readonly valueType: ScalarType;
  readonly domain: ParameterDomain;
  readonly default: Literal;
  /** What the workbook does not hold of the domain or the value (the plan's `Unread`); the renderer does not read it. */
  readonly unread?: readonly { readonly construct: string; readonly field?: string; readonly message: string }[];
}

/** A reading of the clock (`clock:TODAY`, `clock:NOW`). Only the fields the renderer reads are typed. */
export interface ClockInput {
  readonly kind: 'clock';
  readonly id: string;
  readonly valueType: ScalarType;
  readonly default: Literal;
}

/**
 * What a filter input's state is: every row (`all`), none (`empty`), a member list (`in`,
 * `notIn`), a range (each bound optional; `keepNull` keeps the rows whose value is null), or
 * tuples of several columns. The plan writes it normalised; whoever sets it need not (see
 * `./filter.ts`).
 */
export type FilterPredicate =
  | { readonly kind: 'all' }
  | { readonly kind: 'empty' }
  | { readonly kind: 'in'; readonly values: readonly Literal[] }
  | { readonly kind: 'notIn'; readonly values: readonly Literal[] }
  | { readonly kind: 'range'; readonly min?: Literal; readonly max?: Literal; readonly keepNull?: boolean }
  | { readonly kind: 'tuples'; readonly rows: readonly (readonly Literal[])[] };

/** The predicates a filter input takes, and the slot form that writes them. */
export type FilterShape = 'members' | 'tuples' | 'range' | 'measureRange';

/** What sets a filter input: a control (shared through its filter group) or the filter actions on one worksheet. */
export type FilterSource =
  | { readonly kind: 'control'; readonly group?: string; readonly filters: readonly string[]; readonly worksheets: readonly string[] }
  | { readonly kind: 'action'; readonly actions: readonly string[]; readonly worksheet: string };

/** A filter a viewer can change: its state is a {@link FilterPredicate} of its shape. */
export interface FilterInput {
  readonly kind: 'filter';
  readonly id: string;
  readonly caption: string;
  readonly shape: FilterShape;
  /** One type per column of a `tuples` shape (in the tuples' order); one otherwise. */
  readonly valueTypes: readonly ScalarType[];
  readonly source: FilterSource;
  /** The state in the workbook's saved state, normalised. */
  readonly default: FilterPredicate;
}

/** An input of the workbook: a parameter, a reading of the clock, or a filter. */
export type PlanInput = ParameterInput | ClockInput | FilterInput;

/** A comparison a test can make. */
export type CompareOp = 'eq' | 'ne' | 'lt' | 'le' | 'gt' | 'ge';

/** The outcome of a comparison: Tableau's answer, or none when it depends on case or a null. */
export type CompareOutcome = 'true' | 'false' | 'undecided';

/** A test of one input's value in a state. */
export type InputTest =
  | { readonly kind: 'oneOf'; readonly input: string; readonly values: readonly Literal[] }
  | {
      readonly kind: 'compare';
      readonly input: string;
      readonly op: CompareOp;
      readonly value: Literal;
      readonly outcome: CompareOutcome;
    }
  /** Whether a filter input's state, normalised, keeps every row. */
  | { readonly kind: 'keepsAll'; readonly input: string; readonly outcome: boolean }
  /** Whether a filter input's state holds a null member (in a list or a tuple; a range's open bound never counts). */
  | { readonly kind: 'hasNull'; readonly input: string; readonly outcome: boolean }
  /** Whether the state selects no member of a Measure Names domain. */
  | { readonly kind: 'isEmpty'; readonly input: string; readonly members: readonly string[]; readonly outcome: boolean };

/** A case of a variant: it applies when every test holds. */
export interface VariantCase {
  readonly tests: readonly InputTest[];
}

/**
 * How a slot writes its input's value: a parameter's or the clock's as a `literal`; a filter's
 * state as the filter table (`members`, `tuples`, `range`) or the stage-6 condition
 * (`measureRange`) or the Measure Names condition (`memberCondition`) over its columns, which
 * are finished DAX (see `./filter.ts`); a ranked
 * range's guard (`rankEnds`) as the condition that each text bound is a member.
 */
export type SlotForm =
  | { readonly kind: 'literal' }
  | { readonly kind: 'members'; readonly column: string }
  | { readonly kind: 'tuples'; readonly columns: readonly string[] }
  | { readonly kind: 'range'; readonly column: string; readonly rank?: RankForm }
  | { readonly kind: 'measureRange'; readonly column: string }
  | { readonly kind: 'memberCondition'; readonly column: string; readonly members: readonly string[] }
  | { readonly kind: 'rankEnds'; readonly column: string; readonly rank: RankForm };

/**
 * How a `range` slot orders text: the rank column and its table (finished DAX), which order the
 * text as the workbook's declared collation does. A range with a text bound compares ranks.
 */
export interface RankForm {
  readonly column: string;
  readonly table: string;
}

/** A piece of a template. */
export type TemplateSegment =
  | { readonly kind: 'text'; readonly text: string }
  | { readonly kind: 'slot'; readonly input: string; readonly form: SlotForm }
  | { readonly kind: 'optional'; readonly when: readonly InputTest[]; readonly segments: readonly TemplateSegment[] };

export interface QueryTemplate {
  readonly segments: readonly TemplateSegment[];
}

/** A column of a variant's result. Only the fields the renderer reads are typed. */
export interface ResultColumn {
  readonly name: string;
  readonly instance: string;
  readonly valueType: ScalarType;
}

export type QueryVariant =
  | {
      readonly status: 'served';
      readonly when?: readonly VariantCase[];
      readonly template: QueryTemplate;
      readonly result: readonly ResultColumn[];
    }
  | { readonly status: 'empty'; readonly when?: readonly VariantCase[] }
  | { readonly status: 'unserved'; readonly when?: readonly VariantCase[]; readonly constructs: readonly string[] };

export type ParameterEffectKind = 'literal' | 'column' | 'shape';

export interface QueryModule {
  readonly status: 'complete' | 'partial';
  readonly inputs: readonly { readonly input: string; readonly effect: ParameterEffectKind }[];
  readonly variants: readonly QueryVariant[];
}

/** The value of an input in a state: a parameter's or the clock's literal, a filter's predicate (the two sets of `kind` are disjoint). */
export type StateValue = Literal | FilterPredicate;

/** A value for each input, by input id. */
export type State = Readonly<Record<string, StateValue>>;

const PREDICATE_KINDS: ReadonlySet<string> = new Set(['all', 'empty', 'in', 'notIn', 'range', 'tuples', 'top']);

/** Whether a state's value is a filter's predicate rather than a literal. */
export function isPredicate(value: StateValue): value is FilterPredicate {
  return PREDICATE_KINDS.has(value.kind);
}

interface SourceContext {
  readonly source?: string;
}

/**
 * Parses contract JSON, reading every integer that is not a safe `number` as a `bigint` so that
 * none loses digits (the planner writes 64-bit integers as JSON numbers).
 */
export function parseContract(text: string): unknown {
  // The reviver's third argument (the source text of a primitive) is in every engine the kit
  // supports; it is missing from TypeScript's lib types.
  const reviver = (_key: string, value: unknown, context?: SourceContext): unknown => {
    if (typeof value === 'number' && !Number.isSafeInteger(value) && context?.source !== undefined && /^-?\d+$/.test(context.source)) {
      return BigInt(context.source);
    }
    return value;
  };
  return JSON.parse(text, reviver);
}
