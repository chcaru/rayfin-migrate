import * as kit from '@rayfin-migrate/kit';
import { describe, expect, it } from 'vitest';

import { hoveredValues, isRawText, markFormats, textFormats, writesText, type CaptureWorksheet, type Definition } from '../formatcheck.js';
import type { QueryField } from '../input.js';

const field = (key: string, tableauId: string, extra: Partial<QueryField> = {}): QueryField => ({
  key,
  instance: `sum:${key}:qk`,
  tableauId,
  column: `[${key}]`,
  type: 'number',
  role: 'measure',
  title: key,
  ...extra,
});

/** Hovered marks, each with its values and the lines of the tooltip Tableau showed for it (none: no tooltip). */
const evidence = (hovers: readonly { readonly values: readonly (readonly [string, unknown, string])[]; readonly tooltip?: readonly string[] }[]): unknown => ({
  scenarios: [
    {
      sheets: [
        { tooltips: 'absent' },
        {
          tooltips: {
            status: 'ok',
            value: [
              {
                zone: 1,
                worksheet: 'W',
                samples: hovers.map((h) => (h.tooltip === undefined ? null : { lines: h.tooltip.map((text) => ({ runs: [{ text }] })) })),
                hovers: hovers.map((h, i) => ({
                  ...(h.tooltip === undefined ? {} : { sample: i }),
                  mark: { values: h.values.map(([f, value, formatted]) => ({ field: f, value: { value, formatted } })) },
                })),
              },
            ],
          },
        },
      ],
    },
  ],
});

const worksheet = (columns: readonly [string, string, string][], rows: readonly (readonly unknown[])[]): CaptureWorksheet => ({
  name: 'W',
  data: {
    status: 'ok',
    columns: columns.map(([fieldName, fieldId, dataType]) => ({ fieldName, fieldId, dataType })),
    rows: rows.map((r) => r.map((value) => ({ value, formatted: String(value) }))),
  },
});

describe('hoveredValues', () => {
  it('keeps the distinct values of each worksheet, skips nulls, and says whether a tooltip shown for one of them writes the text', () => {
    const got = hoveredValues(
      evidence([
        {
          values: [
            ['SUM(A)', 1.5, '1.50'],
            ['B', null, 'Null'],
            ['SUM(C)', 2024.3819999999998, '2024.3819999999998'],
          ],
        },
        {
          values: [
            ['SUM(A)', 1.5, '1.50'],
            ['SUM(C)', 2024.3819999999998, '2024.3819999999998'],
          ],
          tooltip: ['A: 1.50', 'C: $2,024'],
        },
      ]) as never,
    );
    expect(got?.get('W')).toEqual([
      { field: 'SUM(A)', value: 1.5, text: '1.50', shown: true },
      { field: 'SUM(C)', value: 2024.3819999999998, text: '2024.3819999999998', shown: false },
    ]);
  });

  it('is undefined for a view that records no values of hovered marks', () => {
    expect(hoveredValues({ scenarios: [{ sheets: [{ tooltips: { value: [{ worksheet: 'W', hovers: [{}] }] } }] }] })).toBeUndefined();
  });

  it('pairs a value of Measure Values with the member of Measure Names its mark holds', () => {
    const got = hoveredValues(
      evidence([
        {
          values: [
            ['Measure Names', '[ds].[sum:a:qk]', 'A'],
            ['Measure Values', 1, '1.0'],
          ],
        },
        {
          values: [
            ['Measure Names', '[ds].[sum:b:qk]', 'B'],
            ['Measure Values', 1, '1.0'],
          ],
        },
      ]) as never,
    );
    expect(got?.get('W')?.filter((h) => h.field === 'Measure Values')).toEqual([
      { field: 'Measure Values', value: 1, text: '1.0', shown: false, member: '[ds].[sum:a:qk]' },
      { field: 'Measure Values', value: 1, text: '1.0', shown: false, member: '[ds].[sum:b:qk]' },
    ]);
  });
});

describe('writesText', () => {
  it.each([
    ['Sales: $2,024', '$2,024', true],
    ['Sales: $2,024', '2,024', true],
    ['Sales: $2,024', '2', false],
    ['Sales: $2,024', '024', false],
    ['Rate: 1.5%', '1.5', true],
    ['Rate: 21.5%', '1.5', false],
    ['Rate: 1.50', '1.5', false],
    ['Anything', '', false],
  ])('%j writes %j: %s', (tooltip, text, writes) => {
    expect(writesText(tooltip, text)).toBe(writes);
  });
});

describe('isRawText', () => {
  it.each([
    [816, '816', true],
    [43519.7268, '43519.726800000004', true],
    [43519.7268, '43,520', false],
    [2.5, '2.500', false],
    ['North', 'North', true],
    [{ date: '2020-01-01' }, '2020-01-01', true],
    [{ date: '2020-01-01' }, '1/1/2020', false],
  ])('%j as %s: %s', (value, text, raw) => {
    expect(isRawText(value, text)).toBe(raw);
  });
});

describe('markFormats', () => {
  const sheet = worksheet(
    [
      ['SUM(A)', '[ds].[sum:a:qk]', 'float'],
      ['AGG(D)', '[ds].[usr:d:qk]', 'float'],
      ['SUM(Twice)', '[ds].[sum:t1:qk]', 'float'],
      ['SUM(Twice)', '[ds].[sum:t2:qk]', 'float'],
    ],
    [[47286.36, -38412.05, 1, 2]],
  );
  const query = { fields: [field('a', '[ds].[sum:a:qk]'), field('d', '[ds].[usr:d:qk]'), field('t1', '[ds].[sum:t1:qk]')] };
  const definition: Definition = {
    name: 'q',
    fields: {
      a: { type: 'number', format: undefined },
      d: { type: 'number', format: kit.tableauFormat('*+#,##0,K;#,-##0,K') },
      t1: { type: 'number', format: undefined },
    },
  };

  it('formats each value with the formatter the app draws the field with', () => {
    const hovered = [
      { field: 'SUM(A)', value: 47286.36, text: '47,286', shown: true },
      // A label's text, in no tooltip: a measure's is compared all the same.
      { field: 'AGG(D)', value: -38412.05, text: '-38K', shown: false },
      { field: 'AGG(D)', value: 4100, text: '+4.1K', shown: true },
      { field: 'SUM(Twice)', value: 1, text: '1.0', shown: true },
    ];
    const got = markFormats(hovered, sheet, query, definition, kit);
    expect(got.map((m) => [m.field, m.source, m.values, m.agree, m.notEvaluable])).toEqual([
      ['SUM(A)', 'automatic', 1, 1, undefined],
      ['AGG(D)', 'module', 2, 1, undefined],
      ['SUM(Twice)', undefined, 0, 0, "2 fields of Tableau's summary data have that name"],
    ]);
    expect(got[1]?.differences).toEqual([{ value: 4100, expected: '+4.1K', got: '+4K', inTooltip: true }]);
  });

  it('carries numeric precision into the tooltip pattern override', () => {
    const query = { fields: [field('a', '[ds].[sum:a:qk]', { tableauFormatPrecision: 'fixed' })] };
    const definition: Definition = { name: 'q', fields: { a: { type: 'number', format: undefined } } };
    const hovered = [{ field: 'SUM(A)', value: 504322520323.1548, text: '504,322,520,323.15', shown: true }];
    const texts = { tooltip: new Map([['a', '#,0.00']]), label: new Map<string, string>() };
    const got = markFormats(hovered, sheet, query, definition, kit, undefined, texts);
    expect(got[0]?.agree).toBe(1);
  });

  it("compares a dimension's value only when it is a date a tooltip showed, never Measure Names, nor Measure Values without the app's chart", () => {
    const dims = worksheet(
      [
        ['Region', '[ds].[none:r:nk]', 'string'],
        ['MONTH(Day)', '[ds].[tmn:day:ok]', 'date'],
        ['Measure Names', '[:Measure Names]', 'string'],
        ['Measure Values', '[Multiple Values]', 'float'],
      ],
      [['N', { date: '2020-01-01' }, '[ds].[sum:a:qk]', 1]],
    );
    const dimQuery = {
      fields: [field('r', '[ds].[none:r:nk]', { type: 'string', role: 'dimension' }), field('day', '[ds].[tmn:day:ok]', { type: 'date', role: 'dimension' })],
    };
    const dimDefinition: Definition = {
      name: 'q',
      fields: { r: { type: 'string', format: undefined }, day: { type: 'date', format: kit.tableauDateFormat('mmmm yyyy') } },
    };
    const got = markFormats(
      [
        { field: 'Region', value: 'N', text: 'North (alias)', shown: true },
        { field: 'MONTH(Day)', value: { date: '2020-01-01' }, text: 'January 2020', shown: true },
        { field: 'MONTH(Day)', value: { date: '2020-02-01' }, text: '2/1/2020 12:00:00 AM', shown: false },
        { field: 'Measure Names', value: '[ds].[sum:a:qk]', text: 'A', shown: true },
        { field: 'Measure Values', value: 1, text: '100%', shown: true },
      ],
      dims,
      dimQuery,
      dimDefinition,
      kit,
    );
    expect(got.map((m) => [m.field, m.values, m.agree, m.notEvaluableValues])).toEqual([
      ['Region', 0, 0, 1],
      ['MONTH(Day)', 1, 1, 1],
      ['Measure Names', 0, 0, 1],
      ['Measure Values', 0, 0, 1],
    ]);
    expect(got[1]?.notEvaluable).toBe('1 of a dimension, in no tooltip Tableau showed');
  });

  it('checks each value of Measure Values in the format the app gives its member', () => {
    const mv = worksheet(
      [
        ['Measure Names', '[:Measure Names]', 'string'],
        ['Measure Values', '[Multiple Values]', 'float'],
      ],
      [
        ['[ds].[sum:a:qk]', 0.25],
        ['[ds].[sum:b:qk]', 1234.5],
      ],
    );
    const mvQuery = { fields: [field('mv', '[Multiple Values]')] };
    const measures = {
      names: 'mn',
      values: 'mv',
      members: [
        { key: '[ds].[sum:a:qk]', instance: 'sum:a:qk', title: 'A', tableauFormat: '0.0%' },
        { key: '[ds].[sum:b:qk]', instance: 'sum:b:qk', title: 'B' },
      ],
    };
    const hovered = [
      { field: 'Measure Values', value: 0.25, text: '25.0%', shown: true, member: '[ds].[sum:a:qk]' },
      { field: 'Measure Values', value: 1234.5, text: '1,235', shown: true, member: '[ds].[sum:b:qk]' },
      { field: 'Measure Values', value: 7, text: '7.0', shown: true, member: '[ds].[sum:c:qk]' },
    ];
    const got = markFormats(hovered, mv, mvQuery, undefined, kit, undefined, undefined, measures);
    // B has no format: the automatic format over every value of Measure Values in the view
    // (0.25 and 1234.5, as real) gives no decimals, where B's own value alone would give one.
    expect(got.map((m) => [m.member, m.source, m.values, m.agree, m.notEvaluable])).toEqual([
      ['[ds].[sum:a:qk]', 'sheet', 1, 1, undefined],
      ['[ds].[sum:b:qk]', 'automatic', 1, 1, undefined],
      ['[ds].[sum:c:qk]', undefined, 0, 0, "the app's Measure Values has no such member"],
    ]);
    // The sheet's tooltip format for Measure Values comes before the member's.
    const part = { kind: 'field', field: 'mv', continuous: true, format: '0%' } as const;
    const texts = textFormats({ layers: [{ planLayer: 0, mark: 'bar', tooltipText: [part] }] });
    expect(markFormats(hovered.slice(0, 1), mv, mvQuery, undefined, kit, undefined, texts, measures)[0]).toMatchObject({ source: 'sheet', agree: 0, differences: [{ expected: '25.0%', got: '25%' }] });
  });

  it('checks a member with no format of its own in the format the module gives Measure Values', () => {
    const mv = worksheet(
      [
        ['Measure Names', '[:Measure Names]', 'string'],
        ['Measure Values', '[Multiple Values]', 'float'],
      ],
      [
        ['[ds].[sum:a:qk]', 0.25],
        ['[ds].[sum:b:qk]', 1234.5],
      ],
    );
    const mvQuery = { fields: [field('mv', '[Multiple Values]')] };
    const mvDefinition: Definition = { name: 'q', fields: { mv: { type: 'number', format: kit.tableauFormat('"$"#,##0.00') } } };
    const measures = {
      names: 'mn',
      values: 'mv',
      members: [
        { key: '[ds].[sum:a:qk]', instance: 'sum:a:qk', title: 'A', tableauFormat: '0.0%' },
        { key: '[ds].[sum:b:qk]', instance: 'sum:b:qk', title: 'B' },
      ],
    };
    const hovered = [
      { field: 'Measure Values', value: 0.25, text: '25.0%', shown: true, member: '[ds].[sum:a:qk]' },
      { field: 'Measure Values', value: 1234.5, text: '$1,234.50', shown: true, member: '[ds].[sum:b:qk]' },
    ];
    // A member's own format still comes first; the format set on Measure Values replaces the automatic one.
    const got = markFormats(hovered, mv, mvQuery, mvDefinition, kit, undefined, undefined, measures);
    expect(got.map((m) => [m.member, m.source, m.values, m.agree])).toEqual([
      ['[ds].[sum:a:qk]', 'sheet', 1, 1],
      ['[ds].[sum:b:qk]', 'module', 1, 1],
    ]);
  });

  it("checks a value in the format the sheet's tooltip or label writes it in, where not the field's own", () => {
    const own: Definition = { name: 'q', fields: { ...definition.fields, a: { type: 'number', format: kit.tableauFormat('*+0.0%;-0.0%') } } };
    const hovered = [
      { field: 'SUM(A)', value: 1.007, text: '+101%', shown: true },
      { field: 'SUM(A)', value: 0.25, text: '+25%', shown: false },
    ];
    const part = { kind: 'field', field: 'a', continuous: true, format: '*+0%;-0%' } as const;
    const texts = textFormats({ layers: [{ planLayer: 0, mark: 'bar', tooltipText: [part], labelText: [part] }] });
    expect(markFormats(hovered, sheet, query, own, kit, undefined, texts)[0]).toMatchObject({ source: 'sheet', values: 2, agree: 2 });
    // Without the sheet's formats the module's own writes one more decimal.
    expect(markFormats(hovered, sheet, query, own, kit)[0]).toMatchObject({ source: 'module', values: 2, agree: 0 });
    // A label alone gives the format: a value Tableau's tooltip showed keeps the module's.
    const labelOnly = textFormats({ layers: [{ planLayer: 0, mark: 'bar', labelText: [part] }] });
    expect(markFormats(hovered, sheet, query, own, kit, undefined, labelOnly)[0]).toMatchObject({ source: 'sheet', agree: 1 });
  });

  it('leaves a raw text and an unread worksheet not evaluable, never agreeing', () => {
    const raw = markFormats([{ field: 'SUM(A)', value: 816, text: '816', shown: true }], sheet, query, definition, kit);
    expect(raw).toEqual([
      { field: 'SUM(A)', key: 'a', source: 'automatic', values: 0, agree: 0, differences: [], notEvaluableValues: 1, notEvaluable: '1 written raw, which shows no format' },
    ]);
    const unread = markFormats([{ field: 'SUM(A)', value: 1, text: '1.00', shown: true }], sheet, query, definition, kit, 'the app has no query for the worksheet');
    expect(unread[0]).toMatchObject({ values: 0, agree: 0, notEvaluableValues: 1, notEvaluable: 'the app has no query for the worksheet' });
  });
});
