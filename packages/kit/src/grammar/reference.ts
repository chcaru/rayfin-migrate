import type { FieldUse } from '../fields.js';
import type { ReferenceAggregate, ReferenceComputation, ReferenceValue } from './types.js';

function computation(aggregate: ReferenceAggregate): (of: FieldUse) => ReferenceComputation {
  return (of) => ({ aggregate, of });
}

/** The average of `of` over the marks in the reference's scope. */
export const average = computation('average');
/** The median of `of` over the marks in the reference's scope: of an even count, the mean of the middle two. */
export const median = computation('median');
/** The minimum of `of` over the marks in the reference's scope. */
export const minimum = computation('minimum');
/** The maximum of `of` over the marks in the reference's scope. */
export const maximum = computation('maximum');
/** The sum of `of` over the marks in the reference's scope. */
export const sum = computation('sum');

export function isComputation(v: ReferenceValue): v is ReferenceComputation {
  return typeof v === 'object' && !(v instanceof Date) && 'aggregate' in v;
}

/**
 * A parameter's value as a reference value: a number as it is (a bigint is exact only below 2^53), a
 * date (`2024-01-31`) or a date and time with no zone (`2024-01-31T08:00:00`) as the instant the
 * chart's dates are read at, in UTC; a date and time that names its zone keeps it.
 */
export function inputReference(value: number | bigint | string): number | Date {
  if (typeof value !== 'string') return Number(value);
  const zoned = value.length === 10 || /(?:Z|[+-]\d{2}:?\d{2})$/iu.test(value);
  return new Date(zoned ? value : `${value}Z`);
}