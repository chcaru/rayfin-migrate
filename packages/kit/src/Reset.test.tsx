import { act, useState } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { selectionHandler } from '../test-support/selection.js';
import type { FilterPredicate } from './dax/contract.js';
import { dax } from './dax/fragment.js';
import { defineQuery } from './query.js';
import { defineHighlightAction, highlights } from './state/highlights.js';
import { clock, inputs } from './state/inputs.js';
import { enableStateProbe, type RfmStateProbe } from './state/probe.js';
import { subscribeState } from './state/reset.js';
import { defineFilterAction, selectOn, type FilterActionTarget } from './state/selection.js';
import { QueryProvider, useQuery, type QueryExecutor } from './useQuery.js';

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean | undefined;
}
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const view = inputs.define('view', { id: 'p:view', caption: 'View', type: 'string', domain: { kind: 'any' }, default: 'saved' });
const byView = defineQuery({
  name: 'byView',
  inputs: { view },
  query: ({ view }) => dax`EVALUATE ROW ( "V", ${dax.string(view)} )`,
  fields: { v: { column: '[V]', type: 'string' } },
});
const plain = defineQuery({ name: 'plain', text: 'EVALUATE ROW ( "V", "plain" )', fields: { v: { column: '[V]', type: 'string' } } });

let host: HTMLDivElement;
let root: Root;
let sent: string[];
let answer: QueryExecutor;

const control = (): HTMLButtonElement | null => host.querySelector('[data-rfm-reset]');
const panel = (): HTMLButtonElement | null => host.querySelector('[data-panel]');
const settle = (): Promise<void> => act(async () => { await vi.advanceTimersByTimeAsync(300); });

/** A page that holds a state of its own, as a zone behind a show/hide button does. */
function Page() {
  const [open, setOpen] = useState(false);
  const a = useQuery(byView);
  const b = useQuery(plain);
  return <button type="button" data-panel={open ? 'open' : 'closed'} onClick={() => setOpen(true)}>{a.status} {b.status}</button>;
}

async function mount(): Promise<void> {
  act(() => root.render(<QueryProvider executor={answer}><Page /></QueryProvider>));
  await settle();
}

async function press(): Promise<void> {
  act(() => {
    control()?.focus();
    control()?.click();
  });
  await settle();
}

beforeEach(() => {
  vi.useFakeTimers();
  sent = [];
  answer = ({ name }) => {
    sent.push(name);
    return Promise.resolve({ columns: [{ name: name === 'opening' ? '[v]' : '[V]' }], rows: [[name === 'opening' ? 'read' : 'x']] });
  };
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  act(() => {
    inputs.reset();
    highlights.reset();
  });
  vi.useRealTimers();
});

describe('the Reset control', () => {
  it('is absent at opening, appears before the page after a change, and returns the page to how it opened', async () => {
    await mount();
    act(() => panel()?.click());
    expect(panel()?.dataset.panel).toBe('open');
    expect(control()).toBeNull();
    expect(host.firstElementChild).toBe(panel());

    act(() => view.set('changed'));
    await settle();
    const { textContent, title, type, style } = control()!;
    expect([textContent, title, type, style.position]).toEqual(['Reset', 'Return the app to how it opened', 'button', 'absolute']);
    expect([style.top, style.height].every((size) => size.endsWith('rem'))).toBe(true);
    expect(parseFloat(style.top) + parseFloat(style.height)).toBeLessThanOrEqual(1.5);
    expect(host.firstElementChild).toBe(control());
    expect(control()?.nextElementSibling).toBe(panel());
    expect(control()?.tabIndex).toBe(0);
    expect(panel()?.dataset.panel).toBe('open');

    sent = [];
    await press();
    expect(view.get()).toBe('saved');
    expect(control()).toBeNull();
    expect(panel()?.dataset.panel).toBe('closed');
    expect(panel()?.textContent).toBe('success success');
    expect(document.activeElement).toBe(document.body);
    // The module's answer for the opening is held; the plain text, which no request holds here, is sent again.
    expect(sent).toEqual(['plain']);

    act(() => { panel()?.click(); view.set('changed'); });
    await press();
    expect(panel()?.dataset.panel).toBe('closed');
  });

  it('returns a parameter to the value it opened on, not the saved one, and reads that value once', async () => {
    const start = inputs.define('start', {
      id: 'p:start', caption: 'Start', type: 'string', domain: { kind: 'any' }, default: 'saved',
      opening: { kind: 'query', query: 'opening', dax: 'EVALUATE ROW ( "v", "read" )', column: '[v]' },
    });
    act(() => root.render(<QueryProvider executor={answer}><Page /></QueryProvider>));
    expect(control()).toBeNull();
    await settle();
    expect(start.get()).toBe('read');
    expect(control()).toBeNull();

    act(() => start.set('saved'));
    expect(control()).not.toBeNull();
    await press();
    expect(start.get()).toBe('read');
    expect(sent.filter((name) => name === 'opening')).toHaveLength(1);
  });

  it('follows a selection and a highlight, and leaves with them though a click released another filter', async () => {
    const target = (id: string): FilterActionTarget => ({
      filter: inputs.defineFilter(id, { id: `action:${id}`, caption: id, shape: 'members', valueTypes: ['string'], source: { kind: 'action' }, default: { kind: 'all' } }),
      target: 'ws:t', fields: ['field:zone'], clearing: 'showAll',
    });
    const filters = (id: string, source: string) => defineFilterAction({ id, caption: id, sources: { [source]: { 0: ['zone'] } }, targets: [target(id)] });
    const light = defineHighlightAction({ id: 'light', caption: 'Light', sources: { lit: { 0: ['zone'] } }, targets: { c: ['zone'] } });
    selectOn('c', [0], [filters('g', 'c')]);
    const x = selectionHandler(selectOn('x', [0], [filters('f', 'x')]));
    const lit = selectionHandler(selectOn('lit', [0], [light]));
    await mount();

    act(() => { x([{ zone: 'West' }]); });
    expect(control()).not.toBeNull();
    act(() => { x([]); });
    expect(control()).toBeNull();

    act(() => { lit([{ zone: 'West' }]); });
    expect(highlights.selection('c')).toEqual([{ zone: 'West' }]);
    expect(control()).not.toBeNull();
    await press();
    expect(highlights.selection('c')).toBeUndefined();
    expect(control()).toBeNull();
  });

  it('counts a filter by what it keeps, not by how it is written', async () => {
    const keep = (...values: string[]): FilterPredicate => ({ kind: 'in', values: values.map((value) => ({ kind: 'string', value })) });
    const region = inputs.defineFilter('region', { id: 'control:region', caption: 'Region', shape: 'members', valueTypes: ['string'], source: { kind: 'control' }, default: keep('a', 'b') });
    await mount();
    act(() => region.set(keep('a')));
    expect(control()).not.toBeNull();
    act(() => region.set(keep('b', 'a')));
    expect(control()).toBeNull();
  });

  it('does not count a new reading of the clock', async () => {
    clock.setZone('UTC');
    expect(clock.today.get()).not.toBe('2001-02-03');
    await mount();
    act(() => inputs.pinClock('2001-02-03T04:05:06'));
    expect(clock.today.get()).toBe('2001-02-03');
    expect(control()).toBeNull();
  });

  it('counts an input defined after the provider is mounted', async () => {
    await mount();
    const late = inputs.define('late', { id: 'p:late', caption: 'Late', type: 'string', domain: { kind: 'any' }, default: 'saved' });
    act(() => late.set('changed'));
    expect(control()).not.toBeNull();
    act(() => late.set('saved'));
    expect(control()).toBeNull();
    act(() => late.set('changed'));
    await press();
    expect(late.get()).toBe('saved');
    expect(control()).toBeNull();
  });

  it('leaves the page mounted when the state probe resets', async () => {
    enableStateProbe();
    await mount();
    act(() => panel()?.click());
    act(() => view.set('changed'));
    act(() => (globalThis as { __rfmState?: RfmStateProbe }).__rfmState?.reset());
    expect(view.get()).toBe('saved');
    expect(control()).toBeNull();
    expect(panel()?.dataset.panel).toBe('open');
  });

  it('mounts the pages once at every press, with the state already returned', async () => {
    const mounts: string[] = [];
    const Mounted = (): null => {
      useState(() => mounts.push(view.get()));
      return null;
    };
    act(() => root.render(<QueryProvider executor={answer}><Mounted /></QueryProvider>));
    for (const expected of [['saved', 'saved'], ['saved', 'saved', 'saved']]) {
      act(() => view.set('changed'));
      await press();
      expect(mounts).toEqual(expected);
    }
    const listener = vi.fn();
    subscribeState(listener)();
    act(() => view.set('changed'));
    expect(listener).not.toHaveBeenCalled();
  });
});
