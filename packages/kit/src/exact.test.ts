import { describe, expect, it } from 'vitest';
import { ExactNumber } from './index.js';

describe('ExactNumber', () => {
  it.each([
    ['1.50', '1.50', 2],
    ['0.015', '0.015', 3],
    ['-0.00', '0.00', 2],
    ['1.5E3', '1500', 0],
    ['15e-3', '0.015', 3],
    ['1.500e+1', '15.00', 2],
    ['007', '7', 0],
    ['922337203685477.5807', '922337203685477.5807', 4],
    ['-922337203685477.5808', '-922337203685477.5808', 4],
    ['1e37', `1${'0'.repeat(37)}`, 0],
    [`1e-38`, `0.${'0'.repeat(37)}1`, 38],
    ['-0e999999999999999999999', '0', 0],
  ] as const)('parses %s as %s at scale %i', (text, decimal, scale) => {
    expect(ExactNumber.parse(text).toJSON()).toEqual({ decimal, scale });
  });

  it.each([
    '', ' 5', '5 ', '5\n', '+5', '.5', '5.', '1,5', 'NaN', 'Infinity', '٥', '５',
    '1e', '1e+', '1e-39', '0e-39', '1e38', '9'.repeat(39), '1e999999999999999999999',
  ])('refuses %j', (text) => {
    expect(() => ExactNumber.parse(text)).toThrow(RangeError);
  });

  it.each([
    { decimal: '01', scale: 0 },
    { decimal: '-0.00', scale: 2 },
    { decimal: '1e0', scale: 0 },
    { decimal: '1.50', scale: 1 },
  ])('refuses noncanonical JSON %j', (value) => {
    expect(() => ExactNumber.fromJSON(value)).toThrow(RangeError);
  });

  it('does not echo the input in an error', () => {
    expect(() => ExactNumber.parse('not a decimal')).toThrow(/^ExactNumber: invalid decimal$/);
  });

  it('refuses direct construction at runtime', () => {
    const Direct = ExactNumber as unknown as new (decimal: string, scale: number) => ExactNumber;
    expect(() => new Direct('1', 0)).toThrow(new TypeError('ExactNumber: use parse or fromJSON'));
  });

  it('compares without trailing fraction zeros', () => {
    expect(ExactNumber.parse('1.50').equals(ExactNumber.parse('1.5'))).toBe(true);
    expect(ExactNumber.parse('-0.00').equals(ExactNumber.parse('0'))).toBe(true);
    expect(ExactNumber.parse('-1.50').equals(ExactNumber.parse('1.5'))).toBe(false);
    expect(ExactNumber.parse('1000').equals(ExactNumber.parse('1'))).toBe(false);
  });

  it('reads back its JSON and cannot be changed', () => {
    const value = ExactNumber.parse('-1.50');
    const json = JSON.stringify(value);
    expect(json).toBe('{"decimal":"-1.50","scale":2}');
    const restored = ExactNumber.fromJSON(JSON.parse(json) as { decimal: string; scale: number });
    expect(restored).toEqual(value);
    expect(Reflect.set(restored, 'decimal', '-2.00')).toBe(false);
  });

  it('converts to a string, never to a number or default primitive', () => {
    const value = ExactNumber.parse('1.50');
    expect(value.toString()).toBe('1.50');
    expect(String(value)).toBe('1.50');
    expect(() => Number(value)).toThrow(new TypeError('ExactNumber: no arithmetic'));
    expect(() => value[Symbol.toPrimitive]('default')).toThrow(new TypeError('ExactNumber: no arithmetic'));
  });
});
