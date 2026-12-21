import { describe, expect, it, vi } from 'vitest';
import { ExactNumber } from '../exact.js';
import { fixtureReader, type EntityDef, type RecordReader, type RecordRow } from '../records.js';
import { defineList } from './lists.js';
import { createFormStore, formLink, type FormDef } from './store.js';
import { createFormWindows } from './windows.js';

const entity = {
  id: 'lots', key: ['id'], rowVersion: 'stamp',
  fields: [{ name: 'id' }, { name: 'part' }, { name: 'price', exact: true }],
} satisfies EntityDef;
const def = {
  id: 'lots',
  view: 'continuous',
  window: 'page',
  permissions: { edits: false, additions: false, deletions: false, dataEntry: true },
  source: { entity, order: [{ field: 'part' }], updatable: true },
} satisfies FormDef;

function seed(id: number, part = 1): RecordRow {
  return { id, part, stamp: `version-${String(id)}`, price: ExactNumber.parse('12.3456') };
}

describe('form reads and movement', () => {
  it('pages through the stated order with key ties and keeps the read version on the current record', async () => {
    const rows = Array.from({ length: 70 }, (_, index) => seed(70 - index));
    const fixture = fixtureReader(entity, rows);
    const list = vi.fn<RecordReader['list']>((q) => fixture.list(q));
    const store = createFormStore(def, { lots: { ...fixture, list } });
    await store.start();
    expect(store.snapshot()).toMatchObject({ position: 1, count: 70, current: { id: 1 }, rowVersion: 'version-1', reads: 1 });
    await expect(store.actions.goTo('previous')).resolves.toBe('unchanged');
    await store.actions.goTo('next');
    expect(store.snapshot().current?.id).toBe(2);
    await store.actions.show(30, 4);
    expect(store.snapshot()).toMatchObject({ first: 30, position: 2, reads: 2 });
    expect(store.snapshot().rows.map((row) => row.id)).toEqual([31, 32, 33, 34]);
    expect(list.mock.calls.map(([q]) => q.skip)).toEqual([0, 32]);
    expect(list.mock.calls[0]?.[0].order).toEqual([{ field: 'part' }, { field: 'id' }]);
    await store.actions.goTo('last');
    expect(store.snapshot()).toMatchObject({ position: 70, current: { id: 70 }, reads: 3 });
    await store.actions.goTo(12);
    expect(store.snapshot().key).toEqual([{ field: 'id', equals: 12 }]);
    const beforeNew = store.snapshot();
    await expect(store.actions.goTo('new')).resolves.toBe('notSupported');
    expect(store.snapshot()).toBe(beforeNew);
    await store.actions.goTo('first');
    expect(store.snapshot().position).toBe(1);
    await store.actions.goTo('next');
    await store.actions.goTo('previous');
    expect(store.snapshot().position).toBe(1);
  });

  it('refreshes the viewed window in place and requery returns to the first record', async () => {
    const rows = [seed(1), seed(2), seed(3)];
    const store = createFormStore(def, { lots: fixtureReader(entity, rows) });
    await store.actions.goTo(3);
    await store.actions.show(1, 2);
    rows[2] = { ...seed(3), stamp: 'changed' };
    await store.actions.refresh();
    expect(store.snapshot()).toMatchObject({ position: 3, first: 1, rowVersion: 'changed' });
    expect(store.snapshot().rows.map((row) => row.id)).toEqual([2, 3]);
    await store.actions.requery();
    expect(store.snapshot()).toMatchObject({ position: 1, first: 0, rowVersion: 'version-1', count: 3 });
  });

  it('pages past a full window without needing to count the entity', async () => {
    const fixture = fixtureReader(entity, Array.from({ length: 33 }, (_, index) => seed(index + 1)));
    const count = vi.fn<RecordReader['count']>();
    const store = createFormStore(def, { lots: { ...fixture, count, countUnavailable: 'noNonNullCountField' } });
    await store.actions.goTo(32);
    await expect(store.actions.goTo('next')).resolves.toBe('moved');
    expect(store.snapshot().current?.id).toBe(33);
    await expect(store.actions.goTo('next')).resolves.toBe('unchanged');
    expect(store.snapshot().countUnavailable).toBe('noNonNullCountField');
    expect(count).not.toHaveBeenCalled();
  });

  it('links on the parent record and reads the aggregate for the same scope', async () => {
    const amount = ExactNumber.parse('66.3333');
    const rows = [seed(1), seed(2, 2), seed(3, 2)];
    const filter = [{ field: 'part', equals: 2 }];
    const fixture = fixtureReader(entity, rows, [{ fn: 'sum', field: 'price', filter, value: amount }]);
    const linked = createFormStore(def, { lots: fixture }, formLink({ id: 2 }, ['id'], ['part']));
    await linked.start();
    expect(linked.snapshot()).toMatchObject({ current: { id: 2 }, count: 2 });
    await expect(linked.actions.aggregate('sum', 'price')).resolves.toBe(amount);
    const unlinked = createFormStore(def, { lots: fixture });
    await unlinked.start();
    expect(unlinked.snapshot().count).toBe(3);
    await expect(unlinked.actions.aggregate('sum', 'price')).rejects.toThrow(/no recorded sum/);
    const empty = createFormStore(def, {}, formLink(null, ['id'], ['part']));
    await empty.start();
    expect(empty.snapshot()).toMatchObject({ current: null, count: 0, reads: 0 });
  });

  it('uses all fields after a stated order when the source has no key', async () => {
    const view = { id: 'view', fields: [{ name: 'name' }, { name: 'sequence' }] } satisfies EntityDef;
    const rows = [{ name: 'A', sequence: 1 }, { name: 'B', sequence: 2 }, { name: 'A', sequence: 3 }];
    const fixture = fixtureReader(view, rows);
    const store = createFormStore({ ...def, source: { entity: view, order: [{ field: 'sequence', descending: true }], updatable: false } }, { view: fixture });
    await store.actions.show(0, 3);
    expect(store.snapshot().rows).toEqual([rows[2], rows[1], rows[0]]);
    const tiedRows = [{ name: 'A', sequence: 3 }, { name: 'A', sequence: 1 }, { name: 'B', sequence: 2 }];
    const tied = createFormStore({ ...def, source: { entity: view, order: [{ field: 'name' }], updatable: false } }, { view: fixtureReader(view, tiedRows) });
    await tied.actions.show(0, 3);
    expect(tied.snapshot().rows).toEqual([tiedRows[1], tiedRows[0], tiedRows[2]]);
  });

  it('recovers from a refused read without moving to an unverified record', async () => {
    const fixture = fixtureReader(entity, [seed(1)]);
    const count = vi.fn<RecordReader['count']>((filter) => fixture.count(filter)).mockRejectedValueOnce(new Error('unavailable'));
    const store = createFormStore(def, { lots: { ...fixture, count } });
    await expect(store.start()).rejects.toThrow('unavailable');
    expect(store.snapshot()).toMatchObject({ status: 'error', current: null, count: 0 });
    await store.actions.requery();
    expect(store.snapshot()).toMatchObject({ status: 'ready', current: { id: 1 }, count: 1 });
  });
});

describe('lists and windows', () => {
  it('matches the bound exact key but shows the first nonhidden column from the list in stated order', async () => {
    const lookup = { id: 'part', key: ['key'], fields: [{ name: 'key', exact: true }, { name: 'name' }] };
    const key = ExactNumber.parse('9007199254740993');
    const list = defineList({
      id: 'part', source: { kind: 'entity', entity: lookup, order: [{ field: 'name' }] },
      columns: 2, boundColumn: 1, widths: [0, 1440],
    });
    const rows = await list.read({
      part: fixtureReader(lookup, [{ key, name: 'Wedge' }, { key: ExactNumber.parse('9007199254740994'), name: 'Flange' }]),
    });
    expect(rows.map((row) => row[1])).toEqual(['Flange', 'Wedge']);
    expect(list.shown(rows, ExactNumber.parse('9007199254740993.00'))).toBe('Wedge');
    expect(list.shown(rows, null)).toBe('');
  });

  it('waits for a dialog to close and applies Edit and ReadOnly without changing the window for Add', async () => {
    const other: FormDef = { ...def, id: 'detail' };
    const windows = createFormWindows([def, other], 'lots');
    expect(windows.actions.open('detail', { dataMode: 'add' })).toEqual({ result: 'notSupported' });
    expect(windows.snapshot().map(({ form }) => form.id)).toEqual(['lots']);
    const dialog = windows.actions.open('detail', { window: 'dialog', at: [{ field: 'id', equals: 2 }], dataMode: 'edit', openArgs: 'details' });
    const active = windows.snapshot().at(-1);
    expect(active).toMatchObject({ mode: 'dialog', open: { openArgs: 'details' } });
    const store = createFormStore(other, { lots: fixtureReader(entity, [seed(1), seed(2)]) }, active?.open);
    expect(store.actions.permissions).toEqual({ edits: true, additions: true, deletions: true, dataEntry: false });
    await store.start();
    expect(store.snapshot()).toMatchObject({ count: 1, current: { id: 2 } });
    if (dialog.result !== 'opened') throw new Error('Dialog did not open');
    let closed = false;
    const dismissed = dialog.dismissed?.then(() => { closed = true; });
    await Promise.resolve();
    expect(closed).toBe(false);
    expect(windows.actions.close()).toBe(true);
    await dismissed;
    expect(closed).toBe(true);
    expect(windows.snapshot().map(({ form }) => form.id)).toEqual(['lots']);
    const readonly = createFormStore(other, {}, { dataMode: 'readOnly' });
    expect(readonly.actions.permissions).toEqual({ edits: false, additions: false, deletions: false, dataEntry: false });
  });
});
