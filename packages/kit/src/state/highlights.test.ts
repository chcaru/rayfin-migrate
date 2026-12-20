import { describe, expect, it, vi } from 'vitest';
import { selectionHandler } from '../../test-support/selection.js';
import { highlightRows } from '../grammar/Chart.js';
import { HighlightStore, defineHighlightAction } from './highlights.js';
import { InputStore } from './inputs.js';
import { defineFilterAction, refusedAction, selectOn } from './selection.js';

const spec = {
  id: 'brush',
  caption: 'Highlight Region',
  sources: { bars: { 1: ['region'], 2: ['place'] }, dots: { 0: ['region'] } },
  targets: { target: ['zone'] },
} as const;

function highlight() {
  const store = new HighlightStore();
  return { store, action: defineHighlightAction(spec, store) };
}

describe('highlight actions', () => {
  it('projects a mark through the second pane', () => {
    const { store, action } = highlight();
    const changes = action.highlights?.('bars', [{ pane: 2, values: { place: 'East' } }]);
    expect(changes).toEqual([{ action: 'brush', source: 'bars', tuples: [['East']] }]);
    store.apply(changes ?? []);
    expect(store.selection('target')).toEqual([{ zone: 'East' }]);
  });

  it('highlights every matching row when a chart is its own target', () => {
    const store = new HighlightStore();
    const action = defineHighlightAction({
      id: 'keep-lit', caption: 'Keep marks lit', sources: { a: { 0: ['constant'] } }, targets: { a: ['constant'] },
    }, store);
    const east = { constant: 'yes', region: 'East' };
    const rows = [east, { constant: 'yes', region: 'West' }];
    store.apply(action.highlights?.('a', [{ pane: 0, values: east }]) ?? []);
    const selection = store.selection('a');
    expect(selection).toEqual([{ constant: 'yes' }]);
    expect(highlightRows(rows, selection)).toEqual([0, 1]);
  });

  it('replaces its earlier highlight when another source selects', () => {
    const { store, action } = highlight();
    const other = defineHighlightAction({ ...spec, id: 'other-brush', targets: { other: ['zone'] } }, store);
    store.apply(action.highlights?.('bars', [{ pane: 1, values: { region: 'East' } }]) ?? []);
    store.apply(other.highlights?.('bars', [{ pane: 1, values: { region: 'South' } }]) ?? []);
    expect(store.selection('target')).toEqual([{ zone: 'East' }]);
    store.apply(action.highlights?.('dots', [{ pane: 0, values: { region: 'West' } }]) ?? []);
    expect(store.selection('target')).toEqual([{ zone: 'West' }]);
    expect(store.selection('other')).toEqual([{ zone: 'South' }]);
  });

  it('adds marks within one source without duplicating a tuple', () => {
    const { store, action } = highlight();
    const east = { pane: 0, values: { region: 'East', city: 'New York' } };
    store.apply(action.highlights?.('dots', [east]) ?? []);
    expect(store.selection('target')).toEqual([{ zone: 'East' }]);
    store.apply(action.highlights?.('dots', [
      east,
      { pane: 0, values: { region: 'West' } },
      { pane: 0, values: { region: 'East', city: 'Boston' } },
    ]) ?? []);
    expect(store.selection('target')).toEqual([{ zone: 'East' }, { zone: 'West' }]);
  });

  it('empties the slot when the source selects no marks', () => {
    const { store, action } = highlight();
    store.apply(action.highlights?.('bars', [{ pane: 1, values: { region: 'East' } }]) ?? []);
    expect(store.selection('target')).toBeDefined();
    store.apply(action.highlights?.('bars', []) ?? []);
    expect(store.selection('target')).toBeUndefined();
  });

  it('warns without throwing for a mark from an absent pane', () => {
    const store = new HighlightStore();
    const action = defineHighlightAction({ ...spec, sources: { bars: { 1: ['region'], 2: { absent: ['Region'] } } } }, store);
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    try {
      store.apply(action.highlights?.('bars', [{ pane: 2, values: {} }]) ?? []);
      expect(store.selection('target')).toBeUndefined();
      expect(warn).toHaveBeenCalledWith(expect.stringMatching(/Highlight Region: .* does not carry Region/));
    } finally {
      warn.mockRestore();
    }
  });

  it('leaves filter writes unchanged and applies no highlight on a refusal', () => {
    const filter = () => {
      const inputs = new InputStore();
      const target = inputs.defineFilter('byRegion', {
        id: 'action:byRegion', caption: 'Region', shape: 'members', valueTypes: ['string'], source: { kind: 'action' }, default: { kind: 'all' },
      });
      const action = defineFilterAction({ ...spec, targets: [{ filter: target, clearing: 'showAll' }] });
      return { inputs, target, action };
    };
    const alone = filter();
    const together = filter();
    const { store, action } = highlight();
    const east = [{ region: 'East' }];
    expect(selectionHandler(selectOn('bars', [1], [alone.action], alone.inputs))(east)).toBeUndefined();
    expect(selectionHandler(selectOn('bars', [1], [together.action, action], together.inputs, store))(east)).toBeUndefined();
    expect(together.target.get()).toEqual(alone.target.get());
    expect(store.selection('target')).toEqual([{ zone: 'East' }]);
    store.reset();
    const refusal = refusedAction({ id: 'refused', caption: 'Refused', reason: 'not wired' });
    expect(selectionHandler(selectOn('bars', [1], [together.action, action, refusal], together.inputs, store))([{ region: 'West' }])).toBe('Refused: not wired');
    expect(together.target.get()).toEqual(alone.target.get());
    expect(store.selection('target')).toBeUndefined();
  });

  it('resets every slot without discarding its registrations', () => {
    const { store, action } = highlight();
    const other = defineHighlightAction({ ...spec, id: 'other-brush' }, store);
    const bars = action.highlights?.('bars', [{ pane: 1, values: { region: 'East' } }]) ?? [];
    store.apply(bars);
    store.apply(other.highlights?.('dots', [{ pane: 0, values: { region: 'West' } }]) ?? []);
    expect(store.selection('target')).toEqual([{ zone: 'East' }, { zone: 'West' }]);
    store.reset();
    expect(store.selection('target')).toBeUndefined();
    store.apply(bars);
    expect(store.selection('target')).toEqual([{ zone: 'East' }]);
  });

  it('keeps the same selection reference while the slots do not change', () => {
    const { store, action } = highlight();
    store.apply(action.highlights?.('bars', [{ pane: 1, values: { region: 'East' } }]) ?? []);
    const first = store.selection('target');
    expect(first).toEqual([{ zone: 'East' }]);
    expect(store.selection('target')).toBe(first);
  });
});
