import { describe, expect, it, vi } from 'vitest';
import { selectionHandler } from '../../test-support/selection.js';
import { InputStore } from './inputs.js';
import { defineParameterAction, selectedValue } from './parameterActions.js';
import { selectOn } from './selection.js';

function store() {
  const st = new InputStore();
  const breakdown = st.define('breakdown', {
    id: '[Parameters].[Breakdown]',
    caption: 'Breakdown',
    type: 'string',
    domain: { kind: 'list', values: ['All', 'a', 'b'] },
    default: 'All',
  });
  const total = st.define('total', { id: '[Parameters].[Total]', caption: 'Total', type: 'integer', domain: { kind: 'any' }, default: 0 });
  const share = st.define('share', { id: '[Parameters].[Share]', caption: 'Share', type: 'real', domain: { kind: 'range', min: 0, max: 10 }, default: 0 });
  return { st, breakdown, total, share };
}

describe('parameter actions', () => {
  it('sets the parameter from the one value every selected mark has, and clears as the workbook says', () => {
    const { st, breakdown } = store();
    const listener = vi.fn();
    st.subscribe([breakdown.id], listener);
    const action = defineParameterAction({ id: 'a1', caption: 'Set', sources: { bars: 'kind' }, parameter: breakdown, combine: 'attr', clearing: { kind: 'assign', value: 'All' } });
    const select = selectionHandler(selectOn('bars', [0], [action], st));
    select([
      { kind: 'a', n: 1 },
      { kind: 'a', n: 2 },
    ]);
    expect(breakdown.get()).toBe('a');
    expect(listener).toHaveBeenCalledTimes(1);
    select([]);
    expect(breakdown.get()).toBe('All');
    expect(action.changes('bars', [])).toEqual([[breakdown.id, 'All']]);
  });

  it('keeps the value on clearing when the workbook says do nothing', () => {
    const { st, breakdown } = store();
    const action = defineParameterAction({ id: 'a1', caption: 'Set', sources: { bars: 'kind' }, parameter: breakdown, combine: 'attr', clearing: { kind: 'keep' } });
    const select = selectionHandler(selectOn('bars', [0], [action], st));
    select([{ kind: 'b' }]);
    select([]);
    expect(breakdown.get()).toBe('b');
    expect(action.changes('bars', [])).toEqual([]);
  });

  it('refuses what is not established, and leaves the parameter as it was', () => {
    const { st, breakdown } = store();
    const action = defineParameterAction({ id: 'a1', caption: 'Set', sources: { bars: 'kind' }, parameter: breakdown, combine: 'attr', clearing: { kind: 'keep' } });
    const select = selectionHandler(selectOn('bars', [0], [action], st));
    expect(select([{ kind: 'a' }, { kind: 'b' }])).toMatch(/2 distinct values/);
    expect(select([{ kind: null }])).toMatch(/is null/);
    expect(select([{ other: 'a' }])).toMatch(/has no field kind/);
    expect(select([{ kind: 'c' }])).toMatch(/not in the list|Breakdown/);
    expect(breakdown.get()).toBe('All');
  });

  it('combines numbers exactly when they are integers, skipping nulls', () => {
    const { total, share } = store();
    const marks = [{ n: 3 }, { n: null }, { n: 4 }];
    expect(selectedValue({ parameter: total, field: 'n', combine: 'sum' }, marks)).toBe(7);
    expect(selectedValue({ parameter: total, field: 'n', combine: 'min' }, marks)).toBe(3);
    expect(selectedValue({ parameter: total, field: 'n', combine: 'max' }, marks)).toBe(4);
    expect(selectedValue({ parameter: total, field: 'n', combine: 'count' }, marks)).toBe(2);
    expect(selectedValue({ parameter: total, field: 'n', combine: 'sum' }, [{ n: Number.MAX_SAFE_INTEGER }, { n: 2 }])).toBe(BigInt(Number.MAX_SAFE_INTEGER) + 2n);
    expect(() => selectedValue({ parameter: total, field: 'n', combine: 'sum' }, [{ n: null }])).toThrow(/no value of n to combine/);
    expect(() => selectedValue({ parameter: total, field: 'n', combine: 'sum' }, [{ n: 'x' }])).toThrow(/is not planned/);
    expect(selectedValue({ parameter: share, field: 'n', combine: 'sum' }, [{ n: 1.5 }, { n: 2.25 }])).toBe(3.75);
  });

  it('checks the combined value against the domain', () => {
    const { st, share } = store();
    const action = defineParameterAction({ id: 'a2', caption: 'Set', sources: { bars: 'n' }, parameter: share, combine: 'sum', clearing: { kind: 'keep' } });
    const select = selectionHandler(selectOn('bars', [0], [action], st));
    expect(select([{ n: 6 }, { n: 6 }])).toMatch(/above 10/);
    expect(share.get()).toBe(0);
  });
});
