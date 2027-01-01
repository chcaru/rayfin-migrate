import { describe, expect, it } from 'vitest';

import { dashboardModule } from '../dashboard.js';
import { pageSpec, type AppDomain, type AppInput, type AppParameter, type DashboardModule, type FilterShown, type Literal, type PlanInput, type SheetModule, type ZoneRender } from '../input.js';
import { domainModule } from '../query.js';

type FilterControl = Extract<ZoneRender, { kind: 'filterControl' }>;

const none = { top: 0, right: 0, bottom: 0, left: 0 };

function emitted(content: ZoneRender, more: Partial<AppInput> = {}): string {
  const dashboard: DashboardModule = {
    id: 'db:Overview',
    name: 'Overview',
    component: 'Overview',
    file: 'src/dashboards/Overview.tsx',
    domId: 'overview',
    plan: { size: { width: 200, height: 100 } },
    zones: [{ zone: 'zone:1', domId: 'overview-1', rect: { x: 0, y: 0, width: 200, height: 100 }, frame: { margin: none, padding: none }, content }],
  };
  const input: AppInput = {
    version: 1,
    workbook: 'Orders.twbx',
    app: { title: 'Orders', package: 'orders', connector: 'orders', envPrefix: 'ORDERS' },
    dashboards: [dashboard],
    sheets: [],
    queries: [],
    diagnostics: [],
    ...more,
  };
  return dashboardModule(input, dashboard);
}

it('draws a named placeholder for an unknown zone kind', () => {
  const future = { kind: 'futureZone' } as unknown as ZoneRender;
  expect(emitted(future)).toContain('<Unsupported id="overview-1" label="Unsupported zone kind: futureZone" />');
});

it('writes an empty page without importing Zone', () => {
  const dashboard: DashboardModule = {
    id: 'db:Empty',
    name: 'Empty',
    component: 'Empty',
    file: 'dashboards/Empty',
    domId: 'empty',
    page: { kind: 'dashboard', size: { width: 200, height: 100 } },
    zones: [],
  };
  const input: AppInput = {
    version: 21,
    workbook: 'empty',
    app: { title: 'Empty', package: 'empty', connector: 'empty', envPrefix: 'EMPTY' },
    dashboards: [dashboard],
    sheets: [],
    queries: [],
    diagnostics: [],
  };
  const source = dashboardModule(input, dashboard);
  expect(source).toContain('<Dashboard id="empty" width={200} height={100}>');
  expect(source).not.toMatch(/\bZone\b/u);
});

it('places a sheet zone inside the state of its show/hide button', () => {
  const sheet: SheetModule = {
    id: 'ws:Details', domId: 'details', name: 'Details',
    component: 'Details', file: 'sheets/Details', query: 'details', plan: null,
  };
  const rect = { x: 0, y: 0, width: 20, height: 20 };
  const frame = { margin: none, padding: none };
  const dashboard: DashboardModule = {
    id: 'db:Example', name: 'Example', component: 'Example', file: 'dashboards/Example', domId: 'example',
    page: { kind: 'dashboard', size: { width: 200, height: 100 } },
    toggles: [{ name: 'panelShown', button: 'toggle-panel', initiallyShown: false }],
    zones: [
      { zone: 'zone:1', domId: 'toggle-panel', rect, frame, content: {
        kind: 'showHideButton', toggle: 'panelShown', whenHidden: {}, whenShown: {},
      } },
      { zone: 'zone:2', domId: 'panel-sheet', rect: { ...rect, x: 20 }, frame, shownBy: 'panelShown', content: { kind: 'sheet', sheet: sheet.id } },
    ],
  };
  const input: AppInput = {
    version: 23, workbook: 'Example', app: { title: 'Example', package: 'example', connector: 'example', envPrefix: 'EXAMPLE' },
    dashboards: [dashboard], sheets: [sheet], queries: [], diagnostics: [],
  };
  const source = dashboardModule(input, dashboard);
  expect(source).toContain('useState(false)');
  expect(source).toContain('<ShowHideButton id="toggle-panel" shown={panelShown} onToggle={setPanelShown}');
  expect(source).toMatch(/\{panelShown && <Zone id="panel-sheet"[^>]*>\n<Details \/>\n<\/Zone>\}/u);
  expect(source.match(/<Details \/>/gu)).toHaveLength(1);
});

it('reads the state of a zone that follows a parameter from its value, and keeps none of its own', () => {
  const zone = (domId: string, shownBy: string): DashboardModule['zones'][number] => ({
    zone: `zone:${domId}`,
    domId,
    rect: { x: 0, y: 0, width: 200, height: 100 },
    frame: { margin: none, padding: none },
    shownBy,
    content: { kind: 'futureZone' } as unknown as ZoneRender,
  });
  const text = (value: string) => ({ kind: 'string', value }) as const;
  const dashboard: DashboardModule = {
    id: 'db:Overview',
    name: 'Overview',
    component: 'Overview',
    file: 'src/dashboards/Overview.tsx',
    domId: 'overview',
    page: { kind: 'dashboard', size: { width: 200, height: 100 } },
    zones: [zone('month', 'monthShown'), zone('longer', 'longerShown')],
    toggles: [
      { name: 'monthShown', follows: { input: 'period', values: [text('Month')] }, initiallyShown: true },
      { name: 'longerShown', follows: { input: 'period', values: [text('Quarter'), text('Year')] }, initiallyShown: false },
    ],
  };
  const input: AppInput = {
    version: 1,
    workbook: 'Orders.twbx',
    app: { title: 'Orders', package: 'orders', connector: 'orders', envPrefix: 'ORDERS' },
    dashboards: [dashboard],
    sheets: [],
    queries: [],
    inputs: [{ key: 'period', input: { kind: 'parameter', id: 'parameter:Period', parameter: 'Period', caption: 'Period', valueType: 'string', domain: { kind: 'any' }, default: text('Month') } }],
    diagnostics: [],
  };
  const source = dashboardModule(input, dashboard);
  expect(source).toContain("const monthShown = oneOf(useInput(parameters.period)[0], ['Month']);");
  expect(source).toContain("const longerShown = oneOf(useInput(parameters.period)[0], ['Quarter', 'Year']);");
  expect(source).toContain('{longerShown && ');
  expect(source).not.toContain('useState');

  // A yes/no value and a whole number are written as such: `oneOf` compares without converting.
  const of = (valueType: 'boolean' | 'integer', values: readonly Literal[], saved: Literal): string => {
    const page: DashboardModule = { ...dashboard, zones: [zone('month', 'monthShown')], toggles: [{ name: 'monthShown', follows: { input: 'period', values: [...values] }, initiallyShown: true }] };
    const parameter: PlanInput = { kind: 'parameter', id: 'parameter:Period', parameter: 'Period', caption: 'Period', valueType, domain: { kind: 'any' }, default: saved };
    return dashboardModule({ ...input, dashboards: [page], inputs: [{ key: 'period', input: parameter }] }, page);
  };
  const yes = { kind: 'boolean', value: true } as const;
  const whole = (value: number) => ({ kind: 'integer', value }) as const;
  expect(of('boolean', [yes], yes)).toContain('oneOf(useInput(parameters.period)[0], [true]);');
  expect(of('integer', [whole(1), whole(3), whole(4)], whole(1))).toContain('oneOf(useInput(parameters.period)[0], [1, 3, 4]);');
});

it('says when a sheet is drawn if its marks only set parameters that keep their value and one of them decides it', () => {
  type Action = NonNullable<AppInput['actions']>[number];
  const text = (value: string) => ({ kind: 'string', value }) as const;
  const sets = (parameter: string, clearing: Extract<Action, { kind: 'parameter' }>['clearing'] = { kind: 'keep' }): Action =>
    ({ kind: 'parameter', id: parameter, caption: 'Set', export: `set_${parameter}`, sources: [{ sheet: 'ws:pill-a', field: 'f' }], parameter, combine: 'attr', clearing });
  const lights: Action = { kind: 'highlight', id: 'h', caption: 'Light', export: 'light', fields: ['F'], sources: [{ sheet: 'ws:pill-a' }], targets: [] };
  const zone = (sheet: string, shownBy?: string): DashboardModule['zones'][number] => ({
    zone: 'zone:1', domId: 'zone-1', rect: { x: 0, y: 0, width: 200, height: 100 }, frame: { margin: none, padding: none },
    content: { kind: 'sheet', sheet: `ws:${sheet}` }, ...(shownBy === undefined ? {} : { shownBy }),
  });
  /** The scope's opening tag when `pill-a` starts `actions` and is placed as `states` say, beside another sheet, which starts `others` and is placed by `state`. */
  const scope = (states: readonly (string | undefined)[], actions: readonly Action[], once = false, [state, ...others]: readonly [string?, ...Action[]] = []): string | undefined => {
    const page: DashboardModule = {
      id: 'db:Overview', name: 'Overview', component: 'Overview', file: 'src/dashboards/Overview.tsx', domId: 'overview',
      page: { kind: 'dashboard', size: { width: 200, height: 100 } },
      zones: [...states.map((state) => zone('pill-a', state)), zone('other', state)],
      toggles: [
        { name: 'monthShown', follows: { input: 'period', values: [text('Month')] }, initiallyShown: true },
        { name: 'longerShown', follows: { input: 'period', values: [text('Quarter'), text('Year')] }, initiallyShown: false },
        { name: 'eastShown', follows: { input: 'region', values: [text('East')] }, initiallyShown: false },
        { name: 'panelShown', button: 'zone:9', initiallyShown: false },
      ],
    };
    return /<SelectionScope.*>/u.exec(dashboardModule({
      version: 1, workbook: 'Orders.twbx', app: { title: 'Orders', package: 'orders', connector: 'orders', envPrefix: 'ORDERS' },
      dashboards: [page], queries: [], diagnostics: [], actions: [...actions, sets('elsewhere'), ...others],
      sheets: ['pill-a', 'other'].map((domId) => ({ id: `ws:${domId}`, domId, name: domId, component: 'Pill', file: `src/sheets/${domId}.tsx`, query: domId, plan: null })),
      inputs: ['period', 'region'].map((key) => ({ key, input: { kind: 'parameter', id: `parameter:${key}`, parameter: key, caption: key, valueType: 'string', domain: { kind: 'any' }, default: text('Month') } })),
      selections: [
        { sheet: 'ws:other', export: 'select_other', layerPanes: [0], actions: ['set_elsewhere', ...others.map((a) => a.export)] },
        { sheet: 'ws:pill-a', export: 'select_pill_a', layerPanes: [0], actions: actions.map((a) => a.export), ...(once ? { once } : {}) },
      ],
    }, page))?.[0];
  };
  const [month, longer, east] = ["oneOf(parameters.period.get(), ['Month'])", "oneOf(parameters.period.get(), ['Quarter', 'Year'])", "oneOf(parameters.region.get(), ['East'])"];
  const says = (test: string) => `<SelectionScope sheets={['pill-a', 'other']} shown={{ 'pill-a': () => ${test} }}>`;
  expect(scope(['monthShown'], [sets('period')])).toBe(says(month));
  expect(scope(['monthShown', 'longerShown'], [sets('period')])).toBe(says(`${month} || ${longer}`));
  expect(scope(['monthShown', 'eastShown'], [sets('period')])).toBe(says(`${month} || ${east}`));
  expect(scope(['monthShown'], [sets('period')], false, ['eastShown', sets('region')])).toBe(says(`${month}, other: () => ${east}`));

  const silent = "<SelectionScope sheets={['pill-a', 'other']}>";
  expect(scope(['monthShown', undefined], [sets('period')])).toBe(silent);
  expect(scope(['monthShown', 'panelShown'], [sets('period')])).toBe(silent);
  expect(scope(['monthShown'], [sets('region')])).toBe(silent);
  expect(scope(['monthShown'], [sets('period'), lights])).toBe(silent);
  expect(scope(['monthShown'], [sets('period', { kind: 'assign', value: text('Month') })])).toBe(silent);
  expect(scope(['monthShown'], [sets('period')], true)).toBe(silent);
});

const unwired = (mode: 'slider' | 'dropdown' | 'list', shown: FilterShown, multiple = false): FilterControl => ({
  kind: 'filterControl',
  title: 'Year of Order Date',
  mode,
  multiple,
  shown,
  search: false,
});

describe('a filter control the store does not hold', () => {
  it('emits search for a list or member slider, but not a numeric range', () => {
    const shown = { kind: 'members', members: ['2024'] } as const;
    const list = { ...unwired('list', shown), search: true };
    const slider = { ...unwired('slider', shown), search: true };
    const range = { ...unwired('slider', { kind: 'range', min: '1', max: '9.5' }), search: true };
    expect(emitted(list)).toMatch(/<SelectControl [^>]+ search(?: |\/>)/);
    expect(emitted(slider)).toMatch(/<SliderControl [^>]+ search(?: |\/>)/);
    expect(emitted(range)).not.toMatch(/<RangeControl [^>]*\bsearch\b/);
  });

  it('is a single-value slider over discrete members that shows what the saved state selects', () => {
    expect(emitted(unwired('slider', { kind: 'members', members: ['2024'] }))).toContain(
      '<SliderControl id="overview-1" kind="filter" title="Year of Order Date" min={0} max={0} value={0} format={() => \'2024\'} />',
    );
    expect(emitted(unwired('slider', { kind: 'all' }))).toContain("format={() => '(All)'}");
    expect(emitted(unwired('slider', { kind: 'range', min: 'January', max: 'March' }))).toContain("format={() => '(Multiple values)'}");
  });

  it('is a range slider when the saved range is numeric', () => {
    expect(emitted(unwired('slider', { kind: 'range', min: '1', max: '9.5' }))).toContain('<RangeControl id="overview-1" kind="filter" title="Year of Order Date" min={1} max={9.5} value={[1, 9.5]} />');
  });

  it('lists the two ends of a range of members, both selected', () => {
    expect(emitted(unwired('dropdown', { kind: 'range', min: 'January', max: 'March' }, true))).toContain(
      'options={textOptions([\'January\', \'March\'])} value={[\'January\', \'March\']}',
    );
  });

  it('formats month-and-year labels separately from the members they stand for', () => {
    const content = { ...unwired('dropdown', { kind: 'members', members: ['218412', '218501'] }, true), tableauId: '[ds].[my:Order Date:ok]' };
    expect(emitted(content)).toContain(
      "options={[{ value: '218412', label: formats.monthYearPart.format(218412) }, { value: '218501', label: formats.monthYearPart.format(218501) }]} value={['218412', '218501']}",
    );
  });

  it('writes a date part as its headers do', () => {
    const month = { ...unwired('slider', { kind: 'members', members: ['5'] }), tableauId: '[ds].[mn:Order Date:ok]' };
    expect(emitted(month)).toContain('format={() => formats.monthPart.format(5)}');
  });
});

const region = {
  key: 'region',
  input: {
    kind: 'filter',
    id: 'filter:region',
    caption: 'Region',
    shape: 'members',
    valueTypes: ['string'],
    source: { kind: 'control', filters: ['filter:region'], worksheets: ['ws:Sales'] },
    default: { kind: 'all' },
  },
} satisfies AppParameter;

const domain: AppDomain = {
  input: 'region',
  domain: 'database',
  form: 'database',
  query: {
    name: 'domain-sales-region',
    export: 'salesRegionDomain',
    sheet: 'ws:Sales',
    fields: [{ key: 'member', instance: 'none:Region:nk', tableauId: '[ds].[none:Region:nk]', column: 'Orders[Region]', type: 'string', role: 'dimension', title: 'Region' }],
    dax: 'EVALUATE SUMMARIZECOLUMNS ( Orders[Region] )',
  },
};

describe('a filter control of the store', () => {
  const wired = (withDomain: boolean): FilterControl => ({
    kind: 'filterControl',
    input: 'region',
    title: 'Region',
    mode: 'list',
    multiple: true,
    shown: { kind: 'all' },
    search: false,
    ...(withDomain ? { domain: domain.query.name } : {}),
  });

  it('scopes selections to worksheet zones and passes unplanned co-sources only on the dashboard', () => {
    const sheets: SheetModule[] = ['a', 'b', 'c', 'elsewhere'].map((domId) => ({
      id: `ws:${domId}`, domId, name: domId, component: domId.toUpperCase(), file: `sheets/${domId}`, query: domId, plan: null,
    }));
    const dashboard: DashboardModule = {
      id: 'db:Overview', name: 'Overview', component: 'Overview', file: 'dashboards/Overview', domId: 'overview',
      plan: { size: { width: 200, height: 100 } },
      coSources: [['a', 'b']],
      zones: sheets.slice(0, 3).map((sheet, i) => ({
        zone: `zone:${i}`, domId: `zone-${i}`, rect: { x: 0, y: 0, width: 200, height: 100 },
        frame: { margin: none, padding: none }, content: { kind: 'sheet', sheet: sheet.id },
      })),
    };
    const input: AppInput = {
      version: 1, workbook: 'Orders.twbx', app: { title: 'Orders', package: 'orders', connector: 'orders', envPrefix: 'ORDERS' },
      dashboards: [dashboard], sheets, queries: [], diagnostics: [],
      selections: ['a', 'b', 'elsewhere'].map((domId) => ({ sheet: `ws:${domId}`, export: `select_${domId}`, layerPanes: [0], actions: ['h'] })),
    };
    expect(dashboardModule(input, dashboard)).toContain("<SelectionScope sheets={['a', 'b', 'c']} coSources={[['a', 'b']]}>");
    expect(dashboardModule(input, { ...dashboard, plan: { size: pageSpec(dashboard).size, page: 'worksheet' }, zones: dashboard.zones.slice(0, 1) })).not.toContain('SelectionScope');
  });

  it('emits search only when requested', () => {
    const render = { ...wired(false), search: true };
    expect(emitted(render, { inputs: [region] })).toMatch(/<FilterControl [^>]+ search(?: |\/>)/);
    expect(emitted({ ...render, search: false }, { inputs: [region] })).not.toMatch(/<FilterControl [^>]*\bsearch\b/);
  });

  it('lists its members through the domain query it names', () => {
    const code = emitted(wired(true), { inputs: [region], domains: [domain] });
    expect(code).toContain("import { salesRegionDomain } from '../../queries/domain-sales-region';");
    expect(code).toContain('<FilterControl id="overview-1" filter={filters.region} mode="list" multiple domain={salesRegionDomain} />');
    expect(emitted(wired(false), { inputs: [region], domains: [domain] })).not.toContain('domain=');
  });

  it('a member-range control with a relevant domain carries relevant', () => {
    const shown = { kind: 'range', min: 'East', max: 'West' } as const;
    const range: AppParameter = {
      ...region,
      input: {
        ...region.input,
        shape: 'range',
        default: { kind: 'range', min: { kind: 'string', value: 'East' }, max: { kind: 'string', value: 'West' } },
      },
    };
    const render = { ...wired(true), mode: 'dropdown', shown } as const;
    const relevant: AppDomain = { ...domain, domain: 'relevant', form: 'rows' };
    const code = emitted(render, { inputs: [range], domains: [relevant] });
    expect(code).toMatch(/<FilterControl[^>]+ domain=\{salesRegionDomain\} relevant \/>/);
    expect(emitted(render, { inputs: [range], domains: [domain] })).not.toMatch(/<FilterControl[^>]*\brelevant\b/);
    expect(emitted(wired(true), { inputs: [region], domains: [relevant] })).toContain(
      '<FilterControl id="overview-1" filter={filters.region} mode="list" multiple domain={salesRegionDomain} />',
    );
  });

  it('passes the month-and-year formatter even when the filter has no domain query', () => {
    const code = emitted({ ...wired(false), tableauId: '[ds].[my:Order Date:ok]' }, { inputs: [region] });
    expect(code).toContain('format={formats.monthYearPart}');
  });

  it("has a domain module sent behind the sheets' queries", () => {
    const code = domainModule(domain, 'Sales');
    expect(code).toContain("name: 'domain-sales-region',");
    expect(code).toContain('background: true,');
    expect(code).toContain('every value of the field in the data source');
  });
});