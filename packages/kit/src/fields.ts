/**
 * Typed field references. A query module's `fields.<key>` is a {@link Field}: the row key, the data
 * type, the role and a display title. A chart never takes a field by itself: it takes a
 * {@link FieldUse}, `field.discrete` or `field.continuous`, because in Tableau the same field can be
 * placed as a discrete pill (headers, categorical scales) or a continuous pill (axes, continuous
 * scales), independently of its data type.
 */

import { defaultFormat, defineFormat, type Formatter } from './format.js';

export type FieldType = 'string' | 'number' | 'date';

/** Dimension or measure, as in the data pane. Decides the default selection fields of a chart. */
export type FieldRole = 'dimension' | 'measure';

/** Discrete (blue pill: headers, categorical scales) or continuous (green pill: axes, ramps). */
export type FieldKind = 'discrete' | 'continuous';

export interface Field<K extends string = string, T extends FieldType = FieldType> {
  /** Row key: the property that holds this field's value in a decoded row. */
  readonly name: K;
  readonly type: T;
  readonly role: FieldRole;
  /** Display title for axes, headers, legends and tooltips. */
  readonly title: string;
  /** Default format wherever this field's values are shown; omitted means the type's default. */
  readonly format: Formatter | undefined;
  /** A number field whose values are real, not integers (Tableau's float): its automatic format keeps decimals on whole values. */
  readonly real?: boolean | undefined;
  /** This field used as a discrete pill. */
  readonly discrete: FieldUse<K, T>;
  /** This field used as a continuous pill. Only numbers and dates can be continuous. */
  readonly continuous: FieldUse<K, T>;
  /** Set on the two fields of {@link measureValues}. */
  readonly measureValues?: MeasureValues | undefined;
  /** Set on a field made by {@link combine}: the fields it combines, in order. */
  readonly combination?: readonly Field[] | undefined;
}

/** A field placed on a shelf or a channel, with its kind. */
export interface FieldUse<K extends string = string, T extends FieldType = FieldType> {
  readonly field: Field<K, T>;
  readonly kind: FieldKind;
}

export interface FieldOptions {
  /** Default: `measure` for numbers, `dimension` otherwise. */
  readonly role?: FieldRole | undefined;
  /** Default: the field name. */
  readonly title?: string | undefined;
  readonly format?: Formatter | undefined;
  /** See {@link Field.real}. Default false. */
  readonly real?: boolean | undefined;
}

/** Makes a field reference. `defineQuery` calls this for every field of a query module. */
export function field<K extends string, T extends FieldType>(name: K, type: T, options: FieldOptions = {}): Field<K, T> {
  return seal({
    name,
    type,
    role: options.role ?? (type === 'number' ? 'measure' : 'dimension'),
    title: options.title ?? name,
    format: options.format,
    ...(options.real === true ? { real: true } : {}),
  });
}

type FieldData<K extends string, T extends FieldType> = Pick<Field<K, T>, 'name' | 'type' | 'role' | 'title' | 'format' | 'real'>;

/**
 * Adds the two uses and the optional Measure Values link as non-enumerable properties: they point
 * back at the field, and keeping them out of enumeration keeps fields JSON-serializable and readable.
 */
function seal<K extends string, T extends FieldType>(data: FieldData<K, T>, mv?: MeasureValues, combination?: readonly Field[]): Field<K, T> {
  const self = { ...data } as Field<K, T>;
  const hidden = (value: unknown): PropertyDescriptor => ({ value, enumerable: false, writable: false, configurable: false });
  Object.defineProperties(self, {
    discrete: hidden(Object.freeze({ field: self, kind: 'discrete' })),
    continuous: hidden(Object.freeze({ field: self, kind: 'continuous' })),
    ...(mv ? { measureValues: hidden(mv) } : {}),
    ...(combination ? { combination: hidden(combination) } : {}),
  });
  return Object.freeze(self);
}

/**
 * Several discrete fields as one: Tableau's several fields on Color, which colors each distinct
 * combination of their members. A combination's member is the {@link memberKey} of each field's
 * member, joined by a newline (see `combinationKey`), so `assign` keys read `'East\nConsumer'`; its label is each member formatted by its field, joined by a comma. The chart
 * derives the combined field on every row.
 */
export function combine(...fields: Field[]): Field<string, 'string'> {
  if (fields.length < 2) throw new Error('combine needs at least two fields');
  const parts = Object.freeze([...fields]);
  const name = parts.map((f) => f.name).join('+');
  const id = `combination:${parts.map((f) => `${f.name.replace(/[^A-Za-z0-9_-]/g, (c) => `.${c.charCodeAt(0).toString(16)}.`)}:${(f.format ?? defaultFormat(f.type)).id}`).join(':')}`;
  const format = defineFormat(id, (value) =>
    (typeof value === 'string' ? value : '')
      .split('\n')
      .map((key, i) => {
        const f = parts[i];
        if (!f) return key;
        const member = key === '' ? null : f.type === 'number' ? Number(key) : f.type === 'date' ? new Date(key) : key;
        return (f.format ?? defaultFormat(f.type)).format(member);
      })
      .join(', '),
  );
  return seal({ name, type: 'string', role: 'dimension', title: parts.map((f) => f.title).join(', '), format }, undefined, parts);
}

/** Row key of Measure Names, as Tableau names it. */
export const MEASURE_NAMES = ':Measure Names';
/** Row key of Measure Values, as Tableau names it. */
export const MEASURE_VALUES = ':Measure Values';

/**
 * Measure Names and Measure Values: several measures folded into one name field (discrete, the
 * measure titles in the given order) and one value field (continuous). The chart folds its rows:
 * each row becomes one row per measure, with every other field kept.
 */
export interface MeasureValues {
  /**
   * The members, in the order their names are shown. Folded from columns: the measures themselves.
   * Unpivoted: one field per member, named by the value of the names column in its rows.
   */
  readonly measures: readonly Field<string, 'number'>[];
  /** `:Measure Names`, a string dimension whose members are the measures' titles. */
  readonly names: Field<typeof MEASURE_NAMES, 'string'>;
  /** `:Measure Values`, a number measure; each value shown in its member's format. */
  readonly values: Field<typeof MEASURE_VALUES, 'number'>;
  /**
   * Set when the query returns the members unpivoted: the column naming the member and the one
   * holding its value, absent for Measure Names without Measure Values ({@link measureNames}).
   */
  readonly unpivoted?: { readonly names: Field; readonly values?: Field | undefined } | undefined;
}

/** A member of Measure Values in an unpivoted result. */
export interface MeasureMember {
  /** The value of the names column in the member's rows. */
  readonly key: string;
  readonly title: string;
  readonly format?: Formatter | undefined;
}

/** Measure Values folded by the chart from the given measures' columns. */
export function measureValues(...measures: Field<string, 'number'>[]): MeasureValues {
  if (measures.length === 0) throw new Error('measureValues needs at least one measure');
  return makeMeasureValues(measures, undefined);
}

/**
 * Measure Values as a query returns them unpivoted, as Tableau's own data has them: one row per
 * member, `names` saying which member (its `key`) and `values` holding its value.
 */
export function unpivotedMeasures(names: Field<string, 'string'>, values: Field<string, 'number'>, members: readonly MeasureMember[]): MeasureValues {
  return unpivoted('unpivotedMeasures', members, Object.freeze({ names, values }));
}

/**
 * Measure Names without Measure Values, as Tableau draws a view with several measure axes and
 * Measure Names on its marks: each layer's marks are named by the layer's measure. The query lists
 * every mark once per layer, `names` holding the member's `key`.
 */
export function measureNames(names: Field<string, 'string'>, members: readonly MeasureMember[]): MeasureValues {
  return unpivoted('measureNames', members, Object.freeze({ names }));
}

function unpivoted(caller: string, members: readonly MeasureMember[], columns: NonNullable<MeasureValues['unpivoted']>): MeasureValues {
  if (members.length === 0) throw new Error(`${caller} needs at least one member`);
  const keys = new Set<string>();
  for (const m of members) {
    if (keys.has(m.key)) throw new Error(`${caller}: two members have the key "${m.key}"`);
    keys.add(m.key);
  }
  const measures = members.map((m) => field(m.key, 'number', { title: m.title, format: m.format }));
  return makeMeasureValues(measures, columns);
}

function makeMeasureValues(measures: readonly Field<string, 'number'>[], unpivoted: MeasureValues['unpivoted']): MeasureValues {
  const titles = new Set<string>();
  for (const m of measures) {
    if (titles.has(m.title)) throw new Error(`Measure Values: two members have the title "${m.title}"`);
    titles.add(m.title);
  }
  const out = { measures: Object.freeze([...measures]), ...(unpivoted ? { unpivoted } : {}) } as { -readonly [P in keyof MeasureValues]: MeasureValues[P] };
  out.names = seal({ name: MEASURE_NAMES, type: 'string', role: 'dimension', title: 'Measure Names', format: undefined }, out);
  out.values = seal({ name: MEASURE_VALUES, type: 'number', role: 'measure', title: 'Measure Values', format: undefined }, out);
  return Object.freeze(out);
}

/** The format a Measure Values value takes in a row: its member's, by the row's Measure Names. */
export function memberFormat(mv: MeasureValues, row: Readonly<Record<string, unknown>>): Formatter | undefined {
  const title = row[mv.names.name];
  return mv.measures.find((m) => m.title === title)?.format;
}

/** Two continuous fields in one pane, each with its own axis (Tableau's dual axis). */
export interface DualAxis {
  readonly kind: 'dual-axis';
  readonly primary: FieldUse;
  readonly secondary: FieldUse;
  /** Both axes show the same range (Tableau's "Synchronize Axis"). */
  readonly synchronized: boolean;
}

export function dualAxis(primary: FieldUse, secondary: FieldUse, options: { synchronized?: boolean } = {}): DualAxis {
  if (primary.kind !== 'continuous' || secondary.kind !== 'continuous') {
    throw new Error('dualAxis takes two continuous fields');
  }
  return Object.freeze({ kind: 'dual-axis', primary, secondary, synchronized: options.synchronized ?? false });
}

/** Anything a rows or columns shelf holds. */
export type ShelfItem = FieldUse | DualAxis;

export function isFieldUse(value: unknown): value is FieldUse {
  return typeof value === 'object' && value !== null && 'field' in value && 'kind' in value;
}
