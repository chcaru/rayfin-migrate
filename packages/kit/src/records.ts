import { ExactNumber } from './exact.js';

export type FieldValue = null | boolean | number | string | Date | ExactNumber;
export type RecordRow = Readonly<Record<string, FieldValue>>;

export interface FilterTerm {
  readonly field: string;
  readonly equals: FieldValue;
}

export interface OrderTerm {
  readonly field: string;
  readonly descending?: boolean;
}

export interface RowPage {
  readonly rows: readonly RecordRow[];
  readonly more: boolean;
}

export interface RecordReader {
  list(q: { filter?: readonly FilterTerm[]; order?: readonly OrderTerm[]; skip: number; take: number }): Promise<RowPage>;
  readonly countUnavailable?: 'noNonNullCountField';
  count(filter?: readonly FilterTerm[]): Promise<number>;
  aggregate(q: { fn: 'sum' | 'count'; field?: string; filter?: readonly FilterTerm[] }): Promise<FieldValue>;
}

export interface EntityDef {
  readonly id: string;
  readonly fields?: readonly { readonly name: string; readonly exact?: boolean }[];
  readonly key?: readonly string[];
  readonly rowVersion?: string;
}

export interface FixtureAggregate {
  readonly fn: 'sum' | 'count';
  readonly field?: string;
  readonly filter?: readonly FilterTerm[];
  readonly value: FieldValue;
}

type Decimal = { negative: boolean; digits: string; places: number };

function decimal(value: number | ExactNumber): Decimal {
  const text = String(value);
  const negative = text.startsWith('-');
  const [coefficient = '', exponent = '0'] = (negative ? text.slice(1) : text).split('e');
  const [head = '', fraction = ''] = coefficient.split('.');
  const original = head + fraction;
  const digits = original.replace(/^0+/, '');
  return { negative: digits.length > 0 && negative, digits, places: digits.length - fraction.length + Number(exponent) };
}

function numberOrder(left: number | ExactNumber, right: number | ExactNumber): number {
  if ((typeof left === 'number' && Number.isNaN(left)) || (typeof right === 'number' && Number.isNaN(right))) {
    throw new RangeError('Cannot order NaN');
  }
  if (typeof left === 'number' && typeof right === 'number') return primitiveOrder(left, right);
  if (typeof left === 'number' && !Number.isFinite(left)) {
    return Math.sign(left);
  }
  if (typeof right === 'number' && !Number.isFinite(right)) return -numberOrder(right, left);
  const a = decimal(left);
  const b = decimal(right);
  if (a.negative !== b.negative) return a.negative ? -1 : 1;
  if (a.digits === '' || b.digits === '') return a.digits === b.digits ? 0 : a.digits === '' ? -1 : 1;
  const width = Math.max(a.digits.length, b.digits.length);
  const magnitude = a.places - b.places || primitiveOrder(a.digits.padEnd(width, '0'), b.digits.padEnd(width, '0'));
  return a.negative ? -magnitude : magnitude;
}

function primitiveOrder<T extends string | number | boolean>(left: T, right: T): number {
  return left === right ? 0 : left < right ? -1 : 1;
}

function numeric(value: FieldValue): value is number | ExactNumber {
  return typeof value === 'number' || value instanceof ExactNumber;
}

function rank(value: FieldValue): number {
  if (value === null) return 0;
  if (typeof value === 'boolean') return 1;
  if (numeric(value)) return 2;
  if (value instanceof Date) return 3;
  return 4;
}

export function compareFieldValues(left: FieldValue, right: FieldValue): number {
  if (left === right) return 0;
  if (numeric(left) && numeric(right)) return numberOrder(left, right);
  if (left instanceof Date && right instanceof Date) return numberOrder(left.getTime(), right.getTime());
  if (typeof left === 'string' && typeof right === 'string') return primitiveOrder(left, right);
  if (typeof left === 'boolean' && typeof right === 'boolean') return primitiveOrder(left, right);
  return rank(left) - rank(right);
}

function filtersMatch(left: readonly FilterTerm[] = [], right: readonly FilterTerm[] = []): boolean {
  const included = (term: FilterTerm, set: readonly FilterTerm[]) => set.some((other) =>
    term.field === other.field && compareFieldValues(term.equals, other.equals) === 0);
  return left.every((term) => included(term, right)) && right.every((term) => included(term, left));
}

function read<T>(operation: () => T): Promise<T> {
  return Promise.resolve().then(operation);
}

/** Serve recorded rows and recorded aggregates, with no aggregate calculation. */
export function fixtureReader(def: EntityDef, rows: readonly RecordRow[], aggregates: readonly FixtureAggregate[] = []): RecordReader {
  const fields = new Set(def.fields?.map((field) => field.name));
  if (def.rowVersion !== undefined) fields.add(def.rowVersion);
  function check(field: string): void {
    if (!fields.has(field)) throw new RangeError(`${def.id}: unknown record field ${JSON.stringify(field)}`);
  }
  function at(row: RecordRow, field: string): FieldValue {
    const value = Object.hasOwn(row, field) ? row[field] : undefined;
    if (value === undefined) throw new TypeError(`${def.id}: missing record field ${JSON.stringify(field)}`);
    return value;
  }
  function filterRows(filter: readonly FilterTerm[] = []): RecordRow[] {
    for (const term of filter) check(term.field);
    return rows.filter((row) => filter.every(({ field, equals }) => compareFieldValues(at(row, field), equals) === 0));
  }
  return {
    list({ filter, order = [], skip, take }) {
      return read(() => {
        if (!Number.isSafeInteger(skip) || skip < 0 || !Number.isSafeInteger(take) || take < 0) {
          throw new RangeError(`${def.id}: invalid skip or take`);
        }
        for (const term of order) check(term.field);
        const matched = filterRows(filter);
        if (order.length > 0) matched.sort((left, right) => {
          for (const { field, descending } of order) {
            const comparison = compareFieldValues(at(left, field), at(right, field));
            if (comparison !== 0) return descending ? -comparison : comparison;
          }
          return 0;
        });
        const end = Math.min(matched.length, skip + take);
        return { rows: matched.slice(skip, end), more: end < matched.length };
      });
    },
    count(filter) {
      return read(() => filterRows(filter).length);
    },
    aggregate(q) {
      return read(() => {
        if (q.field !== undefined) check(q.field);
        for (const term of q.filter ?? []) check(term.field);
        const match = aggregates.find((entry) => entry.fn === q.fn && entry.field === q.field && filtersMatch(entry.filter, q.filter));
        if (match === undefined) throw new RangeError(`${def.id}: no recorded ${q.fn} aggregate for ${q.field ?? '*'} with this filter`);
        return match.value;
      });
    },
  };
}
