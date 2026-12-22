import { describe, expect, it } from 'vitest';

import {
  aliasFormat,
  automaticDateTickLabel,
  automaticDateTickStep,
  automaticDateTicks,
  automaticNumberFormat,
  automaticPercentFormat,
  automaticPercentTickLabel,
  automaticTickLabel,
  automaticTickStep,
  formatWith,
  formats,
  isFormatDefined,
  plainText,
  tableauDate,
  tableauDateFormat,
  tableauFormat,
  tableauNumber,
  tickStep,
  tickValues,
} from './format.js';

describe('automatic tick labels', () => {
  it('writes thousands as K from a step of a thousand, plain digits below', () => {
    expect([0, 1000, 19000, -6000].map((v) => automaticTickLabel(v, 1000))).toEqual(['0K', '1K', '19K', '-6K']);
    expect([0, 500, 1000, 4500].map((v) => automaticTickLabel(v, 500))).toEqual(['0', '500', '1000', '4500']);
    expect([0, 0.5, 1].map((v) => automaticTickLabel(v, 0.5))).toEqual(['0.0', '0.5', '1.0']);
    expect([0, 2500].map((v) => automaticTickLabel(v, 2500))).toEqual(['0.0K', '2.5K']);
  });

  it('writes the ticks of an automatic percent axis as percentages with the decimals of the step', () => {
    expect([0, 0.05, 0.5, 1.05].map((v) => automaticPercentTickLabel(v, 0.05))).toEqual(['0%', '5%', '50%', '105%']);
    expect([1, 0.8, 0].map((v) => automaticPercentTickLabel(v, 0.2))).toEqual(['100%', '80%', '0%']);
    expect([0.025, 0.03].map((v) => automaticPercentTickLabel(v, 0.005))).toEqual(['2.5%', '3.0%']);
    // Past 100% the same rule, never in thousands; negatives with an ASCII hyphen.
    expect([0, 1.5, 2.5, 20].map((v) => automaticPercentTickLabel(v, 0.5))).toEqual(['0%', '150%', '250%', '2000%']);
    expect([-0.1, -0].map((v) => automaticPercentTickLabel(v, 0.1))).toEqual(['-10%', '0%']);
  });

  it('counts the ticks of an automatic percent axis by the width of its percent labels', () => {
    const plain = automaticTickStep([0, 2.5], 200, { horizontal: true });
    const percent = automaticTickStep([0, 2.5], 200, { horizontal: true, percent: true });
    expect(percent).toBeGreaterThanOrEqual(plain);
    expect(automaticTickStep([2.5, 0], 200, { horizontal: true, percent: true })).toBe(percent);
  });

  it('follows the step Vega puts between ticks', () => {
    expect(tickStep(0, 19093, 26)).toBe(1000);
    expect(tickStep(0, 1400, 15)).toBe(100);
    expect(tickStep(-7000, 2000, 19)).toBe(500);
  });

  it("lists an author's tick spacing within the domain, from its origin", () => {
    expect(tickValues([-1000, 275000], 50000)).toEqual([0, 50000, 100000, 150000, 200000, 250000]);
    expect(tickValues([12, 3], 5, 1)).toEqual([6, 11]);
    expect(tickValues([0, 0.3], 0.1)).toEqual([0, 0.1, 0.2, 0.3]);
    expect(tickValues([0, 1], 0)).toEqual([]);
  });
});

describe('automatic date ticks', () => {
  const utc = (y: number, m: number, d: number): number => Date.UTC(y, m - 1, d);
  const padded = (lo: number, hi: number): number[] => [lo - (hi - lo) * 0.05, hi + (hi - lo) * 0.05];
  const labels = (domain: number[], length: number, level?: string): string[] =>
    automaticDateTicks(domain, length, level).map((v) => automaticDateTickLabel(v, automaticDateTickStep(domain, length, level)));

  it('steps by the finest calendar interval at least 65 pixels wide, from the first boundary in the domain', () => {
    const weekly = padded(utc(2019, 12, 29), utc(2023, 12, 24));
    expect(automaticDateTickStep(weekly, 944)).toEqual({ unit: 'month', count: 4 });
    // The tick that would fall in the last few pixels is dropped.
    expect(labels(weekly, 944)).toEqual(['Nov 19', 'Mar 20', 'Jul 20', 'Nov 20', 'Mar 21', 'Jul 21', 'Nov 21', 'Mar 22', 'Jul 22', 'Nov 22', 'Mar 23', 'Jul 23', 'Nov 23']);
    const weeks = padded(utc(2023, 4, 23), utc(2023, 12, 24));
    expect(automaticDateTickStep(weeks, 432)).toEqual({ unit: 'week', count: 6 });
    expect(labels(weeks, 432)).toEqual(['May 21', 'Jul 2', 'Aug 13', 'Sep 24', 'Nov 5', 'Dec 17']);
  });

  it('writes years on even steps, and never ticks a year field below a year', () => {
    const years = padded(utc(1997, 1, 1), utc(2015, 1, 1));
    expect(labels(years, 840)).toEqual(['1998', '2000', '2002', '2004', '2006', '2008', '2010', '2012', '2014']);
    expect(automaticDateTickStep(padded(utc(2020, 1, 1), utc(2023, 1, 1)), 2000, 'year')).toEqual({ unit: 'year', count: 1 });
  });

  it('wants about 65 pixels between date ticks, but keeps three intervals on a short axis', () => {
    // Half a year would be 61 pixels apart here: too close.
    expect(automaticDateTickStep(padded(utc(2020, 1, 1), utc(2023, 1, 1)), 402)).toEqual({ unit: 'year', count: 1 });
    // Years 60 pixels apart, which two-year steps would leave with one interval.
    expect(labels(padded(utc(2021, 1, 1), utc(2024, 1, 1)), 200, 'year')).toEqual(['2021', '2022', '2023', '2024']);
  });
});

describe('date part formats', () => {
  it('names months, quarters and weekdays as Tableau shows them', () => {
    expect([1, 12].map((n) => formats.monthPart.format(n))).toEqual(['January', 'December']);
    expect([1, 12].map((n) => formats.monthPartShort.format(n))).toEqual(['Jan', 'Dec']);
    expect([1, 4].map((n) => formats.quarterPart.format(n))).toEqual(['Q1', 'Q4']);
    expect([1, 2, 7].map((n) => formats.weekdayPart.format(n))).toEqual(['Sunday', 'Monday', 'Saturday']);
    expect(formats.wholeNumber.format(2024)).toBe('2024');
  });

  it("writes a date part in the workbook's ICU pattern (`ieee`, `ih a`, `iLLLLL`)", () => {
    expect([1, 2, 7].map((n) => formats.weekdayPartShort.format(n))).toEqual(['Sun', 'Mon', 'Sat']);
    expect([1, 3].map((n) => formats.weekdayPartNarrow.format(n))).toEqual(['S', 'T']);
    expect([1, 9].map((n) => formats.monthPartNarrow.format(n))).toEqual(['J', 'S']);
    expect([0, 11, 12, 16, 23].map((n) => formats.hourPart12.format(n))).toEqual(['12 AM', '11 AM', '12 PM', '4 PM', '11 PM']);
    expect([2024, 2005].map((n) => formats.yearPartShort.format(n))).toEqual(['24', '05']);
    expect(formats.weekPart.format(31)).toBe('Week 31');
    expect([24, null].map((v) => formats.hourPart12.format(v))).toEqual(['24', '']);
  });

  it('shows a value that is no date part as it is', () => {
    expect([0, 13, 2.5, null, 'x'].map((v) => formats.monthPart.format(v))).toEqual(['0', '13', '2.5', '', 'x']);
  });

  it('names the month and four-digit year of the integer key, across a year boundary', () => {
    expect([218407, 218412, 218501, 701].map((v) => formats.monthYearPart.format(v))).toEqual(['July 2184', 'December 2184', 'January 2185', 'January 0007']);
  });

  it('shows an invalid month-and-year key as it is, without rolling over to another month', () => {
    expect([null, 0, 218400, 218413, -218407, 218407.5, 1000001].map((v) => formats.monthYearPart.format(v))).toEqual(['', '0', '218400', '218413', '-218407', '218407.5', '1000001']);
  });
});

describe('automatic date forms', () => {
  it('writes truncated and whole dates as Tableau writes them without a format', () => {
    const d = new Date('2023-12-31T00:00:00Z');
    expect(formats.yearDate.format(d)).toBe('2023');
    expect(formats.quarterDate.format(d)).toBe('2023 Q4');
    expect(formats.monthDate.format(d)).toBe('December 2023');
    expect(formats.dayDate.format(d)).toBe('December 31, 2023');
    expect(formats.dayDateDayFirst.format(d)).toBe('31 December 2023');
    expect(formats.shortDate.format(new Date('2020-01-01T00:00:00Z'))).toBe('1/1/2020');
    expect(formats.shortDateDayFirst.format(new Date('2021-11-13T00:00:00Z'))).toBe('13/11/2021');
    expect(formats.quarterDate.unit).toBe('quarter');
  });

  // Tableau's own text shapes (en_US): an untruncated date and time keeps its time, midnight and
  // noon included; a minute truncation is written out with `at`. A narrow no-break space comes
  // before AM and PM.
  it.each([
    ['2025-08-01T00:00:00Z', '8/1/2025 12:00:00\u202fAM', 'August 1, 2025 at 12:00\u202fAM'],
    ['2024-06-07T19:41:00Z', '6/7/2024 7:41:00\u202fPM', 'June 7, 2024 at 7:41\u202fPM'],
    ['2019-12-09T12:05:07Z', '12/9/2019 12:05:07\u202fPM', 'December 9, 2019 at 12:05\u202fPM'],
    ['2021-03-14T09:00:59Z', '3/14/2021 9:00:59\u202fAM', 'March 14, 2021 at 9:00\u202fAM'],
  ])('writes the date and time %s as %s and its minute as %s', (iso, whole, minute) => {
    expect(formats.shortDateTime.format(new Date(iso))).toBe(whole);
    expect(formats.minuteDate.format(new Date(iso))).toBe(minute);
  });

  it('keeps the day level for the date-and-time forms, so a date axis is unchanged', () => {
    expect([formats.shortDateTime.unit, formats.minuteDate.unit]).toEqual(['day', 'day']);
    expect(formats.shortDateTime.format('not a date')).toBe('not a date');
  });
});

describe('Tableau number formats', () => {
  const write = (pattern: string, values: readonly unknown[]): string[] => values.map(tableauNumber(pattern));

  it('scales by a thousand per trailing comma, with literals around the number', () => {
    expect(write('c"$"#,##0,.0K', [715800, 1234567, -2500, 0])).toEqual(['$715.8K', '$1,234.6K', '-$2.5K', '$0.0K']);
    expect(write('#,##0,,.0M', [2345678, 999])).toEqual(['2.3M', '0.0M']);
  });

  it('groups by a comma between placeholders and pads to the zeros', () => {
    expect(write('n#,##0', [1234567.4, 0.4, -1234.5])).toEqual(['1,234,567', '0', '-1,235']);
    expect(write('#,##0.00', [3.14159, 1000])).toEqual(['3.14', '1,000.00']);
    expect(write('0.0#', [1.25, 1, 1.255])).toEqual(['1.25', '1.0', '1.26']);
    expect(write('#.##', [0.5, 12])).toEqual(['.5', '12']);
  });

  it('multiplies by a hundred per percent sign, past the kind prefix', () => {
    expect(write('p0.0%', [0.1234, 1, -0.05])).toEqual(['12.3%', '100.0%', '-5.0%']);
  });

  it('gives negatives their own section with the absolute value, and zero its own', () => {
    expect(write('n0;-0', [3, -3])).toEqual(['3', '-3']);
    expect(write('*0% ▲;0% ▼;', [0.12, -0.07, 0])).toEqual(['12% ▲', '7% ▼', '']);
    expect(write('C1033!en_US!"$"#,##0;("$"#,##0)', [-1500])).toEqual(['($1,500)']);
  });

  // Each shape of section the captured workbooks write, by where its literals stand, at values of
  // the kinds Tableau's summary data and rendered marks show for it.
  it.each([
    ['sections: positive, negative, zero', '*0% ▲;0% ▼;', [0.27, -0.04, 0], ['27% ▲', '4% ▼', '']],
    ['a sign of its own in each section', '*+#,##0%;-#,##0%', [0.27, -0.04], ['+27%', '-4%']],
    ['literal before the digits', 'c"$"#,##0;-"$"#,##0', [4321.4, -612.5], ['$4,321', '-$613']],
    ['literal after the digits, scaled', '*#,##0,.0K ▲;#,##0,.0K ▼', [31400, -31400], ['31.4K ▲', '31.4K ▼']],
    ['literal among the digits, then a scaling comma', '*+#,##0,K;#,-##0,K', [-31400, -950], ['-31K', '-1K']],
    ['literal among the digits, nothing scaled', '#,-##0', [21], ['-21']],
    ['two scaling commas', '"$"#,##0,,.0M;("$"#,##0,,.0M)', [2340000, -560000], ['$2.3M', '($0.6M)']],
    ['percent', 'p0.0%', [0.1234], ['12.3%']],
    // A value written as zero takes the zero section, else the positive one, whatever its sign.
    ['a zero section of a literal, at values that round to zero', '*+0.0%;-0.0%;=', [-0.0004, 0.0003, 0.0012], ['=', '=', '+0.1%']],
    ['a zero section with digits, at zero', '*+0.0%;-0.0%;   0.0%', [0, -0.002], ['   0.0%', '-0.2%']],
    ['no zero section, at a negative that rounds to zero', '*+ 0.0%; - 0.0%', [-0.0004, -0.0006], ['+ 0.0%', ' - 0.1%']],
  ])('writes %s', (_shape, pattern, values, expected) => {
    expect(write(pattern, values)).toEqual(expected);
  });

  // A standard currency format is the kind prefix and its locale id with no pattern after it; the
  // shapes are those of Tableau's tooltips and summary data for each locale captured.
  it.each([
    ['en-US: grouped, two decimals', 'C1033%', [4321.456, 87, 0.5, 9876543.2], ['$4,321.46', '$87.00', '$0.50', '$9,876,543.20']],
    ['ko-KR: grouped, no decimals', 'C1042%', [357.6, 31234.5, 12], ['₩358', '₩31,235', '₩12']],
    ['a locale whose currency is not measured: the default number', 'C2057%', [4321.456], ['4,321.46']],
  ])('writes the standard currency of %s', (_shape, pattern, values, expected) => {
    expect(write(pattern, values)).toEqual(expected);
  });

  it('writes a whole number in a bare custom format without grouping', () => {
    // As Tableau writes an integer parameter whose display format is `*` in a tooltip.
    expect(write('*', [2023, -1500, 7])).toEqual(['2023', '-1500', '7']);
  });

  it('writes a standard number format as the default number', () => {
    // `N` is the kind prefix with no pattern after it; Tableau writes its whole numbers grouped.
    expect(write('N', [1810, 12476, 23, -4500])).toEqual(['1,810', '12,476', '23', '-4,500']);
  });

  it('keeps a literal among the digits where it stands, counted from the right, when the digits reach it', () => {
    // Excel's placement; no captured value reaches the literal, so Tableau's is not measured here.
    expect(write('*+#,##0,K;#,-##0,K', [-1234567])).toEqual(['1,-235K']);
    expect(write('000-0000', [5551234, 42])).toEqual(['555-1234', '000-0042']);
  });

  it.each([
    ['0', 1234567890123456, '1234567890123456'],
    ['#,0.00', 1234567890123456, '1,234,567,890,123,456.00'],
    ['0.00%', 1234567890123456, '123456789012345600.00%'],
    ['#,0,.0', 1234567890123456, '1,234,567,890,123.5'],
    ['0;(0);0', -1234567890123456, '(1234567890123456)'],
    ['0', 9007199254740991, '9007199254740991'],
    ['#,0.00', 9007199254740993n, '9,007,199,254,740,993.00'],
    ['#,0,.0', -1234567890123456450n, '-1,234,567,890,123,456.5'],
    ['0.000', 123456789012345, '123456789012345.000'],
    ['0.00%', 123456789012345, '12345678901234500.00%'],
  ] as const)('keeps whole digits with %s on %s', (pattern, value, expected) => {
    expect(tableauFormat(pattern, { precision: 'whole' }).format(value)).toBe(expected);
  });

  it('keeps the default and opt-in formats distinct, including in the Vega registry', () => {
    const pattern = '#,0.00';
    const value = Number('12345678901234.5678');
    expect(tableauFormat(pattern).format(value)).toBe('12,345,678,901,234.60');
    expect(tableauFormat(pattern, { precision: 'whole' }).format(value)).toBe('12,345,678,901,234.60');
    const fixed = tableauFormat(pattern, { precision: 'fixed' });
    expect(fixed.id).not.toBe(tableauFormat(pattern).id);
    expect(formatWith(fixed.id, value)).toBe('12,345,678,901,234.57');
    expect(formatWith(tableauFormat(pattern).id, value)).toBe('12,345,678,901,234.60');
  });

  it('keeps cents on a large fixed decimal', () => {
    const format = tableauFormat('#,0.00', { precision: 'fixed' });
    expect(format.format(504322520323.1548)).toBe('504,322,520,323.15');
  });

  it.each([
    ['0.000', 123456789012345, '123456789012345.000'],
    ['0.00%', 9007199254740991, '900719925474099000.00%'],
    ['#,0', 1e21, '1,000,000,000,000,000,000,000'],
  ] as const)('scales a rounded double exactly under %s at %s', (pattern, value, expected) => {
    expect(tableauFormat(pattern, { precision: 'double' }).format(value)).toBe(expected);
  });

  it('writes what is not a finite number as plain text', () => {
    expect(write('0.0', [null, 'n/a', true, Number.NaN])).toEqual(['', 'n/a', 'True', 'NaN']);
  });

  it('registers one format per pattern under an id the registry accepts', () => {
    const f = tableauFormat('c"$"#,##0,.0K');
    expect(tableauFormat('c"$"#,##0,.0K')).toBe(f);
    expect(isFormatDefined(f.id)).toBe(true);
    expect(f.format(715800)).toBe('$715.8K');
    expect(plainText(false)).toBe('False');
  });
});
describe('member aliases', () => {
  it('shows an aliased member by its label and any other member in the base format', () => {
    const f = aliasFormat([['alpha', 'Group A'], ['', 'None'], ['2', 'Two']], formats.text);
    expect(['alpha', 'beta', null, 2].map((v) => f.format(v))).toEqual(['Group A', 'beta', 'None', 'Two']);
    const dated = aliasFormat([['2024-03-01T00:00:00.000Z', 'Launch']], formats.date);
    expect([new Date(Date.UTC(2024, 2, 1)), new Date(Date.UTC(2024, 2, 2))].map((v) => dated.format(v))).toEqual(['Launch', '2024-03-02']);
    expect(dated.unit).toBe('day');
  });

  it('finds a boolean held as text under the key Tableau gives booleans', () => {
    const f = aliasFormat([['false', 'No'], ['true', 'Yes']], formats.text);
    expect([true, 'True', 'false', 'FALSE', 'Truth'].map((v) => f.format(v))).toEqual(['Yes', 'Yes', 'No', 'No', 'Truth']);
    const exact = aliasFormat([['True', 'Kept'], ['true', 'Lower']], formats.text);
    expect(exact.format('True')).toBe('Kept');
  });

  it('gives one id per list and base', () => {
    const a = aliasFormat([['alpha', 'Group A']], formats.text);
    expect(aliasFormat([['alpha', 'Group A']], formats.text).id).toBe(a.id);
    expect(aliasFormat([['alpha', 'Group B']], formats.text).id).not.toBe(a.id);
    expect(aliasFormat([['alpha', 'Group A']], formats.number).id).not.toBe(a.id);
    expect(isFormatDefined(a.id)).toBe(true);
  });
});

describe('automatic number format', () => {
  // Each case is a value alone in its view, as Tableau writes it.
  it.each([
    [1, true, '1.000'],
    [-1, true, '-1.000'],
    [0.15, false, '0.1500'],
    [0.7, false, '0.7000'],
    [6.25, false, '6.250'],
    [17.25, false, '17.25'],
    [36.48, false, '36.48'],
    [26666.37, false, '26,666'],
    [1279585.23, false, '1,279,585'],
    [636980, true, '636,980'],
    [0, true, '0'],
    [636980, false, '636,980'],
  ])('writes the lone value %s (real %s) as %s', (value, real, expected) => {
    expect(automaticNumberFormat([value], real)?.format(value)).toBe(expected);
  });

  it('reads the decimals of equal values from their magnitude, and of other values from their range', () => {
    expect(automaticNumberFormat([2.5, 2.5])?.format(2.5)).toBe('2.500');
    expect(automaticNumberFormat([2.5, 3])?.format(2.5)).toBe('2.5000');
    expect(automaticNumberFormat([])).toBeUndefined();
  });

  // Values whose double lies just below a half: Tableau rounds the first 15 significant digits,
  // half away from zero, where Intl rounds the shortest decimal that reads back as the double.
  it.each([
    [-1.1349999999999998, 20, '-1.14'],
    [1.005, 20, '1.01'],
    [2.0005, 2, '2.001'],
    [8.049999999999999, 200, '8.1'],
  ])('rounds %s over a range of %s from its first 15 digits, half away from zero, as %s', (value, range, expected) => {
    expect(automaticNumberFormat([value, value + range], true)?.format(value)).toBe(expected);
  });
});

describe('automatic percent', () => {
  it('writes a percent quick table calculation with two decimals', () => {
    expect([0.555556, 0, -0.0125, 1].map((v) => formats.automaticPercent.format(v))).toEqual(['55.56%', '0.00%', '-1.25%', '100.00%']);
  });

  // The shapes of Tableau's tooltips: the automatic number rule on the values as percentages.
  it.each([
    ['a range of hundreds of points: one decimal', [0.4, -0.18764, 4.21357], ['40.0%', '-18.8%', '421.4%']],
    ['a range of tens of points: two decimals', [0.61237, 0.2105], ['61.24%', '21.05%']],
    ['a range of a few points: three decimals', [0.0245, 0.00871, 0], ['2.450%', '0.871%', '0.000%']],
    ['a lone value under one point: four decimals', [0.0067], ['0.6700%']],
    ['a lone value of a few points: three decimals', [0.02718], ['2.718%']],
  ])('writes %s', (_shape, values, expected) => {
    const format = automaticPercentFormat(values);
    expect(values.map((v) => format?.format(v))).toEqual(expected);
  });

  it('has no format for no values or only zeros', () => {
    expect(automaticPercentFormat([])).toBeUndefined();
    expect(automaticPercentFormat([0, 0])).toBeUndefined();
  });
});
describe('Tableau date formats', () => {
  const sep1 = new Date('2022-09-01T00:00:00Z');
  it('reads a custom format, marked by a leading *, in any case', () => {
    expect(tableauDate('*mmmm yyyy')(sep1)).toBe('September 2022');
    expect(tableauDate('*MMMM YYYY')(sep1)).toBe('September 2022');
    expect(tableauDate('*dd mmm yyyy')(new Date('2025-03-09T00:00:00Z'))).toBe('09 Mar 2025');
    expect(tableauDate('*dd mmmm yyyy')(new Date('2026-08-10T00:00:00Z'))).toBe('10 August 2026');
    expect(tableauDate("*mmm'yy")(sep1)).toBe("Sep'22");
    expect(tableauDate('*m/d/yy')(sep1)).toBe('9/1/22');
    expect(tableauDate('*mmmmm')(sep1)).toBe('S');
    expect(tableauDate('*dddd, mmmm d, yyyy')(sep1)).toBe('Thursday, September 1, 2022');
  });
  it('writes quoted and escaped literals, quarters, weeks and the day of the year', () => {
    expect(tableauDate('*"Q"q yyyy')(sep1)).toBe('Q3 2022');
    expect(tableauDate('*yyyy\\ \\Www')(new Date('2022-01-02T00:00:00Z'))).toBe('2022 W2');
    expect(tableauDate('*y')(new Date('2022-02-01T00:00:00Z'))).toBe('32');
    expect(tableauDate('*w')(sep1)).toBe('5');
  });
  it('reads minutes after an hour and a 12-hour clock', () => {
    const t = new Date('2022-09-01T15:04:05Z');
    expect(tableauDate('*yyyy-mm-dd hh:mm:ss')(t)).toBe('2022-09-01 15:04:05');
    expect(tableauDate('*h:nn AM/PM')(t)).toBe('3:04 PM');
  });
  it('reads an ICU format and skips a locale', () => {
    expect(tableauDate('iLLL')(sep1)).toBe('Sep');
    expect(tableauDate('iyy')(sep1)).toBe('22');
    expect(tableauDate('*!en_US! mmmm yyyy')(sep1)).toBe('September 2022');
  });
  it('writes values that are not dates as text, and knows its finest unit', () => {
    expect(tableauDate('*mmmm yyyy')(null)).toBe('');
    expect(tableauDate('*mmmm yyyy')(sep1.getTime())).toBe('September 2022');
    expect(tableauDateFormat('*mmmm yyyy').unit).toBe('month');
    expect(tableauDateFormat('*dd mmm yyyy').unit).toBe('day');
    expect(tableauDateFormat('*yyyy').unit).toBe('year');
    expect(tableauDateFormat('*mmmm yyyy')).toBe(tableauDateFormat('*mmmm yyyy'));
  });
});