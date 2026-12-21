import { fireEvent, render, screen } from '@testing-library/react';
import { ExactNumber, fixtureReader } from '@rayfin-migrate/kit';
import type { FormDef, FormOpen } from '@rayfin-migrate/kit/forms';
import { expect, it, vi } from 'vitest';
import { FormApp, useDisplayedForm, type FormProps } from '../forms/form-runtime';
import { field } from '../forms/form-values';

it.each([
  ['opening a form for additions', { kind: 'openForm', form: 'host', dataMode: 'add', window: 'normal' },
    'Opening a form to add a record is not supported in this app.'],
  ['opening a report', { kind: 'openReport', report: 'Summary' },
    'Opening a report is not supported in this app.'],
  ['closing a report', { kind: 'close', object: { objectType: 'report', name: 'Summary' } },
    'Closing a report is not supported in this app.'],
  ['moving to a report record', { kind: 'goToRecord', object: { objectType: 'report', name: 'Summary' }, to: { kind: 'first' } },
    'Moving to a record in a report is not supported in this app.'],
  ['adding a record', { kind: 'goToRecord', to: { kind: 'new' } },
    'Adding a record is not supported in this app.'],
  ['moving to the last record with no known count', { kind: 'goToRecord', to: { kind: 'last' } },
    'Moving to the last record is not available because the record count is unknown.'],
] as const)('shows a navigation status sentence when %s', async (_label, step, expected) => {
  const entity = { id: 'host-record', fields: [{ name: 'Id', exact: true }] };
  const definition = {
    id: 'host', view: 'single', window: 'page', permissions: { edits: false, additions: false, deletions: false },
    source: { entity, updatable: false },
  } satisfies FormDef;
  const readers = {
    [entity.id]: { ...fixtureReader(entity, []), countUnavailable: 'noNonNullCountField' },
  } as const;
  function Host(props: FormProps) {
    const form = useDisplayedForm(definition, props, {}, []);
    return <>
      <button type="button" onClick={() => form.navigate([step])}>Navigate</button>
      {form.message && <output role="status">{form.message}</output>}
    </>;
  }
  render(<FormApp definitions={[definition]} views={{ host: Host }} readers={readers} initial={definition.id} />);
  fireEvent.click(screen.getByRole('button', { name: 'Navigate' }));
  expect((await screen.findByRole('status')).textContent).toBe(expected);
});

it('waits for the named subform to load before reading a query filter', async () => {
  const id = ExactNumber.parse('9007199254740993');
  const other = ExactNumber.parse('9007199254740992');
  const fields = [{ name: 'Id', exact: true }, { name: 'Label' }];
  const lookupRecord = { id: 'lookup-record', fields };
  const resultRecord = { id: 'result-record', fields };
  const host = {
    id: 'host', view: 'single', window: 'page', permissions: { edits: false, additions: false, deletions: false },
  } satisfies FormDef;
  const lookup = { ...host, id: 'lookup', source: { entity: lookupRecord, updatable: false } } satisfies FormDef;
  const result = { ...host, id: 'result', source: { entity: resultRecord, updatable: false } } satisfies FormDef;
  const open: FormOpen = {};
  const lookupRows = fixtureReader(lookupRecord, [{ Id: id, Label: 'Lookup' }]);
  const resultRows = fixtureReader(resultRecord, [
    { Id: id, Label: 'Matching row' },
    { Id: other, Label: 'Nonmatching row' },
  ]);
  let finishLookup = () => {};
  const lookupReady = new Promise<void>((resolve) => { finishLookup = () => resolve(); });
  const readCount = vi.fn(resultRows.count);
  const readers = {
    [lookupRecord.id]: { ...lookupRows, count: async () => { await lookupReady; return lookupRows.count(); } },
    [resultRecord.id]: { ...resultRows, count: readCount },
  };
  const filters = [{
    field: 'Id',
    equals: { kind: 'control', form: lookup.id, control: 'Id', through: { host: host.id, control: 'lookup' } },
  }] as const;

  function Host(props: FormProps) {
    const form = useDisplayedForm(host, props, {}, []);
    return <>{form.subform(result.id, 'result', open, 300, 300)}{form.subform(lookup.id, 'lookup', open, 300, 300)}</>;
  }
  function Lookup(props: FormProps) {
    useDisplayedForm(lookup, props, { Id: (row) => field(row, 'Id') }, []);
    return null;
  }
  function Result(props: FormProps) {
    const { store, filterStatus } = useDisplayedForm(result, props, {}, filters);
    return <output>{store.state.current ? String(field(store.state.current, 'Label')) : filterStatus}</output>;
  }

  render(<FormApp definitions={[host, lookup, result]} views={{ host: Host, lookup: Lookup, result: Result }}
    readers={readers} initial={host.id} />);
  expect(screen.getByText('waiting')).toBeTruthy();
  expect(readCount).not.toHaveBeenCalled();
  finishLookup();
  await screen.findByText('Matching row');
  expect(readCount).toHaveBeenCalledExactlyOnceWith([{ field: 'Id', equals: id }]);
});
