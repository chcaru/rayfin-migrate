import { describe, expect, it, vi } from 'vitest';
import type { FilterPredicate, Literal } from '../dax/contract.js';
import { MAX_FILTER_VALUES } from '../dax/filter.js';
import { dax, keepsAll, optional } from '../dax/fragment.js';
import { defineQuery } from '../query.js';
import { InputStore, InputValueError } from './inputs.js';

const s = (value: string): Literal => ({ kind: 'string', value });
const i = (value: number): Literal => ({ kind: 'integer', value });

function store() {
  const st = new InputStore();
  const area = st.defineFilter('area', {
    id: 'control:area',
    caption: 'Area',
    shape: 'members',
    valueTypes: ['string'],
    source: { kind: 'control', group: 'g1' },
    default: { kind: 'all' },
  });
  const units = st.defineFilter('units', {
    id: 'control:units',
    caption: 'Units',
    shape: 'range',
    valueTypes: ['integer'],
    source: { kind: 'control' },
    default: { kind: 'range', min: i(1) },
  });
  const marks = st.defineFilter('marks', {
    id: 'action:sheet',
    caption: 'Area, Units',
    shape: 'tuples',
    valueTypes: ['string', 'integer'],
    source: { kind: 'action' },
    default: { kind: 'all' },
  });
  return { st, area, units, marks };
}

describe('filters in the inputs store', () => {
  it('holds a state as set, and changes only when the normalised state differs', () => {
    const { st, area, units } = store();
    const onArea = vi.fn();
    const onUnits = vi.fn();
    area.subscribe(onArea);
    units.subscribe(onUnits);
    area.set({ kind: 'in', values: [s('b'), s('a')] });
    expect(area.get()).toEqual({ kind: 'in', values: [s('b'), s('a')] });
    expect(onArea).toHaveBeenCalledTimes(1);
    area.set({ kind: 'in', values: [s('a'), s('b'), s('a')] });
    expect(onArea).toHaveBeenCalledTimes(1);
    area.set({ kind: 'notIn', values: [] });
    area.set({ kind: 'all' });
    expect(onArea).toHaveBeenCalledTimes(2);
    expect(onUnits).not.toHaveBeenCalled();
    // `notIn []` is `all` normalised: neither setting `all` nor a reset changes it.
    expect(area.get()).toEqual({ kind: 'notIn', values: [] });
    area.set({ kind: 'in', values: [s('c')] });
    st.reset();
    expect(area.get()).toEqual({ kind: 'all' });
    expect(onArea).toHaveBeenCalledTimes(4);
  });

  it('refuses a state not of its shape or types, and keeps the one it had', () => {
    const { area, units, marks } = store();
    expect(() => area.set({ kind: 'range', min: s('a') })).toThrow(InputValueError);
    expect(() => area.set({ kind: 'in', values: [i(1)] })).toThrow(InputValueError);
    expect(() => units.set({ kind: 'range', min: i(3), max: i(2) })).toThrow(InputValueError);
    expect(() => units.set({ kind: 'notIn', values: [i(1)] })).toThrow(InputValueError);
    expect(() => marks.set({ kind: 'tuples', rows: [[s('a')]] })).toThrow(InputValueError);
    expect(() => (area.set as (v: unknown) => void)('a')).toThrow(InputValueError);
    expect(area.get()).toEqual({ kind: 'all' });
    expect(units.get()).toEqual({ kind: 'range', min: i(1) });
  });
});

describe('a module that reads filters', () => {
  function module() {
    const { area, units } = store();
    const q = defineQuery({
      name: 'q',
      inputs: { area, units },
      query: ({ area, units }) => {
        expect(['all', 'empty', 'in', 'notIn', 'range']).toContain(area.kind);
        return dax`EVALUATE T${optional(!keepsAll(area), () => dax`, ${dax.members("'T'[c]", area)}`)}${optional(!keepsAll(units), () => dax`, ${dax.range("'T'[n]", units)}`)}`;
      },
      fields: {},
    });
    return { area, units, q };
  }

  it('gets each filter normalised, so one selection is one text in every order', () => {
    const { area, q } = module();
    expect(q.text).toBe(`EVALUATE T, FILTER(ALL('T'[n]), NOT ISBLANK('T'[n]) && 'T'[n] >= 1)`);
    area.set({ kind: 'in', values: [s('b'), s('a'), s('b')] });
    const one = q.bind();
    expect(one).toBe(`EVALUATE T, TREATAS({"a", "b"}, 'T'[c]), FILTER(ALL('T'[n]), NOT ISBLANK('T'[n]) && 'T'[n] >= 1)`);
    const state: Record<string, FilterPredicate> = { 'control:area': { kind: 'in', values: [s('a'), s('b')] }, 'control:units': { kind: 'all' } };
    expect(q.render?.(state)).toMatchObject({ kind: 'query', text: `EVALUATE T, TREATAS({"a", "b"}, 'T'[c])` });
  });

  it('is unserved past the size bound before its query runs, naming the first input too large', () => {
    const { q } = module();
    const many = Array.from({ length: MAX_FILTER_VALUES + 1 }, (_v, n) => s(`m${n}`));
    expect(q.render?.({ 'control:area': { kind: 'in', values: many }, 'control:units': { kind: 'all' } })).toEqual({
      kind: 'unserved',
      check: 'module:control:area size',
      constructs: ['filterSize'],
    });
    expect(q.render?.({ 'control:area': { kind: 'in', values: many.slice(1) }, 'control:units': { kind: 'all' } })).toMatchObject({ kind: 'query' });
    expect(() => q.render?.({ 'control:area': s('a'), 'control:units': { kind: 'all' } })).toThrow();
  });
});
