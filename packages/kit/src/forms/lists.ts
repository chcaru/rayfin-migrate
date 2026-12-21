import { compareFieldValues, type EntityDef, type FieldValue, type OrderTerm } from '../records.js';
import { effectiveOrder, type FormReaders } from './store.js';

export interface ListDefinition {
  readonly id: string;
  readonly source:
    | { readonly kind: 'entity'; readonly entity: EntityDef; readonly order?: readonly OrderTerm[] }
    | { readonly kind: 'values'; readonly values: readonly string[] };
  readonly columns: number;
  readonly boundColumn: number;
  readonly widths?: readonly number[];
  readonly limitToList?: boolean;
}

export interface DefinedList {
  readonly definition: ListDefinition;
  read(readers: FormReaders): Promise<readonly (readonly FieldValue[])[]>;
  bound(row: readonly FieldValue[], index: number): FieldValue;
  shown(rows: readonly (readonly FieldValue[])[], value: FieldValue): string;
}

export function defineList(definition: ListDefinition): DefinedList {
  const { id, source, columns, boundColumn, widths = [] } = definition;
  if (!Number.isSafeInteger(columns) || columns < 1 || !Number.isSafeInteger(boundColumn)
    || boundColumn < 0 || boundColumn > columns) throw new RangeError(`${id}: invalid list columns`);
  const visible = Array.from({ length: columns }, (_, i) => i).find((i) => widths[i] !== 0);
  function bound(row: readonly FieldValue[], index: number): FieldValue {
    return boundColumn === 0 ? index : row[boundColumn - 1] ?? null;
  }
  return {
    definition,
    bound,
    async read(readers) {
      if (source.kind === 'values') {
        const rows: FieldValue[][] = [];
        for (let start = 0; start < source.values.length; start += columns) {
          rows.push(Array.from({ length: columns }, (_, i) => source.values[start + i] ?? null));
        }
        return rows;
      }
      const reader = Object.hasOwn(readers, source.entity.id) ? readers[source.entity.id] : undefined;
      if (!reader) throw new Error(`${id}: no reader for ${source.entity.id}`);
      const fields = (source.entity.fields ?? []).slice(0, columns);
      if (fields.length !== columns) throw new Error(`${id}: list has fewer than ${columns} fields`);
      const order = effectiveOrder(source.entity, source.order);
      const rows: FieldValue[][] = [];
      const take = 128;
      for (;;) {
        const page = await reader.list({ order, skip: rows.length, take });
        for (const row of page.rows) rows.push(fields.map(({ name }) => {
          const value = Object.hasOwn(row, name) ? row[name] : undefined;
          if (value === undefined) throw new Error(`${id}: list field ${name} is missing`);
          return value;
        }));
        if (!page.more) return rows;
        if (!page.rows.length) throw new Error(`${id}: list reader made no progress`);
      }
    },
    shown(rows, value) {
      if (value === null || visible === undefined) return '';
      const match = rows.find((row, index) => compareFieldValues(bound(row, index), value) === 0);
      const displayed = match?.[visible];
      return displayed === undefined || displayed === null ? '' : String(displayed);
    },
  };
}
