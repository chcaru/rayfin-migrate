import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { accessFormat, ExactNumber, type RegionalSettings } from './index.js';
import { fnv1a, formatWith, tableauFormatId } from './format.js';

type Reading = {
  readonly id: number;
  readonly pattern: string;
  readonly decimalPlaces: number | null;
  readonly shown?: string;
  readonly error?: string;
} & (
  | { readonly type: 'currency'; readonly value: string | null }
  | { readonly type: 'double' | 'long'; readonly value: number | null }
  | { readonly type: 'dateTime'; readonly value: readonly [number, number, number, number, number, number] | null }
  | { readonly type: 'yesNo'; readonly value: boolean }
);

type CaseInput = Pick<Reading, 'id' | 'pattern' | 'decimalPlaces' | 'type' | 'value'>;

interface CaseMatrix {
  readonly values: Readonly<Record<CaseInput['type'], readonly CaseInput['value'][]>>;
  readonly groups: readonly {
    readonly patterns: readonly string[];
    readonly places: readonly (number | null)[];
    readonly types: readonly CaseInput['type'][];
    readonly values?: readonly CaseInput['value'][];
  }[];
}

const fixture = (name: string): string => readFileSync(join(process.cwd(), 'src', '__fixtures__', name), 'utf8');
const record = JSON.parse(fixture('access_format_access.json')) as {
  readonly regional: RegionalSettings;
  readonly complete: true;
  readonly cases: readonly Reading[];
};
const { regional } = record;

function caseValue(reading: Reading): unknown {
  if (reading.value === null) return null;
  switch (reading.type) {
    case 'currency': return ExactNumber.parse(reading.value);
    case 'dateTime': {
      const [y, m, d, h, n, s] = reading.value;
      return new Date(Date.UTC(y, m - 1, d, h, n, s));
    }
    default: return reading.value;
  }
}

describe('accessFormat', () => {
  it('records the complete ordered expansion of the cases file', () => {
    const matrix = JSON.parse(fixture('access_format_cases.json')) as CaseMatrix;
    const expected: CaseInput[] = [];
    for (const group of matrix.groups) {
      for (const pattern of group.patterns) {
        for (const decimalPlaces of group.places) {
          for (const type of group.types) {
            for (const value of group.values ?? matrix.values[type]) {
              expected.push({ id: expected.length + 1, pattern, decimalPlaces, type, value });
            }
          }
        }
      }
    }
    expect(record.cases.map(({ id, pattern, decimalPlaces, type, value }) => ({
      id, pattern, decimalPlaces, type, value,
    }))).toEqual(expected);
  });

  it('matches every displayed value in the completed Access record', () => {
    expect(record.complete).toBe(true);
    expect(record.cases.filter((reading) => reading.shown === undefined || reading.error !== undefined)).toEqual([]);
    const differences = [];
    for (const reading of record.cases) {
      const options = reading.decimalPlaces === null ? undefined : { decimalPlaces: reading.decimalPlaces };
      // The assembler will emit Currency when a Currency field has no Format.
      const pattern = reading.pattern === '' && reading.type === 'currency' ? 'Currency' : reading.pattern;
      try {
        const yours = accessFormat(pattern, regional, options).format(caseValue(reading));
        if (yours !== reading.shown) differences.push({ id: reading.id, yours });
      } catch (error) {
        differences.push({ id: reading.id, error: error instanceof Error ? error.message : String(error) });
      }
    }
    const details = differences.map((difference) => `ACCESS_MISMATCH ${JSON.stringify(difference)}`).join('\n');
    expect(differences.length, details).toBe(0);
  });

  it('escapes the pattern and hashes the settings in contract order, regardless of input key order', () => {
    const j = JSON.stringify(regional);
    const reordered = Object.fromEntries(Object.entries(regional).reverse()) as unknown as RegionalSettings;
    const format = accessFormat('0.00', regional);
    expect(format.id).toBe(`access:0_2e.00:auto:${fnv1a(j, 0x811c9dc5)}${fnv1a(j, 0x01000193)}`);
    expect(accessFormat('0.00', reordered, {})).toBe(format);
    expect(formatWith(format.id, 2)).toBe(`2${regional.decimal}00`);
    expect(accessFormat('0.00', regional, { decimalPlaces: 0 }).id).not.toBe(format.id);
    expect(accessFormat('0.00', { ...regional, localeName: `${regional.localeName}-test` }).id).not.toBe(format.id);
  });

  it('keeps the Tableau id encoding when the format-id escape is shared', () => {
    expect(tableauFormatId('0.0%;"😀"')).toBe('tableau:0_2e.0_25._3b._22._1f600._22.');
  });

  it('returns input text and only falls back to plain text for admitted types', () => {
    const numeric = accessFormat('fIXED', regional);
    expect(numeric.format('2.50')).toBe('2.50');
    expect(numeric.format(new Date(Date.UTC(2026, 0, 5)))).toBe('2026-01-05');
    expect(numeric.format(NaN)).toBe('NaN');
    expect(numeric.format(Infinity)).toBe('Infinity');
    expect(() => numeric.format({ value: 1 })).toThrow(new TypeError('accessFormat: unsupported value type object'));
    expect(accessFormat('Short Date', regional).format(Infinity)).toBe('Infinity');
  });

  it('keeps literals, skips colors and only emits a requested exponent sign', () => {
    const format = accessFormat('[Blue]"x;y"00.0e-00', regional);
    expect(format.format(0.01234)).toBe(`x;y12${regional.decimal}3e-03`);
    expect(format.format(12.34)).toBe(`x;y12${regional.decimal}3e00`);
    expect(accessFormat('0\\;;(0)', regional).format(2)).toBe('2;');
  });

  it('rounds scientific notation from the binary value or the exact decimal digits', () => {
    const scientific = accessFormat('Scientific', regional);
    expect(scientific.format(2.675)).toBe(`2${regional.decimal}67E+00`);
    expect(scientific.format(ExactNumber.parse('2.675'))).toBe(`2${regional.decimal}68E+00`);
  });

  it('uses the signed section to detect rounded zero and then renders the zero section', () => {
    const format = accessFormat('0.00;(0.0);"zero"', regional);
    expect(format.format(-0.04)).toBe('zero');
    expect(format.format(0.04)).toBe(`0${regional.decimal}04`);
  });

  it.each([-1, 16, 1.5, NaN, Infinity])('refuses DecimalPlaces %j at construction', (decimalPlaces) => {
    expect(() => accessFormat('Fixed', regional, { decimalPlaces })).toThrow(RangeError);
  });

  it.each([['negativeNumber', 5], ['currencyNegative', 16], ['currencyPositive', 4]] as const)(
    'refuses an invalid %s at construction',
    (name, value) => {
      expect(() => accessFormat('Currency', { ...regional, [name]: value })).toThrow(RangeError);
    },
  );

  it.each(['yyyy', '@', '&', '<', '>', '!', '*', '_', '0;0;0;0', '0;0;0;"null";0'])('refuses pattern %j at construction', (pattern) => {
    expect(() => accessFormat(pattern, regional)).toThrow(RangeError);
  });

  it('refuses exponent sections without a mantissa placeholder at construction', () => {
    for (const pattern of ['E+00', '"x"E+00', '.E+00']) {
      expect(() => accessFormat(pattern, regional)).toThrow(new RangeError('accessFormat: unsupported pattern'));
    }
  });
});
