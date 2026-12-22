import { describe, expect, it } from 'vitest';

import { formatCode, formatOf } from '../formats.js';
import type { QueryField } from '../input.js';
import { queryModule } from '../query.js';

const field = (tableauFormat: string | undefined, type: QueryField['type'] = 'number'): QueryField => ({
  key: 'f',
  instance: 'sum:f:qk',
  tableauId: '[ds].[sum:f:qk]',
  column: '[f]',
  type,
  role: 'measure',
  title: 'f',
  ...(tableauFormat === undefined ? {} : { tableauFormat }),
});

describe('formatOf', () => {
  it.each(['c"$"#,##0;-"$"#,##0', 'c"$"#,##0,.0K;("$"#,##0,.0K)', '0.0%', '#,##0.00', 'n#,##0.0,,"M"', '*+#,##0,K;#,-##0,K', '0.0"x"', 'C1033%', 'C1042%'])('keeps the number format %s for the library', (format) => {
    expect(formatOf(field(format))).toEqual({ tableau: format });
  });

  it.each(['0.00E+00', '# ?/?', '"E+"#,##0E-0', '0.0"x"0', '#,##0.0\\-0;0', 'C2057%', 'C3082%'])('leaves %s, which the library does not write, to the default', (format) => {
    expect(formatOf(field(format))).toBeUndefined();
  });

  it('allows scientific-looking text inside quotes', () => {
    expect(formatOf(field('#,##0" E+"'))).toEqual({ tableau: '#,##0" E+"' });
  });

  it('writes the library call and names the export it uses', () => {
    const used: string[] = [];
    expect(formatCode({ tableau: 'c"$"#,##0' }, (n) => used.push(n))).toBe(`tableauFormat('c"$"#,##0')`);
    expect(formatCode({ named: 'monthPart' }, (n) => used.push(n))).toBe('formats.monthPart');
    expect(used).toEqual(['tableauFormat', 'formats']);
  });

  it.each(['whole', 'fixed', 'double'] as const)('emits %s precision only when supplied', (precision) => {
    const query = { name: 'q', export: 'query', sheet: 'ws:q', fields: [{ ...field('#,0.00'), tableauFormatPrecision: precision }] };
    expect(queryModule(query, 'Synthetic')).toContain(`tableauFormat('#,0.00', { precision: '${precision}' })`);
    expect(queryModule({ ...query, fields: [field('#,0.00')] }, 'Synthetic')).toContain(`tableauFormat('#,0.00')`);
  });

  it('keeps the default for unformatted and non-numeric fields', () => {
    expect(formatOf(field(undefined))).toBeUndefined();
    expect(formatOf(field('0.0%', 'string'))).toBeUndefined();
  });

  it('writes an integer Tableau does not aggregate without grouping, as Tableau does', () => {
    const member = { ...field(undefined), tableauId: '[ds].[none:Code:ok]' };
    expect(formatOf(member)).toEqual({ named: 'wholeNumber' });
    expect(formatOf({ ...member, real: true })).toBeUndefined();
    expect(formatOf({ ...member, tableauFormat: '#,##0' })).toEqual({ tableau: '#,##0' });
  });

  it.each([
    ['[ds].[yr:Order Date:ok]', undefined, 'wholeNumber'],
    ['[ds].[hr:Order Date:ok]', undefined, 'wholeNumber'],
    ['[ds].[qr:Order Date:ok]', undefined, 'quarterPart'],
    ['[ds].[mn:Order Date:ok]', undefined, 'monthPart'],
    ['[ds].[mn:Order Date:ok]', 'iLLL', 'monthPartShort'],
    ['[ds].[mn:Order Date:ok]', 'iLLLLL', 'monthPartNarrow'],
    ['[ds].[my:Order Date:ok]', undefined, 'monthYearPart'],
    ['[ds].[wd:Order Date:ok]', undefined, 'weekdayPart'],
    ['[ds].[wd:Order Date:ok]', 'ieee', 'weekdayPartShort'],
    ['[ds].[hr:Order Date:ok]', 'ih a', 'hourPart12'],
    ['[ds].[yr:Order Date:ok]', 'iyy', 'yearPartShort'],
    ['[ds].[wk:Order Date:ok]', undefined, 'weekPart'],
    ['[ds].[wd:Order Date:ok]', 'EEE', undefined],
    ['[ds].[wk:Order Date:ok]', 'iww', undefined],
  ])('shows the date part %s (format %s) as %s', (tableauId, tableauFormat, expected) => {
    expect(formatOf({ ...field(tableauFormat), tableauId })).toEqual(expected === undefined ? undefined : { named: expected });
  });

  it('emits the default month-and-year formatter without applying the authored dates or changing the key type', () => {
    const month = { ...field("*mmm 'yy"), tableauId: '[ds].[my:Order Date:ok]', columnFormat: '*m/d/yy', role: 'dimension' as const };
    const code = queryModule({ name: 'monthly', export: 'monthly', sheet: 'ws:Monthly', fields: [month] }, 'Monthly');
    expect(code).toContain("type: 'number', role: 'dimension', title: 'f', format: formats.monthYearPart");
  });

  it.each([
    ['[ds].[tmn:Order Date:qk]', undefined, undefined, 'monthDate'],
    ['[ds].[twk:Order Date:qk]', undefined, undefined, 'dayDate'],
    ['[ds].[tdy:Order Date:qk]', undefined, 'en_GB', 'dayDateDayFirst'],
    ['[ds].[none:Order Date:qk]', undefined, 'en_GB', 'shortDateDayFirst'],
    ['[ds].[none:Order Date:qk]', undefined, 'en_US', 'shortDate'],
    ['[ds].[tyr:Order Date:qk]', undefined, 'en_GB', 'yearDate'],
    ['[ds].[tqr:Order Date:qk]', undefined, 'en_US', 'quarterDate'],
    ['[ds].[tmi:Order Date:qk]', undefined, 'en_US', 'minuteDate'],
    ['[ds].[tmi:Order Date:qk]', undefined, 'en_GB', undefined],
    ['[ds].[thr:Order Date:qk]', undefined, 'en_US', undefined],
    ['[Parameters].[Parameter 1]', undefined, 'en_US', 'shortDate'],
    ['[ds].[twk:Order Date:qk]', '*', 'en_US', 'shortDate'],
    ['[ds].[twk:Order Date:qk]', '*', 'en_GB', undefined],
    ['[ds].[tmn:Order Date:qk]', undefined, 'en_IN', 'monthDate'],
    ['[ds].[none:Order Date:qk]', undefined, 'en_IN', undefined],

    ['[ds].[tmn:Order Date:qk]', undefined, 'de_DE', undefined],
  ])('writes the date %s (format %s, locale %s) in the automatic form %s', (tableauId, tableauFormat, locale, expected) => {
    expect(formatOf({ ...field(tableauFormat, 'date'), tableauId }, locale)).toEqual(expected === undefined ? undefined : { named: expected });
  });

  it.each([
    ['[ds].[none:Stamp:qk]', undefined, 'en_US', 'shortDateTime'],
    ['[ds].[attr:Stamp:qk]', undefined, undefined, 'shortDateTime'],
    ['[ds].[max:Stamp:qk]', undefined, 'en_US', 'shortDateTime'],
    ['[ds].[none:Stamp:qk]', undefined, 'en_GB', 'shortDateDayFirst'],
    ['[ds].[tdy:Stamp:qk]', undefined, 'en_US', 'dayDate'],
    ['[ds].[tmi:Stamp:qk]', undefined, 'en_US', 'minuteDate'],
    ['[ds].[none:Stamp:qk]', '*', 'en_US', undefined],
  ])('writes the date and time %s (format %s, locale %s) in the automatic form %s', (tableauId, tableauFormat, locale, expected) => {
    expect(formatOf({ ...field(tableauFormat, 'date'), tableauId, dateTime: true }, locale)).toEqual(expected === undefined ? undefined : { named: expected });
  });

  it.each([
    ['*mmm yy', { tableauDate: '*mmm yy' }],
    ['*MMMM YYYY', { tableauDate: '*MMMM YYYY' }],
    ['iLLL', { tableauDate: 'iLLL' }],
    ['*', undefined],
    ['S', undefined],
  ])('writes the date format %s through the library', (tableauFormat, expected) => {
    expect(formatOf({ ...field(tableauFormat, 'date'), tableauId: '[ds].[tmn:Order Date:qk]' }, 'en_US')).toEqual(expected);
    const used: string[] = [];
    if (expected !== undefined) expect(formatCode(expected, (n) => used.push(n))).toBe(`tableauDateFormat('${tableauFormat}')`);
    expect(used).toEqual(expected === undefined ? [] : ['tableauDateFormat']);
  });

  it('writes a custom date bin as its truncation, unless the instance truncates it itself', () => {
    expect(formatOf({ ...field(undefined, 'date'), tableauId: '[ds].[none:Bin:ok]', dateBin: 'twk' })).toEqual({ named: 'dayDate' });
    expect(formatOf({ ...field(undefined, 'date'), tableauId: '[ds].[tmn:Bin:ok]', dateBin: 'twk' })).toEqual({ named: 'monthDate' });
  });
});

describe('member aliases and automatic formats', () => {
  it('wraps the field format in the aliases of its members', () => {
    const aliases = [{ member: 'alpha', label: 'Group A' }];
    expect(formatOf({ ...field(undefined, 'string'), aliases })).toEqual({ aliases: [['alpha', 'Group A']], base: { named: 'text' } });
    expect(formatOf({ ...field('#,##0'), aliases })).toEqual({ aliases: [['alpha', 'Group A']], base: { tableau: '#,##0' } });
    const used: string[] = [];
    expect(formatCode({ aliases: [['alpha', 'Group A']], base: { named: 'text' } }, (n) => used.push(n))).toBe("aliasFormat([['alpha', 'Group A']], formats.text)");
    expect(used).toEqual(['aliasFormat', 'formats']);
  });

  it("writes Tableau's own percent where the view chose it, the workbook's pattern otherwise", () => {
    expect(formatOf({ ...field('p0.00%'), automaticFormat: true })).toEqual({ named: 'automaticPercent' });
    expect(formatOf(field('p0.00%'))).toEqual({ tableau: 'p0.00%' });
  });
});