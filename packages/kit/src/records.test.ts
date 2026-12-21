import { describe, expect, it } from 'vitest';
import { ExactNumber } from './exact.js';
import { fixtureReader, type EntityDef } from './records.js';
import { readRecordsJson } from './recordsJson.js';

describe('readRecordsJson', () => {
  const exact = new Set(['price', 'serial']);

  it('preserves exact numerals, decimal strings, and null while reading other numbers normally', () => {
    const text = '[{"price":922337203685477.5807,"serial":9007199254740993,"quantity":3.0},'
      + '{"price":"-922337203685477.5808","serial":"9007199254740994"},'
      + '{"price":null,"serial":null}]';
    expect(readRecordsJson(text, exact)).toEqual([
      { price: ExactNumber.parse('922337203685477.5807'), serial: ExactNumber.parse('9007199254740993'), quantity: 3 },
      { price: ExactNumber.parse('-922337203685477.5808'), serial: ExactNumber.parse('9007199254740994') },
      { price: null, serial: null },
    ]);
  });

  it.each(['true', 'false', '[]', '{}', '"not a number"'])('refuses the named exact field for %s', (token) => {
    expect(() => readRecordsJson(`{"price":${token}}`, exact)).toThrow(/exact decimal.*"price"/i);
  });

  it('refuses duplicate decoded keys without treating object property names specially', () => {
    expect(() => readRecordsJson('{"price":1,"pric\\u0065":2}', exact)).toThrow(/duplicate.*"price"/i);
    const result = readRecordsJson('{"__proto__":{"label":"invented"}}', exact);
    expect(Object.getPrototypeOf(result)).toBe(Object.prototype);
    expect(Object.hasOwn(result as object, '__proto__')).toBe(true);
    expect(() => readRecordsJson('{"label":"x","label":2}', exact)).toThrow(/duplicate.*"label"/i);
  });

  it('rejects excessive depth and size, and does not accept a partial document', () => {
    expect(() => readRecordsJson('['.repeat(65) + 'null' + ']'.repeat(65), exact)).toThrow(/depth/i);
    expect(() => readRecordsJson(' '.repeat(16 * 1024 * 1024 + 1), exact)).toThrow(/size/i);
    expect(() => readRecordsJson('{"price":01}', exact)).toThrow(SyntaxError);
    expect(() => readRecordsJson('[1,]', exact)).toThrow(SyntaxError);
    expect(() => readRecordsJson('null true', exact)).toThrow(/trailing/i);
  });
});

describe('fixtureReader', () => {
  const def = { id: 'parts', fields: [{ name: 'id' }, { name: 'group' }, { name: 'price', exact: true }] } satisfies EntityDef;
  const rows = [
    { id: 1, group: 'A', price: ExactNumber.parse('9007199254740994') },
    { id: 2, group: 'A', price: null },
    { id: 3, group: 'B', price: ExactNumber.parse('-0.01') },
    { id: 4, group: 'A', price: ExactNumber.parse('9007199254740993.00') },
    { id: 5, group: 'A', price: ExactNumber.parse('9007199254740993') },
  ];
  const filter = [{ field: 'group', equals: 'A' }];
  const order = [{ field: 'price' }];
  const recorded = ExactNumber.parse('0.1234');

  it('filters, sorts by exact digits with stable ties and null first, and pages without mutating the rows', async () => {
    const reader = fixtureReader(def, rows);
    const page = await reader.list({ filter, order, skip: 0, take: 3 });
    expect(page.rows.map((row) => row.id)).toEqual([2, 4, 5]);
    expect(page.more).toBe(true);
    const last = await reader.list({ filter, order, skip: 3, take: 3 });
    expect(last).toEqual({ rows: [rows[0]], more: false });
    const descending = await reader.list({ order: [{ field: 'price', descending: true }], skip: 0, take: 5 });
    expect(descending.rows.map((row) => row.id)).toEqual([1, 4, 5, 3, 2]);
    expect(rows.map((row) => row.id)).toEqual([1, 2, 3, 4, 5]);
    await expect(reader.count(filter)).resolves.toBe(4);
    await expect(reader.count([{ field: 'price', equals: ExactNumber.parse('9007199254740993') }])).resolves.toBe(2);
  });

  it('only returns aggregates recorded for exactly the requested scope', async () => {
    const scoped = [...filter, { field: 'id', equals: 1 }];
    const reader = fixtureReader(def, rows, [{ fn: 'sum', field: 'price', filter: scoped, value: recorded }]);
    await expect(reader.aggregate({ fn: 'sum', field: 'price', filter: scoped.toReversed() })).resolves.toBe(recorded);
    await expect(reader.aggregate({ fn: 'sum', field: 'price', filter })).rejects.toThrow(/parts.*no recorded sum/);
    await expect(reader.aggregate({ fn: 'count' })).rejects.toThrow(/no recorded count/);
  });
});
