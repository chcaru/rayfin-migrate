/**
 * Typed DAX query modules. A query is DAX text with `{{slot}}` placeholders, a function that fills
 * the slots from typed parameters with encoded literals, and the fields to read from the result.
 * Components pass parameters; they never compose DAX. Provisional: the shape the assembler emits
 * around each `queries/<name>.dax` file, without fusion, caching or retry yet.
 */

import type { State } from './dax/contract.js';
import { normalise } from './dax/filter.js';
import { checkRendering, oversized, valuesOf, type ModuleInputs, type QueryRendering, type ValuesOf } from './dax/module.js';
import { field, type Field, type FieldRole, type FieldType } from './fields.js';
import type { Formatter } from './format.js';
import { isFilter, type StoreInput } from './state/inputs.js';

export type { FieldType } from './fields.js';

declare const literalBrand: unique symbol;

/** A DAX literal produced by an encoder in {@link daxLiteral}; the only thing a slot accepts. */
export interface DaxLiteral {
  readonly [literalBrand]: true;
  readonly text: string;
}

function literal(text: string): DaxLiteral {
  return { text } as DaxLiteral;
}

/** Encoders from JavaScript values to DAX literals. */
export const daxLiteral = {
  string(value: string): DaxLiteral {
    return literal(`"${value.replaceAll('"', '""')}"`);
  },
  number(value: number): DaxLiteral {
    if (!Number.isFinite(value)) throw new RangeError(`not a finite number: ${value}`);
    return literal(String(value));
  },
  boolean(value: boolean): DaxLiteral {
    return literal(value ? 'TRUE ()' : 'FALSE ()');
  },
  /** A calendar date (UTC fields of a `Date`), as `DATE ( y, m, d )`. */
  date(value: Date): DaxLiteral {
    if (Number.isNaN(value.getTime())) throw new RangeError('invalid date');
    return literal(`DATE ( ${value.getUTCFullYear()}, ${value.getUTCMonth() + 1}, ${value.getUTCDate()} )`);
  },
} as const;

export interface FieldSpec {
  /** Result column name as the engine reports it, for example `Sales[Region]` or `[Revenue]`. */
  readonly column: string;
  readonly type: FieldType;
  /** Default: `measure` for numbers, `dimension` otherwise. */
  readonly role?: FieldRole | undefined;
  /** Display title; default: the field's key. */
  readonly title?: string | undefined;
  /** Default format wherever the field is shown; default: the type's (see `defaultFormat`). */
  readonly format?: Formatter | undefined;
  /** A number field whose values are real, not integers (see `Field.real`). */
  readonly real?: boolean | undefined;
}

/** The typed field references of a query: one {@link Field} per key, named by the key. */
export type FieldsOf<F extends Readonly<Record<string, FieldSpec>>> = {
  readonly [K in keyof F & string]: Field<K, F[K]['type']>;
};

type FieldValue<T extends FieldType> = T extends 'string' ? string : T extends 'number' ? number : Date;

/** A decoded row: one property per field; a DAX blank decodes to `null`. */
export type RowOf<F extends Readonly<Record<string, FieldSpec>>> = {
  readonly [K in keyof F]: FieldValue<F[K]['type']> | null;
};

/** The column-aligned table the semantic-model connector returns. */
export interface TabularResult {
  readonly columns: readonly { readonly name: string }[];
  readonly rows: readonly (readonly unknown[])[];
}

export interface QuerySpec<P, F extends Readonly<Record<string, FieldSpec>>> {
  /** Stable name; also the file stem of the `.dax` file. */
  readonly name: string;
  /** DAX text with `{{slot}}` placeholders; absent while the query is not written (see {@link QueryDefinition.unwritten}). */
  readonly text?: string;
  readonly slots?: ((params: P) => Readonly<Record<string, DaxLiteral>>) | undefined;
  readonly fields: F;
  /** See {@link QueryDefinition.background}. */
  readonly background?: boolean | undefined;
}

/**
 * A query module that reads inputs: `query` returns, for their values, the query (`dax\`…\``,
 * with `.columns({...})` where its result names a field otherwise) or `unserved(...)`. A
 * filter's state reaches `query` normalised (sorted in the plan's order, each value once), and
 * a state where a filter holds more than `MAX_FILTER_VALUES` values is unserved before `query`
 * runs (`module:<input> size`, construct `filterSize`).
 */
export interface ModuleSpec<I extends ModuleInputs, F extends Readonly<Record<string, FieldSpec>>> {
  /** Stable name; also the name the executor and the fixtures know the query by. */
  readonly name: string;
  /** The inputs the query reads, by the key `query` names them with. */
  readonly inputs: I;
  readonly query: (values: ValuesOf<I>) => QueryRendering;
  readonly fields: F;
  /** See {@link QueryDefinition.background}. */
  readonly background?: boolean | undefined;
}

export interface QueryDefinition<P, R, Fs = Readonly<Record<string, Field>>> {
  readonly name: string;
  /** The DAX text; for a module that reads inputs, its text in the workbook's saved state ('' when unserved there). */
  readonly text: string;
  /** Typed references to the result fields, for charts: `fields.region.discrete`. */
  readonly fields: Fs;
  /** The field specs as declared. */
  readonly specs: Readonly<Record<string, FieldSpec>>;
  /** For a module that reads inputs: the inputs, whose changes `useQuery` follows. */
  readonly inputs?: readonly StoreInput[];
  /**
   * A query the app draws without (a filter control's list of members): `useQuery` sends it behind
   * every other query of the app (`CallHooks.background`).
   */
  readonly background?: true;
  /**
   * The query is not written yet (the data path has not planned its worksheet), and `text` is '':
   * `useQuery` sends nothing for it and its sheet shows that it is not migrated, unless the
   * provider answers queries by name (`QueryProvider`'s `sendUnwritten`).
   */
  readonly unwritten?: true;
  /**
   * For a module that reads inputs: its query for a state (values by input id, as the plan's
   * conformance states give them: a literal for a parameter or the clock, a predicate for a
   * filter), or for the store's current values when none is given.
   */
  render?(state?: State): QueryRendering;
  /** The executable DAX for these parameters (for a module that reads inputs: the store's values; throws when unserved). */
  bind(params: P): string;
  /**
   * Typed rows from a result table. Throws if a field's column is missing. `columnNames`: the
   * columns, by field key, where the rendered query's result names a field otherwise.
   */
  decode(table: TabularResult, columnNames?: Readonly<Record<string, string>>): R[];
}

const SLOT = /\{\{([A-Za-z_][A-Za-z0-9_]*)\}\}/g;
const ZONED = /(Z|[+-]\d\d:?\d\d)$/;

function decodeValue(value: unknown, type: FieldType, column: string): string | number | Date | null {
  if (value === null || value === undefined) return null;
  switch (type) {
    case 'string':
      if (typeof value === 'string') return value;
      // Tableau writes a boolean as `True` or `False`.
      if (typeof value === 'boolean') return value ? 'True' : 'False';
      if (typeof value === 'number' || typeof value === 'bigint') return String(value);
      throw new TypeError(`column ${column}: expected text, got ${typeof value}`);
    case 'number': {
      const n = typeof value === 'number' ? value : typeof value === 'bigint' ? Number(value) : Number.NaN;
      if (Number.isNaN(n)) throw new TypeError(`column ${column}: expected a number, got ${typeof value}`);
      return n;
    }
    case 'date': {
      // The engine's datetimes carry no zone; read them as UTC so a date does not shift with the viewer's zone.
      const d =
        value instanceof Date
          ? value
          : typeof value === 'string'
            ? new Date(ZONED.test(value) ? value : `${value}Z`)
            : typeof value === 'number'
              ? new Date(value)
              : null;
      if (d === null || Number.isNaN(d.getTime())) throw new TypeError(`column ${column}: expected a date`);
      return d;
    }
  }
}

/** A query module: DAX text with slots filled from parameters, or a module that reads the app's inputs. */
export function defineQuery<I extends ModuleInputs, F extends Readonly<Record<string, FieldSpec>>>(
  spec: ModuleSpec<I, F>,
): QueryDefinition<void, RowOf<F>, FieldsOf<F>>;
export function defineQuery<P = void, F extends Readonly<Record<string, FieldSpec>> = Readonly<Record<string, FieldSpec>>>(
  spec: QuerySpec<P, F>,
): QueryDefinition<P, RowOf<F>, FieldsOf<F>>;
export function defineQuery<P, F extends Readonly<Record<string, FieldSpec>>>(
  spec: QuerySpec<P, F> | ModuleSpec<ModuleInputs, F>,
): QueryDefinition<P, RowOf<F>, FieldsOf<F>> {
  if ('query' in spec) return defineModule(spec) as unknown as QueryDefinition<P, RowOf<F>, FieldsOf<F>>;
  return defineText(spec);
}

function defineModule<F extends Readonly<Record<string, FieldSpec>>>(
  spec: ModuleSpec<ModuleInputs, F>,
): QueryDefinition<void, RowOf<F>, FieldsOf<F>> {
  const base = defineText<void, F>({ name: spec.name, text: '', fields: spec.fields, background: spec.background });
  const render = (state?: State): QueryRendering => {
    const values = valuesOf(spec.inputs, state);
    return oversized(spec.inputs, values) ?? checkRendering(spec.name, spec.query(values));
  };
  let saved = '';
  try {
    const defaults = spec.query(
      Object.fromEntries(Object.entries(spec.inputs).map(([k, i]) => [k, isFilter(i) ? normalise(i.default) : i.default])) as ValuesOf<ModuleInputs>,
    );
    if (defaults.kind === 'query') saved = defaults.text;
  } catch {
    // The saved state's text is informative only; `render` reports the error where it matters.
  }
  return {
    ...base,
    text: saved,
    inputs: Object.freeze(Object.values(spec.inputs)),
    render,
    bind(): string {
      const rendering = render();
      if (rendering.kind === 'unserved') throw new Error(`query ${spec.name}: the state is unserved (${rendering.check})`);
      if (rendering.kind === 'empty') throw new Error(`query ${spec.name}: the state shows no rows and has no query`);
      return rendering.text;
    },
  };
}

function defineText<P, F extends Readonly<Record<string, FieldSpec>>>(spec: QuerySpec<P, F>): QueryDefinition<P, RowOf<F>, FieldsOf<F>> {
  const text = spec.text ?? '';
  const slotNames = new Set(Array.from(text.matchAll(SLOT), (m) => m[1] ?? ''));
  const fieldEntries = Object.entries(spec.fields);
  const refs: Record<string, Field> = {};
  for (const [key, f] of fieldEntries) refs[key] = field(key, f.type, { role: f.role, title: f.title, format: f.format, real: f.real });

  return {
    name: spec.name,
    text,
    fields: Object.freeze(refs) as FieldsOf<F>,
    specs: spec.fields,
    ...(spec.background === true ? { background: true as const } : {}),
    ...(spec.text === undefined ? { unwritten: true as const } : {}),
    bind(params: P): string {
      const values = spec.slots?.(params) ?? {};
      for (const name of Object.keys(values)) {
        if (!slotNames.has(name)) throw new Error(`query ${spec.name}: no slot {{${name}}} in the DAX text`);
      }
      return text.replace(SLOT, (_match, name: string) => {
        const value = values[name];
        if (value === undefined) throw new Error(`query ${spec.name}: slot {{${name}}} has no value`);
        return value.text;
      });
    },
    decode(table: TabularResult, columnNames?: Readonly<Record<string, string>>): RowOf<F>[] {
      // The query endpoint names columns only in rows: an empty result has none to bind.
      if (table.rows.length === 0 && table.columns.length === 0) return [];
      const indexes = fieldEntries.map(([key, field]) => {
        const column = columnNames?.[key] ?? field.column;
        const index = table.columns.findIndex((c) => c.name === column);
        if (index < 0) throw new Error(`query ${spec.name}: result has no column ${column}`);
        return [key, index, field.type, column] as const;
      });
      return table.rows.map((row) => {
        const out: Record<string, string | number | Date | null> = {};
        for (const [key, index, type, column] of indexes) out[key] = decodeValue(row[index], type, column);
        return out as RowOf<F>;
      });
    },
  };
}
