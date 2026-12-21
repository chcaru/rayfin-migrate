import { fixtureReader, type FixtureAggregate, type RecordReader, type RecordRow } from '@rayfin-migrate/kit';
import { cell, type Literal } from './form-values';
import type { ReaderEntity } from './record-adapter';

interface RecordedEntity {
  readonly columns: readonly { readonly name: string }[];
  readonly rows: readonly (readonly Literal[])[];
}

export interface EngineRecord {
  readonly version: 1;
  readonly complete: true;
  readonly entities: Readonly<Record<string, RecordedEntity | { readonly notJudged: string }>>;
  readonly aggregates: readonly {
    readonly entity: string;
    readonly field: string;
    readonly filter: readonly { readonly field: string; readonly equals: Literal }[];
    readonly value: Literal;
  }[];
}

export function fixtureReaders(entities: readonly ReaderEntity[], source: EngineRecord): Readonly<Record<string, RecordReader>> {
  return Object.fromEntries(entities.map((entity) => {
    const data = Object.hasOwn(source.entities, entity.id) ? source.entities[entity.id] : undefined;
    if (!data || 'notJudged' in data) {
      const fail = () => Promise.reject(new Error(`${entity.id}: ${data?.notJudged ?? 'no recorded entity'}`));
      return [entity.id, { list: fail, count: fail, aggregate: fail } satisfies RecordReader] as const;
    }
    const index = new Map(data.columns.map(({ name }, i) => [name, i]));
    if (index.size !== data.columns.length) throw new Error(`${entity.id}: ambiguous recorded field`);
    const positions = entity.fields.map((field) => {
      const position = index.get(field.name);
      if (position === undefined) throw new Error(`${entity.id}: no recorded field ${JSON.stringify(field.name)}`);
      return [field, position] as const;
    });
    const rows: RecordRow[] = data.rows.map((row) => {
      if (row.length !== index.size) throw new Error(`${entity.id}: invalid recorded row width`);
      return Object.fromEntries(positions.map(([field, position]) => {
        const value = row[position];
        if (value === undefined) throw new Error(`${entity.id}: missing recorded value`);
        return [field.name, cell(value, field.exact)] as const;
      }));
    });
    const exact = new Set(entity.fields.filter((field) => field.exact).map(({ name }) => name));
    const aggregates: FixtureAggregate[] = source.aggregates.filter((entry) => entry.entity === entity.id)
      .map(({ field, value, filter }) => ({
        fn: 'sum', field, value: cell(value, exact.has(field)),
        filter: filter.map((term) => ({ field: term.field, equals: cell(term.equals, exact.has(term.field)) })),
      }));
    return [entity.id, fixtureReader(entity, rows, aggregates)] as const;
  }));
}
