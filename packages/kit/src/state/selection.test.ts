import { act, createElement, useLayoutEffect } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { selectionHandler } from '../../test-support/selection.js';
import type { Literal } from '../dax/contract.js';
import type { SelectedMark, Selection } from '../grammar/Chart.js';
import { defineHighlightAction, HighlightStore, highlights } from './highlights.js';
import { inputs, InputStore, InputValueError } from './inputs.js';
import { defineParameterAction } from './parameterActions.js';
import { enableStateProbe, type RfmStateProbe } from './probe.js';
import { defineFilterAction, memberLiteral, refusedAction, SelectionScope, selectOn, useSelectOn, type ActionClearing, type FilterActionTarget, type SelectionAction, type SelectionSource } from './selection.js';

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
      // With a mark of another pane, the selection is refused by name as before.
      expect(onSelect([{ zone: 'a' }, { v: 0 }], [{ layer: 0, values: { zone: 'a' } }, { layer: 1, values: { v: 0 } }])).toMatch(/^selectionFieldAbsent: By zone: .* does not carry Zone/);
      expect(zone.get()).toEqual({ kind: 'all' });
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

  it('reads a boolean carried as text', () => {
    expect(memberLiteral('boolean', 'true')).toEqual({ kind: 'boolean', value: true });
    expect(() => memberLiteral('boolean', 'yes')).toThrow(InputValueError);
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
  ) {
    const read = new Map<string, ReturnType<typeof useSelectOn>>();
    function Sheet({ source }: { source: SelectionSource }) {
      const { selected, onSelect } = useSelectOn(source);
      useLayoutEffect(() => { read.set(source.chart, { selected, onSelect }); }, [source, selected, onSelect]);
      return null;
    }
    const sources = Object.entries(actions).map(([chart, as]) => selectOn(chart, layerPanes[chart] ?? [0], as, st, h));
    const root = createRoot(document.createElement('div'));
    roots.push(root);
    function render(sheets: readonly string[], coSources?: readonly (readonly string[])[]) {
      act(() => root.render(createElement(SelectionScope, { sheets, ...(coSources === undefined ? {} : { coSources }) },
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
