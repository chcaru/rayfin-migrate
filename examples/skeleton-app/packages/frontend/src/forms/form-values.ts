import {
  accessFormat,
  ExactNumber,
  type FieldValue,
  type RecordRow,
  type RegionalSettings,
} from '@rayfin-migrate/kit';
import { compareFieldValues } from '@rayfin-migrate/kit/forms';

export type Literal =
  | { readonly kind: 'null' }
  | { readonly kind: 'text' | 'dateTime'; readonly value: string }
  | { readonly kind: 'boolean'; readonly value: boolean }
  | { readonly kind: 'number'; readonly decimal: string; readonly scale: number };

export function cell(value: Literal, exact = false): FieldValue {
  switch (value.kind) {
    case 'null': return null;
    case 'text':
    case 'boolean': return value.value;
    case 'dateTime': {
      const result = new Date(`${value.value}Z`);
      if (!Number.isFinite(result.getTime())) throw new Error('Invalid recorded date and time');
      return result;
    }
    case 'number': {
      const record = ExactNumber.fromJSON(value);
      if (exact) return record;
      const number = Number(record.decimal);
      if (!Number.isFinite(number)) throw new Error('Invalid recorded number');
      return number;
    }
  }
}

export function field(row: RecordRow | null, name: string): FieldValue {
  if (row === null) return null;
  const value = Object.hasOwn(row, name) ? row[name] : undefined;
  if (value === undefined) throw new Error(`Form record is missing field ${JSON.stringify(name)}`);
  return value;
}

export function truth(value: FieldValue): boolean {
  if (value instanceof ExactNumber) return !value.equals(ExactNumber.parse('0'));
  return Boolean(value);
}

function text(value: FieldValue, regional: RegionalSettings): string {
  if (value === null) return '';
  if (value instanceof Date) return accessFormat('General Date', regional).format(value);
  if (typeof value === 'boolean') return value ? 'True' : 'False';
  if (typeof value === 'number' || value instanceof ExactNumber) return accessFormat('General Number', regional).format(value);
  return value;
}

export type BinaryOp = 'concat' | 'add' | 'subtract' | 'multiply' | 'divide' | 'equal' | 'notEqual' | 'less'
  | 'lessOrEqual' | 'greater' | 'greaterOrEqual';

export function binary(op: BinaryOp, a: FieldValue, b: FieldValue, regional: RegionalSettings): FieldValue {
  if (op === 'concat') return text(a, regional) + text(b, regional);
  if (a === null || b === null) return null;
  switch (op) {
    case 'equal': return compareFieldValues(a, b) === 0;
    case 'notEqual': return compareFieldValues(a, b) !== 0;
    case 'less': return compareFieldValues(a, b) < 0;
    case 'lessOrEqual': return compareFieldValues(a, b) <= 0;
    case 'greater': return compareFieldValues(a, b) > 0;
    case 'greaterOrEqual': return compareFieldValues(a, b) >= 0;
    default: {
      if (typeof a !== 'number' || typeof b !== 'number') throw new Error('Unsupported operands in form arithmetic');
      const value = op === 'add' ? a + b : op === 'subtract' ? a - b : op === 'multiply' ? a * b : a / b;
      if (!Number.isFinite(value)) throw new Error('Non-finite form arithmetic result');
      return value;
    }
  }
}
