import { describe, expect, it } from 'vitest';

import { dashboardModule } from '../dashboard.js';
import { pageSpec, type AppDomain, type AppInput, type AppParameter, type DashboardModule, type FilterShown, type SheetModule, type ZoneRender } from '../input.js';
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
    version: 17,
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