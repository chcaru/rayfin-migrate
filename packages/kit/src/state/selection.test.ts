import { act, createElement, useLayoutEffect } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { selectionHandler } from '../../test-support/selection.js';
import type { Literal } from '../dax/contract.js';
import type { SelectedMark, Selection } from '../grammar/Chart.js';
import { defineQuery } from '../query.js';
import { defineHighlightAction, HighlightStore, highlights } from './highlights.js';
import { inputs, InputStore, InputValueError } from './inputs.js';
import { defineParameterAction, type ParameterClearing } from './parameterActions.js';
import { enableStateProbe, type RfmStateProbe } from './probe.js';
import { defineFilterAction, memberLiteral, refusedAction, SelectionScope, selectOn, selectOnce, useSelectOn, type ActionClearing, type FilterActionTarget, type SelectionAction, type SelectionSource } from './selection.js';

const s = (value: string): Literal => ({ kind: 'string', value });
const i = (value: number): Literal => ({ kind: 'integer', value });

function store() {
  const st = new InputStore();
  const zone = st.defineFilter('zone', {
    id: 'action:zone',
    caption: 'Zone',
    shape: 'members',
    valueTypes: ['string'],
    source: { kind: 'action' },
    default: { kind: 'all' },
  });
  const pairs = st.defineFilter('pairs', {
    id: 'action:pairs',
    caption: 'Zone, Count',
    shape: 'tuples',
    valueTypes: ['string', 'integer'],
    source: { kind: 'action' },
    default: { kind: 'all' },
  });
  const unserved = st.defineFilter('unserved', {
    id: 'action:unserved:t/a',
    caption: 'Zone',
    shape: 'members',
    valueTypes: ['string'],
    source: { kind: 'action' },
    default: { kind: 'all' },
  });
  const breakdown = st.define('breakdown', {
    id: '[Parameters].[Breakdown]',
    caption: 'Breakdown',
    type: 'string',
    domain: { kind: 'list', values: ['All', 'a', 'b'] },
    default: 'All',
  });
  return { st, zone, pairs, unserved, breakdown };
}

describe('filter actions', () => {
  it('sets every target from the marks, through the pane that drew each, in one change', () => {
    const { st, pairs, unserved } = store();
    const action = defineFilterAction({
      id: 'a1',
      caption: 'By zone',
      sources: { bars: { 1: ['z', 'n'], 2: ['zone', 'count'] } },
      targets: [
        { filter: pairs, clearing: 'excludeAll' },
        { filter: unserved, clearing: 'showAll', unserved: true },
      ],
    });
    const listener = vi.fn();
    st.subscribe([pairs.id, unserved.id], listener);
    const onSelect = selectionHandler(selectOn('bars', [1, 2], [action], st));
    const selection = [
      { z: 'b', n: 2 },
      { zone: 'a', count: null },
    ];
    expect(
      onSelect(selection, [
        { layer: 0, values: selection[0] ?? {} },
        { layer: 1, values: selection[1] ?? {} },
      ]),
    ).toBeUndefined();
    expect(listener).toHaveBeenCalledTimes(1);
    expect(pairs.get()).toEqual({ kind: 'tuples', rows: [[s('b'), i(2)], [s('a'), { kind: 'null' }]] });
    expect(unserved.get()).toEqual({ kind: 'empty' });
    expect(onSelect([], [])).toBeUndefined();
    expect(pairs.get()).toEqual({ kind: 'empty' });
    expect(unserved.get()).toEqual({ kind: 'all' });
  });

  it('sets the target filter of the clicked source only, and returns the other sources\' filters to their clearing state', () => {
    const { st, zone, pairs } = store();
    const action = defineFilterAction({
      id: 'a1s',
      caption: 'By source',
      sources: { bars: { 0: ['zone'] }, table: { 0: ['zone', 'count'] } },
      targets: [
        { filter: zone, clearing: 'showAll', sources: ['bars'] },
        { filter: pairs, clearing: 'showAll', sources: ['table'] },
      ],
    });
    const onBars = selectionHandler(selectOn('bars', [0], [action], st));
    const onTable = selectionHandler(selectOn('table', [0], [action], st));
    expect(onBars([{ zone: 'a' }])).toBeUndefined();
    expect(zone.get()).toEqual({ kind: 'in', values: [s('a')] });
    expect(pairs.get()).toEqual({ kind: 'all' });
    expect(onTable([{ zone: 'b', count: 3 }])).toBeUndefined();
    expect(zone.get()).toEqual({ kind: 'all' });
    expect(pairs.get()).toEqual({ kind: 'tuples', rows: [[s('b'), i(3)]] });
    expect(onTable([])).toBeUndefined();
    expect(pairs.get()).toEqual({ kind: 'all' });
  });

  it('keeps the filter on clearing when the workbook says so, and reads one pane for every layer', () => {
    const { st, zone } = store();
    const action = defineFilterAction({ id: 'a2', caption: 'Keep', sources: { bars: { 0: ['zone'] } }, targets: [{ filter: zone, clearing: 'keepFiltered' }] });
    const onSelect = selectionHandler(selectOn('bars', [0, 0], [action], st));
    expect(onSelect([{ zone: 'c' }])).toBeUndefined();
    expect(zone.get()).toEqual({ kind: 'in', values: [s('c')] });
    expect(onSelect([])).toBeUndefined();
    expect(zone.get()).toEqual({ kind: 'in', values: [s('c')] });
  });

  it('refuses a mark from a pane that does not carry the fields, by name, and changes nothing', () => {
    const { st, zone } = store();
    const action = defineFilterAction({
      id: 'a3',
      caption: 'By zone',
      sources: { bars: { 1: ['zone'], 2: { absent: ['Zone'] } } },
      targets: [{ filter: zone, clearing: 'showAll' }],
    });
    const onSelect = selectionHandler(selectOn('bars', [1, 2], [action], st));
    expect(onSelect([{ zone: 'a' }], [{ layer: 1, values: { zone: 'a' } }])).toMatch(/^selectionFieldAbsent: By zone: .* does not carry Zone/);
    expect(zone.get()).toEqual({ kind: 'all' });
    expect(onSelect([{ zone: 'a' }])).toMatch(/which pane drew the selected mark is not known/);
    expect(onSelect([{ zone: 'a' }], [{ layer: 5, values: { zone: 'a' } }])).toMatch(/not known/);
    expect(onSelect([{ other: 'a' }], [{ layer: 0, values: { other: 'a' } }])).toMatch(/has no field zone/);
    expect(zone.get()).toEqual({ kind: 'all' });
  });

  it('changes nothing on a selection only from a pane with no dimension, and says so on the console alone', () => {
    const { st, zone } = store();
    const action = defineFilterAction({
      id: 'a3h',
      caption: 'By zone',
      sources: { donut: { 1: ['zone'], 2: { absent: ['Zone'], noDimension: true } } },
      targets: [{ filter: zone, clearing: 'excludeAll' }],
    });
    const onSelect = selectionHandler(selectOn('donut', [1, 2], [action], st));
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    try {
      expect(onSelect([{ v: 0 }], [{ layer: 1, values: { v: 0 } }])).toBeUndefined();
      expect(zone.get()).toEqual({ kind: 'all' });
      expect(warn).toHaveBeenCalledWith(expect.stringMatching(/^selectionFieldAbsent: By zone: .* no dimension/));
      expect(onSelect([{ v: 0 }], [{ layer: null, values: { v: 0 } }])).toMatch(/which pane drew the selected mark is not known/);
      expect(zone.get()).toEqual({ kind: 'all' });
      // With a mark of another pane, the selection is refused by name as before.
      expect(onSelect([{ zone: 'a' }, { v: 0 }], [{ layer: 0, values: { zone: 'a' } }, { layer: 1, values: { v: 0 } }])).toMatch(/^selectionFieldAbsent: By zone: .* does not carry Zone/);
      expect(zone.get()).toEqual({ kind: 'all' });
    } finally {
      warn.mockRestore();
    }
  });

  it('leaves a filter alone on a mark whose pane is not known when no pane has a dimension', () => {
    const { st, zone, unserved, breakdown } = store();
    const hole = { absent: ['Zone'], noDimension: true } as const;
    const action = defineFilterAction({
      id: 'a3k', caption: 'By zone', sources: { card: { 1: hole, 2: hole }, mixed: { 1: hole, 2: ['zone'] } }, targets: [{ filter: zone, clearing: 'excludeAll' }],
    });
    const unread = defineFilterAction({ id: 'a3u', caption: 'Unread', sources: { card: {} }, targets: [{ filter: unserved, clearing: 'showAll', unserved: true }] });
    const parameter = defineParameterAction({
      id: 'a3p', caption: 'Set breakdown', sources: { card: 'v', mixed: 'v' }, parameter: breakdown, combine: 'attr', clearing: { kind: 'keep' },
    });
    const card = selectionHandler(selectOn('card', [1, 2], [action, unread, parameter], st));
    const mixed = selectionHandler(selectOn('mixed', [1, 2, 3], [action, parameter], st));
    const on = (layer: number | null): SelectedMark[] => [{ layer, values: { v: 'a' } }];
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    try {
      // Enter names no layer on a chart whose layers draw the same rows.
      expect(mixed([{ v: 'a' }], on(null))).toMatch(/which pane drew the selected mark is not known/);
      expect(mixed([{ v: 'a' }], on(2))).toMatch(/from pane 3, which the action does not read/);
      expect(breakdown.get()).toBe('All');
      expect(card([{ v: 'a' }], on(null))).toBeUndefined();
      expect(zone.get()).toEqual({ kind: 'all' });
      expect(breakdown.get()).toBe('a');
      // An action that reads no pane is not one whose panes have no dimension: its unserved target is still set to empty.
      expect(unserved.get()).toEqual({ kind: 'empty' });
    } finally {
      warn.mockRestore();
    }
  });

  it('joins a source\'s filter and parameter actions into one change, and a refusal of any into none', () => {
    const { st, zone, breakdown } = store();
    const filter = defineFilterAction({ id: 'a4', caption: 'By zone', sources: { bars: { 0: ['zone'] } }, targets: [{ filter: zone, clearing: 'showAll' }] });
    const parameter = defineParameterAction({ id: 'a5', caption: 'Set breakdown', sources: { bars: 'zone' }, parameter: breakdown, combine: 'attr', clearing: { kind: 'assign', value: 'All' } });
    const listener = vi.fn();
    st.subscribe([zone.id, breakdown.id], listener);
    const onSelect = selectionHandler(selectOn('bars', [0], [filter, parameter], st));
    expect(onSelect([{ zone: 'a' }])).toBeUndefined();
    expect(listener).toHaveBeenCalledTimes(1);
    expect(zone.get()).toEqual({ kind: 'in', values: [s('a')] });
    expect(breakdown.get()).toBe('a');
    expect(onSelect([{ zone: 'a' }, { zone: 'b' }])).toMatch(/2 distinct values/);
    expect(zone.get()).toEqual({ kind: 'in', values: [s('a')] });
    expect(onSelect([{ zone: 'c' }])).toMatch(/Breakdown/);
    expect(zone.get()).toEqual({ kind: 'in', values: [s('a')] });
    expect(onSelect([])).toBeUndefined();
    expect(zone.get()).toEqual({ kind: 'all' });
    expect(breakdown.get()).toBe('All');
    const refused = refusedAction({ id: 'a6', caption: 'Highlight', reason: 'actionClearing: the workbook does not say what clearing does' });
    const both = selectionHandler(selectOn('bars', [0], [filter, refused], st));
    expect(both([{ zone: 'b' }])).toBe('Highlight: actionClearing: the workbook does not say what clearing does');
    expect(zone.get()).toEqual({ kind: 'all' });
    expect(both([])).toBeUndefined();
  });

  it('lets the clicked mark go when an action filters it away: the filter opens again and the parameter stays', () => {
    const { st, zone, breakdown } = store();
    const own = defineFilterAction({ id: 'a7', caption: 'By zone', sources: { bars: { 0: ['zone'] } }, targets: [{ filter: zone, clearing: 'showAll' }] });
    const parameter = defineParameterAction({ id: 'a8', caption: 'Set breakdown', sources: { bars: 'zone' }, parameter: breakdown, combine: 'attr', clearing: { kind: 'keep' } });
    const filtered = vi.fn();
    st.subscribe([zone.id], filtered);
    const onSelect = selectionHandler(selectOnce('bars', [0], [own, parameter], st));
    expect(onSelect([{ zone: 'a' }])).toBeUndefined();
    expect(breakdown.get()).toBe('a');
    expect(zone.get()).toEqual({ kind: 'all' });
    expect(filtered).not.toHaveBeenCalled();
  });

  it('answers such a click in the stores of the app when the registration names none', () => {
    const own = inputs.defineFilter('own-default', {
      id: 'action:own-default', caption: 'Own', shape: 'members', valueTypes: ['string'], source: { kind: 'action' }, default: { kind: 'all' },
    });
    const other = inputs.defineFilter('kept-default', {
      id: 'action:kept-default', caption: 'Kept', shape: 'members', valueTypes: ['string'], source: { kind: 'action' }, default: { kind: 'all' },
    });
    const action = defineFilterAction({ id: 'self-default', caption: 'Self', sources: { bars: { 0: ['zone'] } }, targets: [{ filter: own, clearing: 'showAll' }, { filter: other, clearing: 'keepFiltered' }] });
    expect(selectionHandler(selectOnce('bars', [0], [action]))([{ zone: 'a' }])).toBeUndefined();
    expect(own.get()).toEqual({ kind: 'all' });
    expect(other.get()).toEqual({ kind: 'in', values: [s('a')] });
  });

  it('reads a boolean carried as text', () => {
    expect(memberLiteral('boolean', 'true')).toEqual({ kind: 'boolean', value: true });
    expect(memberLiteral('boolean', 'True')).toEqual({ kind: 'boolean', value: true });
    expect(memberLiteral('boolean', 'False')).toEqual({ kind: 'boolean', value: false });
    expect(() => memberLiteral('boolean', 'yes')).toThrow(InputValueError);
    // The text a query's text field carries for a boolean, whatever case that is.
    const flags = defineQuery({ name: 'flags', text: 'EVALUATE Flags', fields: { flag: { column: 'Flags[Flag]', type: 'string' } } });
    const rows = flags.decode({ columns: [{ name: 'Flags[Flag]' }], rows: [[true], [false]] });
    expect(rows.map((r) => memberLiteral('boolean', r.flag))).toEqual([{ kind: 'boolean', value: true }, { kind: 'boolean', value: false }]);
  });
});

describe('selection across a dashboard', () => {
  const roots: Root[] = [];
  beforeEach(() => vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true));
  afterEach(() => {
    act(() => roots.splice(0).forEach((root) => root.unmount()));
    vi.unstubAllGlobals();
  });

  const east = [{ zone: 'East' }];
  const west = [{ zone: 'West' }];
  const all = { kind: 'all' };
  const empty = { kind: 'empty' };
  const only = (value: string) => ({ kind: 'in', values: [s(value)] });
  const noDimension = { absent: ['Zone'], noDimension: true } as const;

  function target(st: InputStore, id: string, worksheet: string, fields: string[] = ['field:zone'], clearing: ActionClearing = 'showAll'): FilterActionTarget {
    const filter = st.defineFilter(id, {
      id: `action:${id}`, caption: id, shape: 'members', valueTypes: ['string'], source: { kind: 'action' }, default: { kind: 'all' },
    });
    return { filter, target: `ws:${worksheet}`, fields, clearing, ...(fields.length === 0 ? { unserved: true } : {}) };
  }

  function action(id: string, sources: string[], targets: FilterActionTarget[]) {
    return defineFilterAction({ id, caption: id, sources: Object.fromEntries(sources.map((source) => [source, { 0: ['zone'] }])), targets });
  }

  function light(h: HighlightStore, sources: string[]) {
    return defineHighlightAction({
      id: `light-${sources.join('-')}`, caption: 'Highlight',
      sources: Object.fromEntries(sources.map((source) => [source, { 0: ['zone'] }])),
      targets: { illuminated: ['zone'] },
    }, h);
  }

  function dashboard(
    st: InputStore,
    h: HighlightStore,
    actions: Record<string, SelectionAction[]>,
    sheets = Object.keys(actions),
    layerPanes: Record<string, number[]> = {},
    coSources?: readonly (readonly string[])[],
    once: readonly string[] = [],
    shown?: Readonly<Record<string, () => boolean>>,
  ) {
    const read = new Map<string, ReturnType<typeof useSelectOn>>();
    function Sheet({ source }: { source: SelectionSource }) {
      const { selected, onSelect } = useSelectOn(source);
      useLayoutEffect(() => { read.set(source.chart, { selected, onSelect }); }, [source, selected, onSelect]);
      return null;
    }
    const sources = Object.entries(actions).map(([chart, as]) => (once.includes(chart) ? selectOnce : selectOn)(chart, layerPanes[chart] ?? [0], as, st, h));
    const root = createRoot(document.createElement('div'));
    roots.push(root);
    function render(sheets: readonly string[], coSources?: readonly (readonly string[])[]) {
      act(() => root.render(createElement(SelectionScope, { sheets, shown, ...(coSources === undefined ? {} : { coSources }) },
        sources.map((source) => createElement(Sheet, { source, key: source.chart })),
      )));
    }
    render(sheets, coSources);
    const sheet = (chart: string) => {
      const result = read.get(chart);
      if (result === undefined) throw new Error(`sheet ${chart} was not mounted`);
      return result;
    };
    return {
      select(chart: string, selection: Selection, marks?: SelectedMark[]) {
        let answer: string | undefined;
        act(() => { answer = sheet(chart).onSelect(selection, marks); });
        return answer;
      },
      selection: (chart: string) => sheet(chart).selected,
      handler: (chart: string) => sheet(chart).onSelect,
      render,
    };
  }

  function setsBreakdown(chart: string, parameter: ReturnType<typeof store>['breakdown'], clearing: ParameterClearing<'string'> = { kind: 'keep' }) {
    return defineParameterAction({ id: `set-${chart}`, caption: 'Set', sources: { [chart]: 'zone' }, parameter, combine: 'attr', clearing });
  }

  it('holds no selection on a sheet whose only action filters the mark away', () => {
    const st = new InputStore();
    const own = target(st, 'own', 'c');
    const app = dashboard(st, new HighlightStore(), { c: [action('self', ['c'], [own])] }, ['c'], {}, undefined, ['c']);
    const filtered = vi.fn();
    st.subscribe([own.filter.id], filtered);
    expect(app.select('c', east)).toBeUndefined();
    expect(app.selection('c')).toEqual([]);
    expect(own.filter.get()).toEqual(all);
    expect(filtered).not.toHaveBeenCalled();
  });

  it('leaves each action of such a click in the state its own clearing says', () => {
    const { st, breakdown } = store();
    const h = new HighlightStore();
    const own = target(st, 'own', 'c');
    const second = target(st, 'second', 't');
    const kept = target(st, 'kept', 'u', ['field:zone'], 'keepFiltered');
    const none = target(st, 'none', 'v', ['field:zone'], 'excludeAll');
    const app = dashboard(st, h, {
      c: [action('self', ['c'], [own, second]), action('real', ['c'], [kept, none]), setsBreakdown('c', breakdown, { kind: 'assign', value: 'All' }), light(h, ['c'])],
    }, ['c'], {}, undefined, ['c']);
    st.set(breakdown.id, 'b');
    expect(app.select('c', [{ zone: 'a' }])).toBeUndefined();
    expect(own.filter.get()).toEqual(all);
    expect(second.filter.get()).toEqual(all);
    expect(kept.filter.get()).toEqual(only('a'));
    expect(none.filter.get()).toEqual(empty);
    expect(breakdown.get()).toBe('All');
    expect(h.selection('illuminated')).toBeUndefined();
  });

  it('changes nothing on such a click when an action beside it refuses', () => {
    const { st, breakdown } = store();
    const h = new HighlightStore();
    const own = target(st, 'own', 'c');
    const refused = refusedAction({ id: 'no', caption: 'Highlight', reason: 'actionClearing: not said' });
    const app = dashboard(st, h, {
      c: [action('self', ['c'], [own]), setsBreakdown('c', breakdown, { kind: 'assign', value: 'All' }), refused],
      x: [setsBreakdown('x', breakdown), light(h, ['x'])],
    }, ['c', 'x'], {}, undefined, ['c']);
    app.select('x', [{ zone: 'b' }]);
    expect(app.select('c', [{ zone: 'a' }])).toBe('Highlight: actionClearing: not said');
    app.render(['c', 'x']);
    expect(own.filter.get()).toEqual(all);
    expect(breakdown.get()).toBe('b');
    expect(app.selection('x')).toEqual([{ zone: 'b' }]);
    expect(h.selection('illuminated')).toEqual([{ zone: 'b' }]);
  });

  it('lets go of an older selection that set the same parameter on such a click, and leaves the other sheets their marks', () => {
    const { st, breakdown } = store();
    const t = target(st, 'other', 'y');
    const app = dashboard(st, new HighlightStore(), {
      c: [action('self', ['c'], [target(st, 'own', 'c')]), setsBreakdown('c', breakdown)],
      x: [setsBreakdown('x', breakdown)],
      y: [action('other', ['y'], [t])],
    }, ['c', 'x', 'y'], {}, undefined, ['c']);
    app.select('x', [{ zone: 'b' }]);
    app.select('y', east);
    expect(app.selection('x')).toEqual([{ zone: 'b' }]);
    expect(app.select('c', [{ zone: 'a' }])).toBeUndefined();
    expect(breakdown.get()).toBe('a');
    expect(app.selection('c')).toEqual([]);
    expect(app.selection('x')).toEqual([]);
    expect(app.selection('y')).toEqual(east);
    expect(t.filter.get()).toEqual(only('East'));
  });

  it('lets go of the mark of another source of the action that such a click clears', () => {
    const st = new InputStore();
    const own = target(st, 'own', 'c');
    const self = action('self', ['c', 'x'], [own]);
    const app = dashboard(st, new HighlightStore(), { c: [self], x: [self] }, ['c', 'x'], {}, undefined, ['c']);
    app.select('x', east);
    expect(own.filter.get()).toEqual(only('East'));
    expect(app.selection('x')).toEqual(east);
    expect(app.select('c', [{ zone: 'a' }])).toBeUndefined();
    expect(own.filter.get()).toEqual(all);
    expect(app.selection('x')).toEqual([]);
  });

  it('sets the parameter and holds no selection when the click hides its own chart, there and back', () => {
    const { st, breakdown } = store();
    const app = dashboard(st, new HighlightStore(), { c: [setsBreakdown('c', breakdown)], x: [setsBreakdown('x', breakdown)] }, ['c', 'x'], {}, undefined, [],
      { c: () => breakdown.get() !== 'a', x: () => breakdown.get() === 'a' });
    expect(app.select('c', [{ zone: 'a' }])).toBeUndefined();
    expect(breakdown.get()).toBe('a');
    expect(app.selection('c')).toEqual([]);
    expect(app.select('x', [{ zone: 'All' }])).toBeUndefined();
    expect(breakdown.get()).toBe('All');
    expect([app.selection('c'), app.selection('x')]).toEqual([[], []]);
  });

  it('asks about the clicked chart only, and leaves an unrelated chart its selection', () => {
    const { st, breakdown } = store();
    const t = target(st, 'other', 'y');
    const app = dashboard(st, new HighlightStore(), { c: [setsBreakdown('c', breakdown)], y: [action('other', ['y'], [t])] }, ['c', 'y'], {}, undefined, [],
      { c: () => breakdown.get() !== 'a', y: () => breakdown.get() === 'a' });
    app.select('y', east);
    app.select('c', [{ zone: 'b' }]);
    expect(app.selection('c')).toEqual([{ zone: 'b' }]);
    app.select('c', [{ zone: 'a' }]);
    expect(app.selection('c')).toEqual([]);
    expect(app.selection('y')).toEqual(east);
  });

  it('lets go of an older selection of a chart that a later click on it hides', () => {
    const { st, breakdown } = store();
    const app = dashboard(st, new HighlightStore(), { c: [setsBreakdown('c', breakdown)] }, ['c'], {}, undefined, [], { c: () => breakdown.get() !== 'a' });
    app.select('c', [{ zone: 'b' }]);
    expect(app.selection('c')).toEqual([{ zone: 'b' }]);
    app.select('c', [{ zone: 'a' }]);
    expect(app.selection('c')).toEqual([]);
  });
  it('lets go of an opener that stays shown when the way back hides its own chart, and keeps the mark of a chart that filters', () => {
    const { st, breakdown } = store();
    const t = target(st, 'other', 't');
    const app = dashboard(st, new HighlightStore(), { c: [setsBreakdown('c', breakdown)], x: [setsBreakdown('x', breakdown)], y: [action('f', ['y'], [t])] },
      ['c', 'x', 'y'], {}, undefined, [], { x: () => breakdown.get() === 'a' });
    app.select('y', east);
    app.select('c', [{ zone: 'b' }]);
    expect(app.selection('c')).toEqual([{ zone: 'b' }]);
    app.select('c', [{ zone: 'a' }]);
    expect(app.select('x', [{ zone: 'All' }])).toBeUndefined();
    expect([app.selection('c'), app.selection('x'), app.selection('y'), t.filter.get()]).toEqual([[], [], east, only('East')]);
  });

  it.each<[string, (st: InputStore, h: HighlightStore, breakdown: ReturnType<typeof store>['breakdown']) => SelectionAction[], (() => boolean)?]>([
    ['the click leaves shown', (_st, _h, breakdown) => [setsBreakdown('c', breakdown)], () => true],
    ['the dashboard says nothing about', (_st, _h, breakdown) => [setsBreakdown('c', breakdown)]],
    ['also filters', (st, _h, breakdown) => [setsBreakdown('c', breakdown), action('f', ['c'], [target(st, 'other', 't')])], () => false],
    ['also starts a highlight', (_st, h, breakdown) => [setsBreakdown('c', breakdown), light(h, ['c'])], () => false],
    ['assigns the parameter a value when cleared', (_st, _h, breakdown) => [setsBreakdown('c', breakdown, { kind: 'assign', value: 'All' })], () => false],
  ])('holds the selection of a chart that %s', (_case, actions, shown) => {
    const { st, breakdown } = store();
    const h = new HighlightStore();
    const app = dashboard(st, h, { c: actions(st, h, breakdown) }, ['c'], {}, undefined, [], shown === undefined ? {} : { c: shown });
    expect(app.select('c', [{ zone: 'a' }])).toBeUndefined();
    expect(app.selection('c')).toEqual([{ zone: 'a' }]);
  });

  it('changes nothing when the parameter refuses the value of a click on such a chart', () => {
    const { st, breakdown } = store();
    const app = dashboard(st, new HighlightStore(), { c: [setsBreakdown('c', breakdown)] }, ['c'], {}, undefined, [], { c: () => breakdown.get() === 'b' });
    app.select('c', [{ zone: 'b' }]);
    expect(app.select('c', [{ zone: 'c' }])).toMatch(/Breakdown/);
    app.render(['c']);
    expect(breakdown.get()).toBe('b');
    expect(app.selection('c')).toEqual([{ zone: 'b' }]);
  });

  it('keeps the selection callback on an equal dashboard render and rebinds it when the group changes', () => {
    const app = dashboard(new InputStore(), new HighlightStore(), { c: [], x: [] }, ['c', 'x'], {}, [['c', 'x']]);
    const handler = app.handler('x');
    app.render(['c', 'x'], [['c', 'x']]);
    expect(app.handler('x')).toBe(handler);
    app.render(['c', 'x'], []);
    app.select('c', east);
    app.select('x', west);
    expect(app.selection('c')).toEqual(east);
  });

  it('clears another selected source of the same filter and removes its highlight (K1)', () => {
    const st = new InputStore();
    const h = new HighlightStore();
    const t = target(st, 'shared', 't');
    const f = action('shared', ['c', 'x'], [t]);
    const app = dashboard(st, h, { c: [f, light(h, ['c'])], x: [f] });
    app.select('c', east);
    expect(h.selection('illuminated')).toEqual(east);
    expect(app.select('x', west)).toBeUndefined();
    expect(t.filter.get()).toEqual(only('West'));
    expect(app.selection('c')).toEqual([]);
    expect(app.selection('x')).toEqual(west);
    expect(h.selection('illuminated')).toBeUndefined();
  });

  it('keeps the same filter tuple when the current source replaces another source', () => {
    const st = new InputStore();
    const t = target(st, 'shared', 't');
    const f = action('shared', ['c', 'x'], [t]);
    const app = dashboard(st, new HighlightStore(), { c: [f], x: [f] });
    app.select('c', east);
    app.select('x', east);
    expect(t.filter.get()).toEqual(only('East'));
    expect(app.selection('c')).toEqual([]);
  });

  it('keeps the selection of another source that shares only a highlight', () => {
    const h = new HighlightStore();
    const hi = light(h, ['c', 'x']);
    const app = dashboard(new InputStore(), h, { c: [hi], x: [hi] });
    app.select('c', east);
    app.select('x', west);
    expect(app.selection('c')).toEqual(east);
    expect(h.selection('illuminated')).toEqual(west);
  });

  /** Picks `a` on `c`, then `b` on `x`: `x` sets the breakdown, and so does `c` unless it sets another parameter. */
  function inTurn(
    more: (st: InputStore, h: HighlightStore) => { c?: SelectionAction[]; x?: SelectionAction[] },
    clearing: ParameterClearing<'string'> = { kind: 'keep' },
    parameterOfC: 'breakdown' | 'other' = 'breakdown',
  ) {
    const { st, breakdown } = store();
    const other = st.define('other', { id: 'parameter:other', caption: 'Other', type: 'string', domain: { kind: 'any' }, default: '' });
    const h = new HighlightStore();
    const { c = [], x = [] } = more(st, h);
    const app = dashboard(st, h, {
      c: [defineParameterAction({ id: 'set-c', caption: 'Set', sources: { c: 'zone' }, parameter: parameterOfC === 'other' ? other : breakdown, combine: 'attr', clearing }), ...c],
      x: [defineParameterAction({ id: 'set-x', caption: 'Set', sources: { x: 'zone' }, parameter: breakdown, combine: 'attr', clearing: { kind: 'keep' } }), ...x],
    });
    expect(app.select('c', [{ zone: 'a' }])).toBeUndefined();
    expect(app.select('x', [{ zone: 'b' }])).toBeUndefined();
    expect(breakdown.get()).toBe('b');
    return { app, h, st, breakdown };
  }

  /** A second parameter, set by `c` and by `x`. */
  function second(st: InputStore, clearing: ParameterClearing<'string'> = { kind: 'keep' }) {
    const parameter = st.define('second', { id: 'parameter:second', caption: 'Second', type: 'string', domain: { kind: 'any' }, default: '' });
    return defineParameterAction({ id: 'set-second', caption: 'Set second', sources: { c: 'zone', x: 'zone' }, parameter, combine: 'attr', clearing });
  }

  it('lets go of another sheet when the selection replaces its parameter and its highlight', () => {
    const { app, h } = inTurn((_st, h) => {
      const shared = light(h, ['c', 'x']);
      return { c: [shared], x: [shared] };
    });
    expect(app.selection('c')).toEqual([]);
    expect(app.selection('x')).toEqual([{ zone: 'b' }]);
    expect(h.selection('illuminated')).toEqual([{ zone: 'b' }]);
  });

  it.each<[string, ...Parameters<typeof inTurn>]>([
    ['also filters', (st) => ({ c: [action('own', ['c'], [target(st, 'own', 't')])] })],
    ['also starts a highlight of its own', (_st, h) => ({ c: [light(h, ['c'])] })],
    ['assigns the parameter a value when cleared', () => ({}), { kind: 'assign', value: 'All' }],
    ['sets another parameter', () => ({}), { kind: 'keep' }, 'other'],
    ['also starts a highlight it shares with a third sheet only', (_st, h) => ({ c: [light(h, ['c', 'y'])] })],
    ['also assigns a second parameter a value when cleared', (st) => ({ c: [second(st, { kind: 'assign', value: '' })] })],
    ['also filters by a shared action that writes nothing for this selection', (st) => {
      const shared = action('own', ['c', 'x'], [{ ...target(st, 'own', 't', ['field:zone'], 'keepFiltered'), sources: ['c'] }]);
      return { c: [shared], x: [shared] };
    }],
  ])('keeps the selection of another sheet that %s', (_case, ...press) => {
    expect(inTurn(...press).app.selection('c')).toEqual([{ zone: 'a' }]);
  });

  it('puts out the highlight of a sheet it lets go when the selected mark starts none', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    try {
      const { app, h } = inTurn((_st, h) => {
        const shared = defineHighlightAction({
          id: 'light', caption: 'Highlight', sources: { c: { 0: ['zone'] }, x: { 0: noDimension } }, targets: { illuminated: ['zone'] },
        }, h);
        return { c: [shared], x: [shared] };
      });
      expect(app.selection('c')).toEqual([]);
      expect(h.selection('illuminated')).toBeUndefined();
    } finally {
      warn.mockRestore();
    }
  });

  it('lets go of every other sheet whose parameter the selection sets, with several marks and beside a filter group', () => {
    const st = new InputStore();
    const define = (id: string) => st.define(id, { id: `parameter:${id}`, caption: id, type: 'string', domain: { kind: 'any' }, default: '' });
    const [first, second] = [define('first'), define('second')];
    const sets = (chart: string, parameter: typeof first) =>
      defineParameterAction({ id: `${chart}-${parameter.id}`, caption: 'Set', sources: { [chart]: 'zone' }, parameter, combine: 'attr', clearing: { kind: 'keep' } });
    const app = dashboard(st, new HighlightStore(), { c: [sets('c', first)], y: [sets('y', second)], x: [sets('x', first), sets('x', second)] },
      ['c', 'y', 'x', 'z'], {}, [['x', 'z']]);
    const two = (zone: string) => [{ zone, area: 1 }, { zone, area: 2 }];
    app.select('c', two('a'));
    app.select('y', two('b'));
    app.select('x', two('d'));
    expect([app.selection('c'), app.selection('y')]).toEqual([[], []]);
    expect([first.get(), second.get()]).toEqual(['d', 'd']);
  });

  it('lets go of another sheet that shares one of its two parameters, and the other parameter keeps its value', () => {
    const { app, st } = inTurn((st) => {
      const shared = second(st);
      return { c: [shared], x: [shared] };
    }, { kind: 'keep' }, 'other');
    expect(app.selection('c')).toEqual([]);
    expect(st.get('parameter:other')).toBe('a');
  });

  it('lets go of another sheet when the selected sheet also filters', () => {
    const { app } = inTurn((st) => ({ x: [action('own', ['x'], [target(st, 'own', 't')])] }));
    expect(app.selection('c')).toEqual([]);
  });

  it('lets go of another sheet when the selection sets the value the parameter already has', () => {
    const { app } = inTurn(() => ({}));
    app.select('c', [{ zone: 'b' }]);
    expect(app.selection('x')).toEqual([]);
  });

  it('lets go of no other sheet when the selection is refused', () => {
    const { app, breakdown } = inTurn(() => ({}));
    expect(app.select('c', [{ zone: 'c' }])).toMatch(/Breakdown/);
    // A refused selection tells no sheet: only a new render would show one that was let go.
    app.render(['c', 'x']);
    expect(app.selection('x')).toEqual([{ zone: 'b' }]);
    expect(breakdown.get()).toBe('b');
  });

  it.each([
    ['another value', 'All'],
    ['the value of its mark', 'a'],
  ])('lets go of no other sheet when clearing a selection sets %s, and the next selection sets the parameter again', (_case, value) => {
    const { app, breakdown } = inTurn(() => ({}), { kind: 'assign', value });
    app.select('c', []);
    expect(app.selection('c')).toEqual([]);
    expect(app.selection('x')).toEqual([{ zone: 'b' }]);
    expect(breakdown.get()).toBe(value);
    app.select('c', [{ zone: 'a' }]);
    expect(app.selection('c')).toEqual([{ zone: 'a' }]);
    expect(app.selection('x')).toEqual([]);
    expect(breakdown.get()).toBe('a');
  });

  it('keeps the selection when clearing it sets a value the parameter refuses', () => {
    const { app, breakdown } = inTurn(() => ({}), { kind: 'assign', value: 'c' });
    const answer = app.select('c', []);
    app.render(['c', 'x']);
    expect(app.selection('c')).toEqual([{ zone: 'a' }]);
    expect(answer).toMatch(/Breakdown/);
    expect(breakdown.get()).toBe('b');
  });

  it('lets go of a sheet selected on another dashboard only when the dashboard of the click contains it too', () => {
    const { st, breakdown } = store();
    const sets = (chart: string) => [defineParameterAction({ id: `set-${chart}`, caption: 'Set', sources: { [chart]: 'zone' }, parameter: breakdown, combine: 'attr', clearing: { kind: 'keep' } })];
    const app = dashboard(st, new HighlightStore(), { c: sets('c'), x: sets('x') }, ['c']);
    app.select('c', [{ zone: 'a' }]);
    app.render(['x']);
    app.select('x', [{ zone: 'b' }]);
    expect(app.selection('c')).toEqual([{ zone: 'a' }]);
    app.render(['c', 'x']);
    app.select('x', [{ zone: 'All' }]);
    expect(app.selection('c')).toEqual([]);
    app.select('c', [{ zone: 'a' }]);
    expect(app.selection('c')).toEqual([{ zone: 'a' }]);
    expect(breakdown.get()).toBe('a');
  });

  it('clears the selection and highlight of an unplanned filter co-source without writing an input', () => {
    const st = new InputStore();
    const h = new HighlightStore();
    const writes = vi.spyOn(st, 'setMany');
    const app = dashboard(st, h, { c: [light(h, ['c'])], x: [light(h, ['x'])] }, ['c', 'x'], {}, [['c', 'x']]);
    app.select('c', east);
    expect(h.selection('illuminated')).toEqual(east);
    app.select('x', west);
    expect(app.selection('c')).toEqual([]);
    expect(h.selection('illuminated')).toEqual(west);
    expect(writes).not.toHaveBeenCalled();
  });

  function partial() {
    const st = new InputStore();
    const gt = target(st, 'g-t', 't');
    const gu = target(st, 'g-u', 'u');
    const ft = target(st, 'f-t', 't');
    const app = dashboard(st, new HighlightStore(), { c: [action('g', ['c'], [gt, gu])], x: [action('f', ['x'], [ft])] });
    app.select('c', east);
    app.select('x', west);
    return { app, gt, gu, ft };
  }

  it('releases the other filter on a shared target but keeps the source and its other filter (K2)', () => {
    const { app, gt, gu, ft } = partial();
    expect(ft.filter.get()).toEqual(only('West'));
    expect(gt.filter.get()).toEqual(all);
    expect(gu.filter.get()).toEqual(only('East'));
    expect(app.selection('c')).toEqual(east);
  });

  it('does not reapply a released filter when the replacement selection is cleared', () => {
    const { app, gt, gu, ft } = partial();
    app.select('x', []);
    expect(ft.filter.get()).toEqual(all);
    expect(gt.filter.get()).toEqual(all);
    expect(gu.filter.get()).toEqual(only('East'));
  });

  it('uses shared target fields, not cross-targeting, and does not release an unserved target', () => {
    expect(partial().gt.filter.get()).toEqual(all);
    const st = new InputStore();
    const gt = target(st, 'g-t', 't', ['field:other']);
    const gu = target(st, 'g-u', 'u', []);
    const ft = target(st, 'f-t', 't');
    const fu = target(st, 'f-u', 'u');
    const fc = target(st, 'f-c', 'c');
    const gx = target(st, 'g-x', 'x');
    const app = dashboard(st, new HighlightStore(), {
      c: [action('g', ['c'], [gt, gu, gx])], x: [action('f', ['x'], [ft, fu, fc])],
    });
    app.select('c', east);
    app.select('x', west);
    expect(gt.filter.get()).toEqual(only('East'));
    expect(gu.filter.get()).toEqual(empty);
    expect(app.selection('c')).toEqual(east);
  });

  it('leaves all selections, inputs and highlights unchanged on refusal', () => {
    const st = new InputStore();
    const h = new HighlightStore();
    const t = target(st, 'shared', 't');
    const f = action('shared', ['c', 'x'], [t]);
    const app = dashboard(st, h, {
      c: [f, light(h, ['c'])],
      x: [f, refusedAction({ id: 'refusal', caption: 'Refusal', reason: 'not supported' })],
    });
    app.select('c', east);
    const listener = vi.fn();
    st.subscribe([t.filter.id], listener);
    expect(app.select('x', west)).toBe('Refusal: not supported');
    expect(app.selection('c')).toEqual(east);
    expect(app.selection('x')).toEqual([]);
    expect(t.filter.get()).toEqual(only('East'));
    expect(h.selection('illuminated')).toEqual(east);
    expect(listener).not.toHaveBeenCalled();
  });

  it('does not clear another source outside the dashboard scope', () => {
    const st = new InputStore();
    const t = target(st, 'shared', 't');
    const f = action('shared', ['c', 'x'], [t]);
    const app = dashboard(st, new HighlightStore(), { c: [f], x: [f] }, ['x']);
    app.select('c', east);
    app.select('x', west);
    expect(app.selection('c')).toEqual(east);
    expect(t.filter.get()).toEqual(only('West'));
  });

  it('notifies a subscriber to the target and the cleared source’s inputs once per commit', () => {
    const st = new InputStore();
    const t = target(st, 'shared', 't');
    const u = target(st, 'extra', 'u');
    const f = action('shared', ['c', 'x'], [t]);
    const app = dashboard(st, new HighlightStore(), { c: [f, action('extra', ['c'], [u])], x: [f] });
    const listener = vi.fn();
    st.subscribe([t.filter.id, u.filter.id], listener);
    app.select('c', east);
    expect(listener).toHaveBeenCalledTimes(1);
    app.select('x', west);
    expect(listener).toHaveBeenCalledTimes(2);
    expect(u.filter.get()).toEqual(all);
    expect(t.filter.get()).toEqual(only('West'));
  });

  it('releases to all even when that source’s own clearing is excludeAll', () => {
    const st = new InputStore();
    const gt = target(st, 'g-t', 't', ['field:zone'], 'excludeAll');
    const ft = target(st, 'f-t', 't');
    const app = dashboard(st, new HighlightStore(), { c: [action('g', ['c'], [gt])], x: [action('f', ['x'], [ft])] });
    app.select('c', east);
    app.select('c', []);
    expect(gt.filter.get()).toEqual(empty);
    app.select('c', east);
    app.select('x', west);
    expect(gt.filter.get()).toEqual(all);
  });

  it('releases an idle filter over an excludeAll clearing and does not undo the release', () => {
    function setup() {
      const st = new InputStore();
      const g = ['t1', 't2'].map((t) => ({
        filter: st.defineFilter(`g-${t}`, {
          id: `action:g-${t}`, caption: 'Bureau', shape: 'tuples', valueTypes: ['string', 'string', 'string'],
          source: { kind: 'action' }, default: { kind: 'all' },
        }),
        target: `ws:${t}`, fields: ['fld:area', 'fld:bureau', 'fld:detail'], clearing: 'excludeAll',
      } as const));
      const [fc, ...shared] = ['c', 't1', 't2'].map((t) => target(st, `f-${t}`, t, ['fld:area']));
      if (fc === undefined) throw new Error('missing target C');
      const f = [fc, ...shared];
      const writes = vi.spyOn(st, 'setMany');
      const app = dashboard(st, new HighlightStore(), {
        c: [defineFilterAction({ id: 'g', caption: 'Bureau', sources: { c: { 0: ['zone', 'bureau', 'detail'] } }, targets: g })],
        x: [action('f', ['x'], f)],
      });
      return { app, g, f, writes };
    }

    const c = [{ zone: 'East', bureau: 'Bureau', detail: 'Detail' }];
    const neverSelected = setup();
    expect(neverSelected.app.select('x', west)).toBeUndefined();
    expect(neverSelected.f.map(({ filter }) => filter.get())).toEqual([only('West'), only('West'), only('West')]);
    expect(neverSelected.g.map(({ filter }) => filter.get())).toEqual([all, all]);
    expect(neverSelected.writes).toHaveBeenLastCalledWith(expect.arrayContaining(neverSelected.g.map(({ filter }) => [filter.id, all])));
    expect(neverSelected.app.selection('c')).toEqual([]);
    expect(neverSelected.app.selection('x')).toEqual(west);
    expect(neverSelected.app.select('c', c)).toBeUndefined();
    const tuple = { kind: 'tuples', rows: [[s('East'), s('Bureau'), s('Detail')]] };
    expect(neverSelected.g.map(({ filter }) => filter.get())).toEqual([tuple, tuple]);
    expect(neverSelected.f.map(({ filter }) => filter.get())).toEqual([only('West'), all, all]);
    expect(neverSelected.app.selection('c')).toEqual(c);
    expect(neverSelected.app.selection('x')).toEqual(west);

    const { app, g, f, writes } = setup();
    expect(app.select('c', c)).toBeUndefined();
    expect(app.select('c', [])).toBeUndefined();
    expect(g.map(({ filter }) => filter.get())).toEqual([empty, empty]);
    expect(f.map(({ filter }) => filter.get())).toEqual([all, all, all]);
    expect(app.selection('c')).toEqual([]);
    expect(app.selection('x')).toEqual([]);
    expect(app.select('x', west)).toBeUndefined();
    expect(g.map(({ filter }) => filter.get())).toEqual([all, all]);
    expect(f.map(({ filter }) => filter.get())).toEqual([only('West'), only('West'), only('West')]);
    expect(app.selection('c')).toEqual([]);
    expect(app.selection('x')).toEqual(west);
    expect(app.select('x', [])).toBeUndefined();
    expect(g.map(({ filter }) => filter.get())).toEqual([all, all]);
    expect(f.map(({ filter }) => filter.get())).toEqual([all, all, all]);
    expect(app.selection('x')).toEqual([]);
    writes.mockClear();
    expect(app.select('c', [])).toBeUndefined();
    expect(writes).not.toHaveBeenCalled();
    expect(g.map(({ filter }) => filter.get())).toEqual([all, all]);
    expect(app.selection('c')).toEqual([]);
  });

  it('clears a source and its highlight only if every target of every filter is released (K2b)', () => {
    const partialCase = partial();
    expect(partialCase.app.selection('c')).toEqual(east);
    expect(partialCase.gu.filter.get()).toEqual(only('East'));

    const st = new InputStore();
    const h = new HighlightStore();
    const gt = target(st, 'g-t', 't', ['field:zone'], 'excludeAll');
    const gu = target(st, 'g-u', 'u', ['field:zone'], 'excludeAll');
    const ft = target(st, 'f-t', 't');
    const fu = target(st, 'f-u', 'u');
    const app = dashboard(st, h, {
      c: [action('g1', ['c'], [gt]), action('g2', ['c'], [gu]), light(h, ['c'])],
      x: [action('f', ['x'], [ft, fu])],
    });
    app.select('c', east);
    expect(h.selection('illuminated')).toEqual(east);
    app.select('x', west);
    expect(app.selection('c')).toEqual([]);
    expect(h.selection('illuminated')).toBeUndefined();
    expect(gt.filter.get()).toEqual(all);
    expect(gu.filter.get()).toEqual(all);
  });

  it('adds releases across commits and re-applies both targets when their source selects again', () => {
    const st = new InputStore();
    const gt = target(st, 'g-t', 't');
    const gu = target(st, 'g-u', 'u');
    const ft = target(st, 'f-t', 't');
    const pu = target(st, 'p-u', 'u');
    const app = dashboard(st, new HighlightStore(), {
      c: [action('g', ['c'], [gt, gu])], x: [action('f', ['x'], [ft])], y: [action('p', ['y'], [pu])],
    });
    app.select('c', east);
    app.select('x', west);
    expect(app.selection('c')).toEqual(east);
    app.select('y', west);
    expect(app.selection('c')).toEqual([]);
    expect(gt.filter.get()).toEqual(all);
    expect(gu.filter.get()).toEqual(all);
    app.select('c', east);
    expect(gt.filter.get()).toEqual(only('East'));
    expect(gu.filter.get()).toEqual(only('East'));
    app.select('x', west);
    expect(app.selection('c')).toEqual(east);
    expect(gu.filter.get()).toEqual(only('East'));
  });

  it('does not clear, release or re-apply a filter on a selection from its dimensionless pane', () => {
    const st = new InputStore();
    const gt = target(st, 'g-t', 't');
    const gu = target(st, 'g-u', 'u');
    const yt = target(st, 'y-t', 't');
    const zu = target(st, 'z-u', 'u');
    const g = defineFilterAction({ id: 'g', caption: 'g', sources: { c: { 0: ['zone'] }, x: { 0: ['zone'], 1: noDimension } }, targets: [gt, gu] });
    const app = dashboard(st, new HighlightStore(), { c: [g], x: [g], y: [action('y', ['y'], [yt])], z: [action('z', ['z'], [zu])] },
      ['c', 'x', 'y', 'z'], { x: [0, 1] });
    app.select('c', east);
    app.select('y', west);
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    try {
      expect(app.select('x', west, [{ layer: 1, values: { zone: 'West' } }])).toBeUndefined();
    } finally {
      warn.mockRestore();
    }
    expect(app.selection('c')).toEqual(east);
    expect(app.selection('x')).toEqual(west);
    expect(app.selection('y')).toEqual(west);
    expect(gt.filter.get()).toEqual(all);
    expect(gu.filter.get()).toEqual(only('East'));
    expect(yt.filter.get()).toEqual(only('West'));
    app.select('z', west);
    expect(app.selection('c')).toEqual([]);
    expect(app.selection('x')).toEqual([]);
  });

  it('preserves older released inputs on a K1 clearing or a deselect and drops their pairs', () => {
    for (const via of ['k1', 'deselect']) {
      const st = new InputStore();
      const gt = target(st, 'g-t', 't', ['field:zone'], 'excludeAll');
      const gu = target(st, 'g-u', 'u', ['field:zone'], 'excludeAll');
      const ft = target(st, 'f-t', 't');
      const g = defineFilterAction({
        id: 'g', caption: 'g', sources: { c: { 0: ['zone'], 1: noDimension } }, targets: [gt, gu],
      });
      const common = defineFilterAction({
        id: 'common', caption: 'common', sources: { c: { 0: ['zone'], 1: noDimension }, y: { 0: ['zone'] } },
        targets: [target(st, 'common', 'v')],
      });
      const app = dashboard(st, new HighlightStore(), {
        c: [g, common], x: [action('f', ['x'], [ft])], y: [common],
      }, ['c', 'x', 'y'], { c: [0, 1] });
      app.select('c', east, [{ layer: 0, values: { zone: 'East' } }]);
      app.select('x', west);
      expect(app.selection('c')).toEqual(east);
      if (via === 'k1') app.select('y', west);
      else app.select('c', []);
      expect(app.selection('c')).toEqual([]);
      expect(gt.filter.get()).toEqual(all);
      expect(gu.filter.get()).toEqual(empty);
      // After an inert select, clearing can write T only if the old pair was removed.
      const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
      try {
        expect(app.select('c', east, [{ layer: 1, values: { zone: 'East' } }])).toBeUndefined();
        expect(app.select('c', [])).toBeUndefined();
      } finally {
        warn.mockRestore();
      }
      expect(gt.filter.get()).toEqual(empty);
    }
  });

  it('resets the selections, released pairs, inputs and highlights through the state probe', () => {
    vi.stubGlobal('__rfmState', undefined);
    enableStateProbe();
    const probe = (globalThis as { __rfmState?: RfmStateProbe }).__rfmState;
    if (probe === undefined) throw new Error('state probe is not enabled');
    const gt = target(inputs, 'reset-g-t', 't');
    const gu = target(inputs, 'reset-g-u', 'u');
    const ft = target(inputs, 'reset-f-t', 't');
    const yu = target(inputs, 'reset-y-u', 'u');
    const common = action('reset-shared', ['n', 'x'], [target(inputs, 'reset-shared', 'v')]);
    const g = defineFilterAction({
      id: 'reset-g', caption: 'g', sources: { c: { 0: ['zone'], 1: noDimension } }, targets: [gt, gu],
    });
    const app = dashboard(inputs, highlights, {
      c: [g, light(highlights, ['c'])], n: [common], x: [common, action('reset-f', ['x'], [ft])],
      y: [action('reset-y', ['y'], [yu])],
    }, ['c', 'n', 'x', 'y'], { c: [0, 1] });
    try {
      app.select('c', east, [{ layer: 0, values: { zone: 'East' } }]);
      app.select('n', east);
      app.select('x', west);
      expect(app.selection('n')).toEqual([]);
      expect(app.selection('c')).toEqual(east);
      expect(gt.filter.get()).toEqual(all);
      expect(gu.filter.get()).toEqual(only('East'));
      expect(highlights.selection('illuminated')).toEqual(east);
      act(() => probe.reset());
      expect(app.selection('c')).toEqual([]);
      expect(app.selection('x')).toEqual([]);
      expect(gu.filter.get()).toEqual(all);
      expect(ft.filter.get()).toEqual(all);
      expect(highlights.selection('illuminated')).toBeUndefined();
      const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
      try {
        app.select('c', east, [{ layer: 1, values: { zone: 'East' } }]);
      } finally {
        warn.mockRestore();
      }
      app.select('y', west);
      expect(app.selection('c')).toEqual(east);
    } finally {
      act(() => probe.reset());
    }
  });
});
