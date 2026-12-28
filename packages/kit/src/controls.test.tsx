import { act, type ReactElement } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { FilterControl, NONE_LABEL, ParameterControl, RangeControl, SelectControl, displayValue, domainMembers, textOptions, useFilterLabel, useParameterLabel } from './controls.js';
import type { Literal } from './dax/contract.js';
import { Dashboard, Zone } from './layout.js';
import { formats } from './format.js';
import { disableProbe, enableProbe, snapshot, type ProbeControlContent } from './probe.js';
import { InputStore } from './state/inputs.js';
import { defineQuery, type TabularResult } from './query.js';
import { QueryProvider, type QueryExecutor } from './useQuery.js';

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean | undefined;
}
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
let store: InputStore;

beforeEach(() => {
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  store = new InputStore();
  enableProbe();
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  disableProbe();
});

function show(element: ReactElement): void {
  act(() =>
    root.render(
      <Dashboard id="d" width={400} height={300}>
        <Zone id="z" rect={[0, 0, 200, 120]}>
          {element}
        </Zone>
      </Dashboard>,
    ),
  );
}

function control(): ProbeControlContent {
  const found = snapshot().components.find((c) => c.kind === 'control');
  if (found?.kind !== 'control') throw new Error('no control reported');
  expect(found.zone).toBe('z');
  return found.content;
}

/** The guard's limits with no wait before a background call. */
const IMMEDIATE = { backgroundIdleMs: 0 };

const breakdown = () =>
  store.define('breakdown', {
    id: 'fld:Parameters/Parameter 1',
    caption: 'Breakdown',
    type: 'string',
    domain: { kind: 'list', values: ['Region', 'Segment'] },
    default: 'Region',
  });

describe('ParameterControl', () => {
  it("shows a number in the parameter's format, and no title when the zone hides it", () => {
    const year = store.define('year', {
      id: 'fld:Parameters/Year',
      caption: 'Year',
      type: 'integer',
      domain: { kind: 'list', values: [2023, 2024] },
      default: 2023,
      format: formats.wholeNumber,
    });
    show(<ParameterControl id="p" input={year} mode="dropdown" title="" />);
    expect(control()).toMatchObject({ title: '', shownValue: '2023' });
    expect(host.querySelector('[data-rfm-control]')?.textContent).toBe('20232024');
  });
  it('draws a drop-down of the domain under its aliases and sets the input', () => {
    const input = breakdown();
    show(<ParameterControl id="p" input={input} mode="dropdown" aliases={[['Segment', 'By segment']]} />);
    expect(control()).toEqual({ kind: 'parameter', title: 'Breakdown', mode: 'dropdown', multiple: false, shownValue: 'Region', members: [], readouts: [], search: false });
    const select = host.querySelector('select')!;
    expect([...select.options].map((o) => o.text)).toEqual(['Region', 'By segment']);
    act(() => {
      select.value = '1';
      select.dispatchEvent(new Event('change', { bubbles: true }));
    });
    expect(input.get()).toBe('Segment');
    expect(control().shownValue).toBe('By segment');
  });

  it('gives text the current value under its alias, and follows it', () => {
    const input = breakdown();
    function Title(): ReactElement {
      return <span>{`Sales by ${useParameterLabel(input, [['Segment', 'segment']])}`}</span>;
    }
    show(<Title />);
    expect(host.textContent).toBe('Sales by Region');
    act(() => input.set('Segment'));
    expect(host.textContent).toBe('Sales by segment');
  });

  it('draws a list of radio buttons with the value selected', () => {
    show(<ParameterControl id="p" input={breakdown()} mode="list" />);
    expect(control().members).toEqual([
      { label: 'Region', selected: true },
      { label: 'Segment', selected: false },
    ]);
    expect(host.querySelectorAll('input[type=radio]')).toHaveLength(2);
  });

  it('reaches the rendered-view evidence as Tableau\'s control shape', () => {
    show(<ParameterControl id="p" input={breakdown()} mode="list" />);
    expect(globalThis.__rfmProbe?.evidence('body').controls).toEqual([
      {
        zone: 'z',
        kind: 'parameter',
        title: 'Breakdown',
        mode: 'list',
        multiple: false,
        shownValue: null,
        members: [
          { label: 'Region', selected: true },
          { label: 'Segment', selected: false },
        ],
        membersComplete: true,
        readouts: [],
        search: false,
        classes: [],
      },
    ]);
  });

  it('draws a slider over a range with the value as Tableau formats it', () => {
    const input = store.define('top', {
      id: 'fld:Parameters/Top',
      caption: 'Top N',
      type: 'integer',
      domain: { kind: 'range', min: 1000, max: 5000, step: 1000 },
      default: 2000,
    });
    show(<ParameterControl id="p" input={input} mode="slider" />);
    expect(control().readouts).toEqual(['2,000']);
    const slider = host.querySelector<HTMLInputElement>('input[type=range]')!;
    expect([slider.min, slider.max, slider.step, slider.value]).toEqual(['1000', '5000', '1000', '2000']);
  });

  it('refuses a typed value outside the domain and keeps it for correcting', () => {
    const input = store.define('rate', { id: 'fld:Parameters/Rate', caption: 'Rate', type: 'real', domain: { kind: 'range', min: 0, max: 1 }, default: 0.5 });
    show(<ParameterControl id="p" input={input} mode="typeIn" />);
    const box = host.querySelector<HTMLInputElement>('input')!;
    const type = (text: string): void =>
      act(() => {
        // React tracks the value it last set; assigning through the prototype makes the change visible to it.
        Reflect.set(HTMLInputElement.prototype, 'value', text, box);
        box.dispatchEvent(new Event('input', { bubbles: true }));
        box.dispatchEvent(new FocusEvent('focusout', { bubbles: true }));
      });
    type('7');
    expect(input.get()).toBe(0.5);
    expect(box.getAttribute('aria-invalid')).toBe('true');
    expect(control().shownValue).toBe('7');
    type('0.25');
    expect(input.get()).toBe(0.25);
    expect(box.getAttribute('aria-invalid')).toBe('false');
  });
});

describe('filter controls', () => {
  const s = (value: string): Literal => ({ kind: 'string', value });

  it('shows a newly ticked member after the saved members in a title', () => {
    const filter = store.defineFilter('region', {
      id: 'control:region',
      caption: 'Region',
      shape: 'members',
      valueTypes: ['string'],
      source: { kind: 'control' },
      default: { kind: 'in', values: [...'ABCDE'].map(s) },
    });
    function Title(): ReactElement {
      return <span data-title>{useFilterLabel(filter)}</span>;
    }
    show(<><Title /><FilterControl id="f" filter={filter} mode="list" multiple /></>);
    const click = (member: string) => {
      const box = [...host.querySelectorAll('label')].find((label) => label.textContent === member)?.querySelector('input');
      if (box === undefined || box === null) throw new Error(`no checkbox for ${member}`);
      act(() => box.click());
    };
    const title = () => host.querySelector('[data-title]')?.textContent;
    click('A');
    click('B');
    click('D');
    expect(title()).toBe('C & E');
    click('B');
    expect(title()).toBe('C, E, B');
    click('A');
    expect(title()).toBe('B, C, E and 1 more');
  });

  it('draws the saved selection and follows the filter as a title changes', () => {
    const member = (value: number): Literal => ({ kind: 'integer', value });
    // The text `2020` has an alias; the number does not.
    const aliases = [[s('2020'), 'Text'] as const, ...[...'ABCDE'].map((label, i) => [member(i + 1), label] as const)];
    const filter = store.defineFilter('year', {
      id: 'control:year',
      caption: 'Year',
      shape: 'members',
      valueTypes: ['integer'],
      source: { kind: 'control' },
      default: { kind: 'in', values: [member(1)] },
    });
    function Title(): ReactElement {
      return <span>{`Year: ${useFilterLabel(filter, aliases)}`}</span>;
    }
    show(<Title />);
    expect(host.textContent).toBe('Year: A');
    const changing: [Parameters<typeof filter.set>[0], string][] = [
      [{ kind: 'all' }, 'All'],
      [{ kind: 'empty' }, 'None'],
      [{ kind: 'in', values: [member(2020)] }, '2020'],
      [{ kind: 'in', values: [member(2)] }, 'B'],
      [{ kind: 'in', values: [member(1), member(2)] }, 'A & B'],
      [{ kind: 'in', values: [member(1), member(2), member(3)] }, 'A, B, C'],
      [{ kind: 'in', values: [1, 2, 3, 4].map(member) }, 'A, B, C and 1 more'],
      [{ kind: 'in', values: [1, 2, 3, 4, 5].map(member) }, 'A, B, C and 2 more'],
      [{ kind: 'in', values: [{ kind: 'null' }] }, 'Null'],
      [{ kind: 'notIn', values: [member(1)] }, ''],
    ];
    for (const [state, text] of changing) {
      act(() => filter.set(state));
      expect(host.textContent).toBe(`Year: ${text}`);
    }
  });

  const searchFilter = () => store.defineFilter('region', {
    id: 'control:region',
    caption: 'Region',
    shape: 'members',
    valueTypes: ['string'],
    source: { kind: 'control' },
    default: { kind: 'in', values: [s('East'), s('North'), s('Northeast')] },
  });

  function typeSearch(box: HTMLInputElement, text: string): void {
    act(() => {
      Reflect.set(HTMLInputElement.prototype, 'value', text, box);
      box.dispatchEvent(new Event('input', { bubbles: true }));
    });
  }

  function searchMembers(text: string): HTMLInputElement {
    const button = host.querySelector<HTMLButtonElement>('button[aria-label="Search"]');
    expect(button).not.toBeNull();
    act(() => button!.click());
    const box = host.querySelector<HTMLInputElement>('input[type=search]')!;
    typeSearch(box, text);
    return box;
  }

  it('a filter list with search filters its rows and reports search', () => {
    const filter = searchFilter();
    const props = { search: true };
    show(<FilterControl id="f" filter={filter} mode="list" multiple {...props} />);
    expect(control().search).toBe(true);
    expect(host.querySelector('input[type=search]')).toBeNull();
    const box = searchMembers('eAsT');
    const labels = [...host.querySelectorAll('label')];
    expect(labels.map((label) => label.textContent)).toEqual(['(All)', 'East', 'Northeast']);
    expect(control().members.map((m) => m.label)).toEqual(['(All)', 'East', 'North', 'Northeast']);
    act(() => labels[1]!.querySelector('input')!.click());
    expect(filter.get()).toEqual({ kind: 'in', values: [s('North'), s('Northeast')] });
    typeSearch(box, 'no match');
    expect([...host.querySelectorAll('label')].map((label) => label.textContent)).toEqual(['(All)']);
    expect(filter.get()).toEqual({ kind: 'in', values: [s('North'), s('Northeast')] });
    act(() => host.querySelector<HTMLButtonElement>('button[aria-label="Search"]')!.click());
    expect(host.querySelector('input[type=search]')).toBeNull();
    expect([...host.querySelectorAll('label')].map((label) => label.textContent)).toEqual(['(All)', 'East', 'North', 'Northeast']);
  });

  it('a filter list without search reports none', () => {
    show(<FilterControl id="f" filter={searchFilter()} mode="list" />);
    expect(host.querySelector('button[aria-label="Search"]')).toBeNull();
    expect(control().search).toBe(false);
  });

  it('a members slider with search moves to the first match on Enter', () => {
    const filter = searchFilter();
    const props = { search: true };
    show(<FilterControl id="f" filter={filter} mode="slider" {...props} />);
    expect(control().search).toBe(true);
    const box = searchMembers(' ');
    const enter = (): void => {
      act(() => { box.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, key: 'Enter' })); });
    };
    enter();
    expect(filter.get()).toEqual(filter.default);
    typeSearch(box, 'no match');
    enter();
    expect(filter.get()).toEqual(filter.default);
    typeSearch(box, 'nOrTh');
    enter();
    expect(filter.get()).toEqual({ kind: 'in', values: [s('North')] });
    expect(control().readouts).toEqual(['North']);
  });

  it('uses the given Measure Names order and emits only domain-ordered selections', () => {
    const filter = store.defineFilter('measures', {
      id: 'control:measures',
      caption: 'Measure Names',
      shape: 'members',
      valueTypes: ['string'],
      source: { kind: 'control' },
      default: { kind: 'notIn', values: [s('c'), s('z')] },
    });
    const set = vi.fn(filter.set);
    const input = { ...filter, set };
    const members = [
      { value: 'z', label: 'Second' },
      { value: 'a', label: 'Third' },
      { value: 'c', label: 'First' },
    ];
    const domain = defineQuery({ name: 'domain', text: 'EVALUATE ROW("member", "not a measure")', fields: { member: { column: '[member]', type: 'string' } } });
    const bind = vi.fn(() => domain.bind(undefined));
    const props = { id: 'f', filter: input, members, domain: { ...domain, bind }, format: formats.wholeNumber };
    const executor: QueryExecutor = () => Promise.resolve({ columns: [], rows: [] });
    show(<QueryProvider executor={executor}><FilterControl {...props} mode="list" multiple /></QueryProvider>);
    expect(control().members.map((m) => m.label)).toEqual(['(All)', 'Second', 'Third', 'First']);
    expect(control().members.map((m) => m.selected)).toEqual([false, false, true, false]);
    const click = (row: number) => act(() => host.querySelectorAll('input')[row]!.click());
    click(1);
    expect(set).toHaveBeenLastCalledWith({ kind: 'in', values: [s('z'), s('a')] });
    click(3);
    expect(set).toHaveBeenLastCalledWith({ kind: 'all' });
    click(3);
    click(2);
    click(1);
    expect(set).toHaveBeenLastCalledWith({ kind: 'empty' });
    show(<QueryProvider executor={executor}><FilterControl {...props} mode="dropdown" /></QueryProvider>);
    expect(control().shownValue).toBe(NONE_LABEL);
    expect(bind).not.toHaveBeenCalled();
  });

  it('list the members the saved state names and set the filter', () => {
    const region = store.defineFilter('region', {
      id: 'control:region',
      caption: 'Region',
      shape: 'members',
      valueTypes: ['string'],
      source: { kind: 'control' },
      default: { kind: 'in', values: [s('East'), s('West')] },
    });
    show(<FilterControl id="f" filter={region} mode="list" multiple />);
    expect(control()).toMatchObject({
      kind: 'filter',
      title: 'Region',
      members: [
        { label: '(All)', selected: false },
        { label: 'East', selected: true },
        { label: 'West', selected: true },
      ],
    });
    const [all, east] = [...host.querySelectorAll('input')];
    act(() => east!.click());
    expect(region.get()).toEqual({ kind: 'in', values: [s('West')] });
    act(() => all!.click());
    expect(region.get()).toEqual({ kind: 'all' });
    expect(control().members.map((m) => m.selected)).toEqual([true, true, true]);
  });

  it('a multi-select filter list on (All) checks every member', () => {
    show(<SelectControl id="f" kind="filter" mode="list" multiple options={textOptions(['East', 'West'])} value={null} />);
    expect([...host.querySelectorAll<HTMLInputElement>('input[type=checkbox]')].map((row) => row.checked)).toEqual([true, true, true]);
    expect(control().members).toEqual([
      { label: '(All)', selected: true },
      { label: 'East', selected: true },
      { label: 'West', selected: true },
    ]);
  });

  it('a single-select filter list on (All) checks only (All)', () => {
    show(<SelectControl id="f" kind="filter" mode="list" options={textOptions(['East', 'West'])} value={null} />);
    expect([...host.querySelectorAll<HTMLInputElement>('input[type=radio]')].map((row) => row.checked)).toEqual([true, false, false]);
    expect(control().members).toEqual([
      { label: '(All)', selected: true },
      { label: 'East', selected: false },
      { label: 'West', selected: false },
    ]);
  });

  it('unchecking a member from (All) keeps the others', () => {
    let changed: readonly string[] | null | undefined;
    show(
      <SelectControl
        id="f"
        kind="filter"
        mode="list"
        multiple
        options={textOptions(['East', 'North', 'West'])}
        value={null}
        onChange={(value) => { changed = value; }}
      />,
    );
    const east = host.querySelectorAll<HTMLInputElement>('input[type=checkbox]')[1]!;
    act(() => east.click());
    expect(changed).toEqual(['North', 'West']);
  });

  it('shows month-and-year labels without changing the selected integer keys', () => {
    const months = store.defineFilter('months', {
      id: 'control:months',
      caption: 'Month / Year',
      shape: 'members',
      valueTypes: ['integer'],
      source: { kind: 'control' },
      default: { kind: 'in', values: [{ kind: 'integer', value: 218412 }, { kind: 'integer', value: 218501 }, { kind: 'null' }] },
    });
    show(<FilterControl id="f" filter={months} mode="list" multiple format={formats.monthYearPart} />);
    expect(control().members.map((m) => m.label)).toEqual(['(All)', 'December 2184', 'January 2185', 'Null']);
    act(() => host.querySelectorAll('input')[1]!.click());
    expect(months.get()).toEqual({ kind: 'in', values: [{ kind: 'integer', value: 218501 }, { kind: 'null' }] });
  });

  it('list the members their domain query lists, in its order, then any the saved state names that it lacks', async () => {
    const region = store.defineFilter('region', {
      id: 'control:region',
      caption: 'Region',
      shape: 'members',
      valueTypes: ['string'],
      source: { kind: 'control' },
      default: { kind: 'in', values: [s('West'), s('North')] },
    });
    const domain = defineQuery({ name: 'domain-region', text: 'EVALUATE {}', fields: { member: { column: '[Region]', type: 'string' } }, background: true });
    const answer = (rows: unknown[][]): QueryExecutor => () => Promise.resolve({ columns: [{ name: '[Region]' }], rows } as TabularResult);
    const listed = async (executor: QueryExecutor): Promise<string[]> => {
      show(
        <QueryProvider executor={executor} limits={IMMEDIATE}>
          <FilterControl id="f" filter={region} mode="list" multiple domain={domain} />
        </QueryProvider>,
      );
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 20));
      });
      return control().members.map((m) => `${m.label}${m.selected ? '*' : ''}`);
    };
    expect(await listed(answer([[null], ['east'], ['East'], ['East'], ['West']]))).toEqual(['(All)', 'Null', 'east', 'East', 'West*', 'North*']);
    act(() => host.querySelectorAll('input')[5]!.click());
    expect(region.get()).toEqual({ kind: 'in', values: [s('West')] });
    act(() => root.render(<></>));
    expect(await listed(() => Promise.reject(new Error('down')))).toEqual(['(All)', 'West*', 'North']);
    act(() => root.render(<></>));
    expect(await listed(answer([]))).toEqual(['(All)', 'West*', 'North']);
  });

  it('take a domain row of the wrong type as no domain', () => {
    expect(domainMembers('integer', [{ member: null }, { member: 1 }, { member: 3 }, { member: 1 }])).toEqual([{ kind: 'null' }, { kind: 'integer', value: 1 }, { kind: 'integer', value: 3 }]);
    expect(domainMembers('boolean', [{ member: 'false' }, { member: 'True' }])).toEqual([{ kind: 'boolean', value: false }, { kind: 'boolean', value: true }]);
    expect(domainMembers('date', [{ member: new Date('2024-02-01T00:00:00Z') }])).toEqual([{ kind: 'date', value: '2024-02-01' }]);
    expect(domainMembers('integer', [{ member: 'x' }])).toBeUndefined();
  });

  it('keep a saved exclusion an exclusion', () => {
    const region = store.defineFilter('region', {
      id: 'control:region',
      caption: 'Region',
      shape: 'members',
      valueTypes: ['string'],
      source: { kind: 'control' },
      default: { kind: 'notIn', values: [s('North')] },
    });
    show(<FilterControl id="f" filter={region} mode="list" multiple />);
    expect(control().members).toEqual([
      { label: '(All)', selected: false },
      { label: 'North', selected: false },
    ]);
    act(() => host.querySelectorAll('input')[1]!.click());
    expect(region.get()).toEqual({ kind: 'all' });
  });

  it('draw a range over the saved bounds and set it', () => {
    const day = store.defineFilter('day', {
      id: 'control:day',
      caption: 'Order Date',
      shape: 'range',
      valueTypes: ['date'],
      source: { kind: 'control' },
      default: { kind: 'range', min: { kind: 'date', value: '2024-01-01' }, max: { kind: 'date', value: '2024-01-31' } },
    });
    show(<FilterControl id="f" filter={day} mode="slider" />);
    expect(control().readouts).toEqual(['1/1/2024', '1/31/2024']);
    const [from] = [...host.querySelectorAll<HTMLInputElement>('input[type=range]')];
    act(() => {
      Reflect.set(HTMLInputElement.prototype, 'value', String(Number(from!.min) + 9), from);
      from!.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(day.get()).toEqual({ kind: 'range', min: { kind: 'date', value: '2024-01-10' }, max: { kind: 'date', value: '2024-01-31' } });
  });

  it("write a measure's range with no format in the automatic format of its extent", () => {
    const measure = (key: string, type: 'real' | 'integer', min: Literal, max: Literal) =>
      store.defineFilter(key, { id: `control:${key}`, caption: key, shape: 'measureRange', valueTypes: [type], source: { kind: 'control' }, default: { kind: 'range', min, max } });
    const narrow = measure('narrow', 'real', { kind: 'real', value: '117.40705350938151' }, { kind: 'real', value: '125.03958828186856' });
    const whole = measure('whole', 'real', { kind: 'real', value: '1.0' }, { kind: 'real', value: '987.0' });
    const counted = measure('counted', 'integer', { kind: 'integer', value: 32 }, { kind: 'integer', value: 222653 });
    show(
      <>
        <FilterControl id="a" filter={narrow} mode="slider" />
        <FilterControl id="b" filter={whole} mode="slider" />
        <FilterControl id="c" filter={counted} mode="slider" />
      </>,
    );
    expect(snapshot().components.map((c) => (c.content as ProbeControlContent).readouts)).toEqual([
      ['117.407', '125.040'],
      ['1.0', '987.0'],
      ['32', '222,653'],
    ]);
  });

  it('show a saved state without acting', () => {
    show(<SelectControl id="f" kind="filter" title="Region" mode="list" multiple options={textOptions(['East', 'West'])} value={['West']} />);
    expect(control()).toMatchObject({
      kind: 'filter',
      multiple: true,
      members: [
        { label: '(All)', selected: false },
        { label: 'East', selected: false },
        { label: 'West', selected: true },
      ],
    });
    expect([...host.querySelectorAll('input')].every((i) => i.disabled)).toBe(true);
  });

  it('show every value of a drop-down as (All) and a range by both bounds', () => {
    show(
      <>
        <SelectControl id="a" kind="filter" mode="dropdown" multiple options={[]} value={null} />
        <RangeControl id="b" kind="filter" min={0} max={10} value={[2, 8]} />
      </>,
    );
    const [a, b] = snapshot().components.map((c) => c.content as ProbeControlContent);
    expect(a!.shownValue).toBe('(All)');
    expect(b!.readouts).toEqual(['2', '8']);
  });

  it('show no value chosen as (None), with every member of a list unticked', () => {
    show(
      <>
        <SelectControl id="a" kind="filter" mode="dropdown" multiple options={textOptions(['First', 'Second'])} value={[]} />
        <SelectControl id="b" kind="filter" mode="list" multiple options={textOptions(['First', 'Second'])} value={[]} />
      </>,
    );
    const [a, b] = snapshot().components.map((c) => c.content as ProbeControlContent);
    expect(a!.shownValue).toBe(NONE_LABEL);
    expect(host.querySelector('select')!.selectedOptions[0]!.text).toBe('(None)');
    expect(b!.members).toEqual([
      { label: '(All)', selected: false },
      { label: 'First', selected: false },
      { label: 'Second', selected: false },
    ]);
    const measures = store.defineFilter('measures', {
      id: 'control:measures',
      caption: 'Measure Names',
      shape: 'members',
      valueTypes: ['string'],
      source: { kind: 'control' },
      default: { kind: 'empty' },
    });
    show(<FilterControl id="f" filter={measures} mode="dropdown" multiple />);
    expect(control().shownValue).toBe(NONE_LABEL);
  });
});

describe('a range of members', () => {
  const s = (value: string): Literal => ({ kind: 'string', value });
  const range = (min = 'B', max = 'D') =>
    store.defineFilter('region', {
      id: 'control:region',
      caption: 'Region',
      shape: 'range',
      valueTypes: ['string'],
      source: { kind: 'control' },
      default: { kind: 'range', min: s(min), max: s(max) },
    });
  const domain = defineQuery({ name: 'domain-region', text: 'EVALUATE {}', fields: { member: { column: '[Region]', type: 'string' } }, background: true });

  const listed = async (
    filter: ReturnType<typeof range>,
    props: { mode: 'dropdown' | 'list'; relevant?: boolean },
    members: readonly (string | null)[] = [null, 'A', 'B', 'C', 'D'],
  ): Promise<void> => {
    const executor: QueryExecutor = () => Promise.resolve({ columns: [{ name: '[Region]' }], rows: members.map((member) => [member]) });
    show(
      <QueryProvider executor={executor} limits={IMMEDIATE}>
        <FilterControl id="f" filter={filter} multiple domain={domain} {...props} />
      </QueryProvider>,
    );
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20));
    });
  };

  const selected = (): string[] => control().members.filter((m) => m.selected).map((m) => m.label);
  const toggle = (label: string): void => {
    const row = [...host.querySelectorAll('label')].find((item) => item.textContent === label);
    const checkbox = row?.querySelector('input[type=checkbox]');
    if (!(checkbox instanceof HTMLInputElement)) throw new Error(`no checkbox for ${label}`);
    act(() => checkbox.click());
  };
  const note = (): string | undefined => host.querySelector('[role=status]')?.textContent ?? undefined;

  it('draws a range of members in drop-down mode as a drop-down that keeps the members between its bounds', async () => {
    await listed(range(), { mode: 'dropdown' });
    expect(control()).toMatchObject({ mode: 'dropdown', multiple: true, shownValue: '(Multiple values)' });
    const select = host.querySelector('select')!;
    expect([...select.options].map((option) => option.text)).toEqual(['(All)', '(Multiple values)', 'Null', 'A', 'B', 'C', 'D']);
  });

  it('reads (All) when the range keeps every member it lists', async () => {
    await listed(range('A'), { mode: 'dropdown' }, ['A', 'B', 'C', 'D']);
    expect(control()).toMatchObject({ mode: 'dropdown', shownValue: '(All)' });
  });

  it('shows the saved bounds rather than (All) when the domain has no rows', async () => {
    await listed(range(), { mode: 'dropdown' }, []);
    expect(control()).toMatchObject({ mode: 'dropdown', shownValue: '(Multiple values)' });
    const select = host.querySelector('select')!;
    expect([...select.options].map((option) => option.text)).toEqual(['(All)', '(Multiple values)', 'B', 'D']);
  });

  it('reads (All) when the domain is covered including Null', async () => {
    const filter = range();
    filter.set({ kind: 'range', min: s('B'), max: s('D'), keepNull: true });
    await listed(filter, { mode: 'dropdown' }, [null, 'B', 'C', 'D']);
    expect(control()).toMatchObject({ mode: 'dropdown', shownValue: '(All)' });
  });

  it('does not read (All) when Null is the only listed member outside the range', async () => {
    await listed(range(), { mode: 'dropdown' }, [null, 'B', 'C', 'D']);
    expect(control()).toMatchObject({ mode: 'dropdown', shownValue: '(Multiple values)' });
  });

  it('leaves null out of a range unless the range keeps null', async () => {
    const filter = range();
    await listed(filter, { mode: 'list' });
    expect(selected()).toEqual(['B', 'C', 'D']);
    toggle('Null');
    expect(filter.get()).toEqual({ kind: 'range', min: s('B'), max: s('D'), keepNull: true });
    expect(selected()).toEqual(['Null', 'B', 'C', 'D']);
  });

  it('writes a run of members as a range, and refuses a choice with a gap', async () => {
    const filter = range();
    await listed(filter, { mode: 'list' });
    toggle('D');
    expect(filter.get()).toEqual({ kind: 'range', min: s('B'), max: s('C') });
    toggle('A');
    const kept = filter.get();
    toggle('B');
    expect(filter.get()).toBe(kept);
    expect(selected()).toEqual(['A', 'B', 'C']);
    expect(note()).toBe('Only consecutive members can be chosen here; the choice was not applied.');
    act(() => filter.set({ kind: 'empty' }));
    expect(note()).toBeUndefined();
  });

  it('a relevant control writes only all, nothing or null', async () => {
    const filter = range();
    await listed(filter, { mode: 'list', relevant: true });
    const kept = filter.get();
    toggle('D');
    expect(filter.get()).toBe(kept);
    expect(selected()).toEqual(['B', 'C', 'D']);
    expect(note()).toBe('Only (All), none or Null can be chosen here; the choice was not applied.');
    toggle('(All)');
    expect(filter.get()).toEqual({ kind: 'all' });
    expect(note()).toBeUndefined();
    act(() => filter.set({ kind: 'range', min: s('B'), max: s('B') }));
    toggle('B');
    expect(filter.get()).toEqual({ kind: 'empty' });
    toggle('Null');
    expect(filter.get()).toEqual({ kind: 'in', values: [{ kind: 'null' }] });
    expect(selected()).toEqual(['Null']);
  });

  it('draws a range of members in list mode as a check list', async () => {
    await listed(range(), { mode: 'list' });
    expect(control()).toMatchObject({
      mode: 'list',
      multiple: true,
      members: [
        { label: '(All)', selected: false },
        { label: 'Null', selected: false },
        { label: 'A', selected: false },
        { label: 'B', selected: true },
        { label: 'C', selected: true },
        { label: 'D', selected: true },
      ],
    });
  });

  it('refuses consecutive members whose bounds the store cannot hold', async () => {
    const filter = range('Bear', 'Bear');
    await listed(filter, { mode: 'list' }, [null, 'aardvark', 'Bear', 'Zoo']);
    const kept = filter.get();
    toggle('aardvark');
    expect(filter.get()).toBe(kept);
    expect(selected()).toEqual(['Bear']);
    expect(note()).toBe('These members cannot be chosen together here; the choice was not applied.');
  });

  it('refuses a run whose bounds also keep a member outside the run in byte order', async () => {
    const filter = range('Bear', 'Bear');
    await listed(filter, { mode: 'list' }, ['apple', 'Bear', 'cherry']);
    const kept = filter.get();
    toggle('apple');
    expect(filter.get()).toBe(kept);
    expect(note()).toBe('These members cannot be chosen together here; the choice was not applied.');
    toggle('cherry');
    expect(filter.get()).toBe(kept);
    expect(note()).toBe('These members cannot be chosen together here; the choice was not applied.');
    toggle('Bear');
    toggle('cherry');
    expect(filter.get()).toEqual({ kind: 'range', min: s('cherry'), max: s('cherry') });
    expect(note()).toBeUndefined();
  });

  it('lets a saved bound be chosen before the domain answers or when it is missing from the domain', async () => {
    const filter = range();
    show(<FilterControl id="f" filter={filter} multiple mode="dropdown" />);
    const select = host.querySelector('select')!;
    expect([...select.options].map((option) => option.text)).toEqual(['(All)', '(Multiple values)', 'B', 'D']);
    act(() => {
      select.value = '0';
      select.dispatchEvent(new Event('change', { bubbles: true }));
    });
    expect(filter.get()).toEqual({ kind: 'range', min: s('B'), max: s('B') });
    await listed(filter, { mode: 'list' }, [null, 'A', 'C', 'D']);
    expect(control().members.map((m) => m.label)).toEqual(['(All)', 'Null', 'A', 'B', 'C', 'D']);
    toggle('C');
    expect(filter.get()).toEqual({ kind: 'range', min: s('B'), max: s('C') });
  });
});

describe('displayValue', () => {
  it('formats as Tableau shows values by default', () => {
    expect([displayValue(1234.5), displayValue('2024-03-05'), displayValue('2024-03-05T13:04:00'), displayValue(true)]).toEqual([
      '1,234.5',
      '3/5/2024',
      '3/5/2024 1:04:00 PM',
      'True',
    ]);
  });
});
