import { describe, expect, it } from 'vitest';
import { daxLiteral, defineQuery } from './query.js';

const byRegion = defineQuery({
  name: 'revenue-by-region',
  text: 'DEFINE VAR __Channel = {{channel}} EVALUATE SUMMARIZECOLUMNS ( Sales[Region], "Revenue", [Revenue] )',
  slots: (p: { channel: string }) => ({ channel: daxLiteral.string(p.channel) }),
  fields: {
    region: { column: 'Sales[Region]', type: 'string' },
    revenue: { column: '[Revenue]', type: 'number' },
  },
});

describe('daxLiteral', () => {
  it('quotes strings and doubles embedded quotes', () => {
    expect(daxLiteral.string('say "hi"').text).toBe('"say ""hi"""');
  });

  it('writes dates from UTC fields and rejects non-finite numbers', () => {
    expect(daxLiteral.date(new Date(Date.UTC(2024, 1, 29))).text).toBe('DATE ( 2024, 2, 29 )');
    expect(() => daxLiteral.number(Number.NaN)).toThrow(RangeError);
  });
});

describe('defineQuery', () => {
  it('fills slots with encoded literals', () => {
    expect(byRegion.bind({ channel: 'Online' })).toBe(
      'DEFINE VAR __Channel = "Online" EVALUATE SUMMARIZECOLUMNS ( Sales[Region], "Revenue", [Revenue] )',
    );
  });

  it('rejects a slot value the text does not use, and a slot with no value', () => {
    const extra = defineQuery({
      name: 'extra',
      text: 'EVALUATE {1}',
      slots: () => ({ unused: daxLiteral.number(1) }),
      fields: {},
    });
    expect(() => extra.bind()).toThrow(/no slot \{\{unused\}\}/);
    const missing = defineQuery({ name: 'missing', text: 'EVALUATE {{{n}}}', fields: {} });
    expect(() => missing.bind()).toThrow(/slot \{\{n\}\} has no value/);
  });

  it('decodes rows by column name, with blanks as null', () => {
    const rows = byRegion.decode({
      columns: [{ name: '[Revenue]' }, { name: 'Sales[Region]' }],
      rows: [
        [12.5, 'North'],
        [null, 'South'],
      ],
    });
    expect(rows).toEqual([
      { region: 'North', revenue: 12.5 },
      { region: 'South', revenue: null },
    ]);
  });

  // This rule is copied in Rust and must change with it: the live-data gate's `decoded`
  // (crates/validate/src/gates/g4/live.rs) reads the model's answers as the app does, and the
  // fixture writer's `value` (crates/assemble/src/fixture.rs) writes Tableau's booleans the same way.
  it('decodes a boolean in a text field as Tableau writes it', () => {
    const rows = byRegion.decode({
      columns: [{ name: '[Revenue]' }, { name: 'Sales[Region]' }],
      rows: [
        [1, true],
        [2, false],
      ],
    });
    expect(rows.map((r) => r.region)).toEqual(['True', 'False']);
  });

  it('decodes dates and fails on a missing column', () => {
    const monthly = defineQuery({
      name: 'monthly',
      text: 'EVALUATE {}',
      fields: { month: { column: 'Sales[Month]', type: 'date' } },
    });
    const [row] = monthly.decode({ columns: [{ name: 'Sales[Month]' }], rows: [['2024-03-01T00:00:00']] });
    expect(row?.month?.toISOString()).toBe('2024-03-01T00:00:00.000Z');
    expect(() => monthly.decode({ columns: [{ name: 'Sales[Day]' }], rows: [['2024-03-01T00:00:00']] })).toThrow(
      /no column Sales\[Month\]/,
    );
  });

  it('decodes an empty result as no rows on both paths: the JSON endpoint names no columns, the Arrow answer its schema', () => {
    const monthly = defineQuery({
      name: 'monthly',
      text: 'EVALUATE {}',
      fields: { month: { column: 'Sales[Month]', type: 'date' } },
    });
    expect(monthly.decode({ columns: [], rows: [] })).toEqual([]);
    // The connector's Arrow answer of a schema and no batches, which `readArrowAnswer` passes as a table.
    expect(monthly.decode({ columns: [{ name: 'Sales[Month]' }], rows: [] })).toEqual([]);
    expect(() => monthly.decode({ columns: [{ name: 'Sales[Day]' }], rows: [] })).toThrow(/no column Sales\[Month\]/);
  });
});
