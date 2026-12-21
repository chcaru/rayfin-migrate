import { act, type ReactElement } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { ExactNumber } from '../exact.js';
import { disableProbe, enableProbe, snapshot } from '../probe.js';
import { fixtureReader, type RecordReader } from '../records.js';
import { FormButton, FormComboBox, FormLabel, FormOptionButton, FormOptionGroup, FormSubform, FormTextBox } from './controls.js';
import { FormDatasheet, type FormDatasheetColumn } from './datasheet.js';
import { defineList } from './lists.js';
import { FormPage, FormSection } from './page.js';
import { useFormStore, type FormDef, type FormOpen } from './store.js';
import { FormWindows } from './windows.js';

globalThis.IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  disableProbe();
});

async function render(element: ReactElement): Promise<void> {
  await act(async () => {
    root.render(element);
    await Promise.resolve();
  });
}

const partKey = ExactNumber.parse('9007199254740993');
const parts = { id: 'parts', key: ['id'], fields: [{ name: 'id', exact: true }, { name: 'label' }] };
const Lots = {
  id: 'lots', key: ['id'], fields: [{ name: 'id' }, { name: 'part', exact: true }, { name: 'price', exact: true }],
};
const partRows = [{ id: partKey, label: 'Flange' }];
const lots = Array.from({ length: 50 }, (_, i) => ({ id: i + 1, part: partKey, price: ExactNumber.parse('3.1400') }));
const partReader = fixtureReader(parts, partRows);
const readParts = vi.fn<RecordReader['list']>((q) => partReader.list(q));
const readers = { parts: { ...partReader, list: readParts }, lots: fixtureReader(Lots, lots) };
const lookup = defineList({
  id: 'part', source: { kind: 'entity', entity: parts }, columns: 2, boundColumn: 1, widths: [0, 1440],
});
const def = {
  id: 'lots', view: 'continuous', window: 'page', source: { entity: Lots, updatable: true },
  permissions: { edits: true, additions: true, deletions: true },
} satisfies FormDef;
const rect = [0, 0, 1200, 240] as const;

it('probes captions and excludes nested form text from the container', async () => {
  enableProbe();
  const view = { ...def, view: 'single' } satisfies FormDef;
  function Captions(): ReactElement {
    const store = useFormStore(view, readers);
    return <FormPage store={store} width={4200} detailHeight={600} detail={<FormSection kind="detail" height={600}>
      <FormLabel id="label" rect={rect} caption={'First\r\nSecond'} />
      <FormButton id="picture-button" rect={rect} caption="Picture action" picture="button.png" />
      <FormSubform id="child" rect={rect} form={() => <div>Own text<span data-rfm-form="child">
        Child text
      </span></div>} />
    </FormSection>} />;
  }
  await render(<Captions />);
  const texts = snapshot().forms?.[0]?.controls.map(({ id, text }) => [id, text]);
  expect(texts).toEqual([['label', 'First\r\nSecond'], ['picture-button', 'Picture action'], ['child', 'Own text']]);
});

it('shows only read-only plain text from a bound rich-text box and probes a visible failure separately', async () => {
  enableProbe();
  const view = { ...def, view: 'single' } satisfies FormDef;
  function RichBox({ body }: { readonly body: string }): ReactElement {
    const store = useFormStore(view, readers);
    return <FormPage store={store} width={4200} detailHeight={600} detail={<FormSection kind="detail" height={600}>
      <FormTextBox id="body" value={body} richText rect={rect} />
      <FormTextBox id="literal" value="<div>Literal</div>" rect={[0, 300, 1200, 240]} />
    </FormSection>} />;
  }
  const output = () => host.querySelector('[data-rfm-control="body"]');
  const shown = () => snapshot().forms?.[0]?.controls.find(({ id }) => id === 'body');
  await render(<RichBox body={'<div>First<br><strong>&lt;em&gt;</strong></div>'} />);
  expect(output()?.textContent).toBe('First\r\n<em>');
  expect(output()?.getAttribute('data-rfm-readonly')).toBe('true');
  expect(output()?.querySelector('br, strong, em')).toBeNull();
  expect(output()?.outerHTML).not.toContain('&lt;div&gt;');
  expect(shown()).toMatchObject({ text: 'First\r\n<em>', value: null });
  expect(shown()?.valueStatus).toBeUndefined();
  expect(host.querySelector<HTMLInputElement>('[data-rfm-control="literal"]')?.value).toBe('<div>Literal</div>');

  await render(<RichBox body="<section>Refused source</section>" />);
  expect(output()?.textContent).toBe('Value unavailable');
  expect(output()?.getAttribute('role')).toBe('alert');
  expect(output()?.getAttribute('aria-invalid')).toBe('true');
  expect(output()?.outerHTML).not.toContain('Refused source');
  expect(shown()).toMatchObject({ text: 'Value unavailable', value: null, valueStatus: 'unsupportedRichText' });
});

it('shows a rich-text datasheet column without retaining the source in the cell', async () => {
  const source = { id: 'notes', key: ['id'], fields: [{ name: 'id' }, { name: 'body' }] };
  const view = {
    id: 'notes', view: 'datasheet', window: 'page', source: { entity: source, updatable: false },
    permissions: { edits: false, additions: false, deletions: false },
  } satisfies FormDef;
  const readers = { notes: fixtureReader(source, [
    { id: 1, body: '<div>A<br><em>B</em></div>' },
    { id: 2, body: '<section>Refused cell source</section>' },
  ]) };
  const columns = [{ id: 'body', field: 'body', richText: true }];
  function Notes(): ReactElement {
    const store = useFormStore(view, readers);
    return <FormDatasheet store={store} width={3000} height={1800} columns={columns} />;
  }
  await render(<Notes />);
  const cells = [...host.querySelectorAll('td[data-rfm-control="body"]')];
  expect(cells.map(({ textContent }) => textContent)).toEqual(['A\r\nB', 'Value unavailable']);
  expect(cells[0]?.querySelector('em')).toBeNull();
  expect(cells[1]?.querySelector('[role="alert"]')?.textContent).toBe('Value unavailable');
  expect(cells.some((cell) => cell.hasAttribute('data-rfm-value'))).toBe(false);
  expect(host.innerHTML).not.toContain('Refused cell source');
});

function ProbedForm({ open }: { readonly open: FormOpen }): ReactElement {
  const store = useFormStore(def, readers, open);
  return <FormPage store={store} width={4200} detailHeight={300} insideHeight={450}
    footer={<FormSection kind="footer" height={300}>
      <FormOptionGroup id="choice" default={2} rect={[0, 0, 1500, 300]}>
        <FormOptionButton id="one" value={1} rect={rect} />
        <FormOptionButton id="two" value={2} rect={[1200, 0, 300, 240]} />
      </FormOptionGroup>
    </FormSection>}
    detail={<FormSection kind="detail" height={300}>
      <FormTextBox id="price" field="price" rect={rect} />
    </FormSection>}
  />;
}

it('omits forms on other pages and drives the rendered form, including its checked DOM value', async () => {
  enableProbe();
  expect(snapshot()).not.toHaveProperty('forms');
  await render(<FormWindows forms={[def]} initial={def.id}>{({ open }) => <ProbedForm open={open} />}</FormWindows>);
  const driver = globalThis.__rfmProbe?.forms;
  if (!driver) throw new Error('Form probe driver not installed');
  let instance = 0;
  await act(async () => {
    instance = driver.open(def.id, []);
    await Promise.resolve();
  });
  await act(async () => { await driver.goTo(def.id, 40, undefined, instance); });
  const active = host.querySelector(`[data-rfm-window-instance="${instance}"]`);
  const one = active?.querySelector<HTMLInputElement>('[data-rfm-control="one"]');
  if (!one) throw new Error('Option not mounted');
  one.checked = true;
  const form = snapshot().forms?.find((candidate) => candidate.instance === instance);
  expect(form).toMatchObject({ count: 50, position: 40, dirty: false, isNew: false });
  expect(form?.controls).toEqual(expect.arrayContaining([
    expect.objectContaining({ id: 'choice', value: '1', text: '1' }),
    expect.objectContaining({ id: 'price', record: 40, value: '3.1400', text: '3.1400' }),
  ]));
});

it('omits the total when no non-null field can be counted and still reads records', async () => {
  const count = vi.fn<RecordReader['count']>();
  const view = { ...def, view: 'single' } satisfies FormDef;
  const source = { lots: { ...readers.lots, count, countUnavailable: 'noNonNullCountField' } } as const;
  function UnknownCount(): ReactElement {
    const store = useFormStore(view, source);
    return <FormPage store={store} width={1800} detailHeight={300} navigationButtons
      detail={<FormSection kind="detail" height={300}><FormTextBox id="id" field="id" rect={rect} /></FormSection>} />;
  }
  await render(<UnknownCount />);
  expect(host.querySelector('[data-rfm-form]')?.getAttribute('data-rfm-count-unavailable')).toBe('noNonNullCountField');
  expect(host.querySelector('[data-rfm-form]')?.hasAttribute('data-rfm-count')).toBe(false);
  expect(host.querySelector('nav output')?.textContent).toBe('1');
  await act(() => {
    host.querySelector<HTMLButtonElement>('[aria-label="Next record"]')?.click();
    return Promise.resolve();
  });
  expect(host.querySelector('nav output')?.textContent).toBe('2');
  expect(host.querySelector<HTMLInputElement>('#id')?.value).toBe('2');
  expect(count).not.toHaveBeenCalled();
});

it('opens a larger frame without moving fixed or anchored controls', async () => {
  const single = { ...def, view: 'single' } satisfies FormDef;
  const available = [single];
  function Anchored({ open }: { readonly open: FormOpen }): ReactElement {
    const store = useFormStore(single, readers, open);
    return <FormPage store={store} width={3600} detailHeight={450}
      detail={<FormSection kind="detail" height={450}>
        <FormLabel id="fixed" caption="Fixed" rect={[150, 45, 600, 225]} />
        <FormLabel id="right" caption="Right" rect={[150, 45, 600, 225]} anchor={{ horizontal: 'right', vertical: 'bottom' }} />
        <FormLabel id="stretch" caption="Stretch" rect={[150, 45, 600, 225]} anchor={{ horizontal: 'both', vertical: 'both' }} />
      </FormSection>} />;
  }
  enableProbe();
  await render(<FormWindows forms={available} initial={single.id}>{({ open }) => <Anchored open={open} />}</FormWindows>);
  const driver = globalThis.__rfmProbe?.forms;
  if (!driver) throw new Error('Expected the form probe');
  let instance = 0;
  await act(() => {
    instance = driver.open(single.id, [], { sizes: { [single.id]: { width: 4500, height: 900 } } });
    return Promise.resolve();
  });
  const opened = host.querySelector<HTMLElement>(`[data-rfm-window-instance="${instance}"] [data-rfm-form]`);
  expect(opened?.style.width).toBe('300px');
  expect(opened?.style.height).toBe('60px');
  expect([...opened?.querySelectorAll('label') ?? []].map(({ style }) =>
    [style.left, style.top, style.width, style.height])).toEqual(Array.from({ length: 3 }, () => ['10px', '3px', '40px', '15px']));
  expect(host.querySelector<HTMLElement>('[data-rfm-window-instance="0"] [data-rfm-form]')?.style.width).toBe('240px');
});

function ContinuousForm(): ReactElement {
  const store = useFormStore(def, readers);
  return (
    <FormPage store={store} width={4200} insideHeight={450} detailHeight={300} navigationButtons
      detail={<FormSection kind="detail" height={300}>
        <FormTextBox id="price" field="price" rect={rect} />
        <FormComboBox id="part" field="part" rect={[1500, 0, 1200, 240]} list={lookup} readers={readers} />
      </FormSection>}
    />
  );
}

it('renders only the continuous viewport, reads one lookup for it, and uses the actual read-only inputs', async () => {
  readParts.mockClear();
  await render(<ContinuousForm />);
  const records = () => Array.from(host.querySelectorAll('[data-rfm-form-record]'), (node) => node.getAttribute('data-rfm-form-record'));
  expect(records()).toEqual(['1', '2']);
  const prices = [...host.querySelectorAll<HTMLInputElement>('[data-rfm-control="price"]')];
  expect(prices.map((input) => [input.value, input.readOnly])).toEqual([['3.1400', true], ['3.1400', true]]);
  const combos = [...host.querySelectorAll<HTMLInputElement>('[data-rfm-control="part"]')];
  expect(combos.map((input) => [input.value, input.readOnly])).toEqual([['Flange', true], ['Flange', true]]);
  expect(readParts).toHaveBeenCalledTimes(1);
  const scroll = host.querySelector<HTMLDivElement>('[data-rfm-form-scroll]');
  if (!scroll) throw new Error('Continuous form did not mount');
  await act(async () => {
    scroll.scrollTop = 660;
    scroll.dispatchEvent(new Event('scroll', { bubbles: true }));
    await Promise.resolve();
  });
  expect(records()).toEqual(['34', '35']);
  expect(readParts).toHaveBeenCalledTimes(1);
});

it('keeps unbound inputs editable and represents the selected option with a checked DOM radio', async () => {
  await render(
    <>
      <FormLabel id="prompt" for="notes" caption="Notes" rect={rect} />
      <FormTextBox id="notes" rect={[0, 240, 1200, 240]} />
      <FormOptionGroup id="choice" default={2} rect={[1500, 0, 1500, 900]}>
        <FormOptionButton id="one" value={1} rect={[0, 0, 240, 240]} />
        <FormOptionButton id="two" value={2} rect={[0, 300, 240, 240]} />
      </FormOptionGroup>
    </>,
  );
  const notes = host.querySelector<HTMLInputElement>('#notes');
  expect(notes?.readOnly).toBe(false);
  expect(notes?.labels?.[0]?.textContent).toBe('Notes');
  const checked = () => host.querySelector<HTMLInputElement>('#choice input:checked')?.value;
  expect(checked()).toBe('2');
  act(() => { host.querySelector<HTMLInputElement>('#one')?.click(); });
  expect(checked()).toBe('1');
});

it('shows datasheet cells in column order, retaining widths and text while paging to a selected record', async () => {
  const columns = [
    { id: 'id', field: 'id', tabIndex: 1, defaultWidth: 900 },
    { id: 'part', field: 'part', kind: 'comboBox', list: lookup, tabIndex: 0, width: 1200 },
    { id: 'hidden', field: 'price', order: 1, hidden: true },
    { id: 'price', field: 'price', order: 2, caption: 'Unit price', width: 1500 },
  ] satisfies readonly FormDatasheetColumn[];
  const sheet = { ...def, view: 'datasheet' } satisfies FormDef;
  function DatasheetForm(): ReactElement {
    const store = useFormStore(sheet, readers);
    return <FormPage store={store} width={3000} detailHeight={900} navigationButtons
      datasheet={<FormDatasheet store={store} columns={columns} width={3000} height={900} readers={readers} />}
    />;
  }
  await render(<DatasheetForm />);
  const records = () => Array.from(host.querySelectorAll('tbody tr'), (row) => row.getAttribute('data-rfm-form-record'));
  expect(records()).toEqual(['1', '2']);
  expect([...host.querySelectorAll('th')].map((cell) => cell.textContent)).toEqual(['Unit price', 'part', 'id']);
  expect([...host.querySelectorAll('col')].map((column) => column.style.width)).toEqual(['100px', '80px', '60px']);
  expect([...host.querySelectorAll('tbody tr:first-child td')].map((cell) => cell.textContent)).toEqual(['3.1400', 'Flange', '1']);
  const scroll = host.querySelector<HTMLDivElement>('[data-rfm-scroll]');
  if (!scroll) throw new Error('Datasheet scroll frame did not mount');
  await act(async () => {
    scroll.scrollTop = 660;
    scroll.dispatchEvent(new Event('scroll', { bubbles: true }));
    await Promise.resolve();
  });
  expect(records()).toEqual(['34', '35']);
  expect(host.querySelector('[data-rfm-position]')?.getAttribute('data-rfm-position')).toBe('1');
  await act(async () => {
    host.querySelector<HTMLButtonElement>('[aria-label="Last record"]')?.click();
    await Promise.resolve();
  });
  expect(records()).toEqual(['49', '50']);
  expect(host.querySelector('[data-rfm-current="true"] [data-rfm-field="id"]')?.textContent).toBe('50');
});

it('puts the last declared column first among equal datasheet tab indexes', async () => {
  const columns = [
    { id: 'first', field: 'id', tabIndex: 1 },
    { id: 'middle', field: 'id', tabIndex: 1 },
    { id: 'last', field: 'id', tabIndex: 1 },
    { id: 'zero', field: 'id', tabIndex: 0 },
  ] satisfies readonly FormDatasheetColumn[];
  const sheet = { ...def, view: 'datasheet' } satisfies FormDef;
  function DatasheetForm(): ReactElement {
    const store = useFormStore(sheet, readers);
    return <FormDatasheet store={store} columns={columns} width={3000} height={900} />;
  }
  await render(<DatasheetForm />);
  expect([...host.querySelectorAll('[data-rfm-datasheet-column]')]
    .map((cell) => cell.getAttribute('data-rfm-datasheet-column'))).toEqual(['zero', 'last', 'first', 'middle']);
});
