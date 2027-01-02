import { describe, expect, it } from 'vitest';

import type { AppInput, ChartSpec, DashboardModule, MapSpec, SheetModule, ZoneRender } from '../input.js';
import type { SheetRendering } from '../select.js';
import { dashboardTest } from '../tests.js';

const none = { top: 0, right: 0, bottom: 0, left: 0 };

/** The generated test of a dashboard whose one zone is `content`, over a parameter captioned "Period". */
function generated(content: ZoneRender, sheets: readonly SheetModule[] = [], renderings: ReadonlyMap<string, SheetRendering> = new Map(), more: Partial<DashboardModule> = {}): string {
  const dashboard: DashboardModule = {
    id: 'db:Overview',
    name: 'Overview',
    component: 'Overview',
    file: 'src/dashboards/Overview.tsx',
    domId: 'overview',
    plan: { size: { width: 200, height: 100 } },
    zones: [{ zone: 'zone:1', domId: 'overview-1', rect: { x: 0, y: 0, width: 200, height: 100 }, frame: { margin: none, padding: none }, content }],
    ...more,
  };
  const input: AppInput = {
    version: 1,
    workbook: 'Orders.twbx',
    app: { title: 'Orders', package: 'orders', connector: 'orders', envPrefix: 'ORDERS' },
    dashboards: [dashboard],
    sheets,
    queries: [],
    inputs: [
      {
        key: 'period',
        input: {
          kind: 'parameter',
          id: 'parameter:Period',
          parameter: 'Period',
          caption: 'Period',
          valueType: 'string',
          domain: { kind: 'any' },
          default: { kind: 'string', value: 'Month' },
        },
      },
    ],
    diagnostics: [],
  };
  return dashboardTest(input, dashboard, renderings).code;
}

describe('the title a generated test expects of a parameter control', () => {
  // The dashboard module passes the control's own title when the workbook gives it one
  // (`dashboard.ts`), so the test must expect that title and not the parameter's caption.
  it('is the title the workbook gives the control', () => {
    expect(generated({ kind: 'parameterControl', input: 'period', mode: 'dropdown', title: 'Select Period:' })).toContain("['overview-1', 'parameter', 'Select Period:']");
  });

  it("is the parameter's caption when the control has no title of its own", () => {
    expect(generated({ kind: 'parameterControl', input: 'period', mode: 'dropdown' })).toContain("['overview-1', 'parameter', 'Period']");
  });

  it('is empty when the control hides its title', () => {
    expect(generated({ kind: 'parameterControl', input: 'period', mode: 'dropdown', title: 'Select Period:', untitled: true })).toContain("['overview-1', 'parameter', '']");
  });
});

describe('the zones a generated test expects at a parameter\'s values', () => {
  it('are those each value shows, with the saved value set back before anything is expected', () => {
    const control: ZoneRender = { kind: 'parameterControl', input: 'period', mode: 'dropdown' };
    const zone = (domId: string, shownBy?: string): DashboardModule['zones'][number] => ({
      zone: `zone:${domId}`,
      domId,
      rect: { x: 0, y: 0, width: 200, height: 100 },
      frame: { margin: none, padding: none },
      content: control,
      ...(shownBy === undefined ? {} : { shownBy }),
    });
    const follows = (value: string) => ({ input: 'period', values: [{ kind: 'string', value }] }) as const;
    const code = generated(control, [], new Map(), {
      zones: [zone('always'), zone('month', 'monthShown'), { ...zone('year', 'yearShown'), rect: { x: 5, y: 6, width: 70, height: 80 } }],
      toggles: [
        { name: 'monthShown', follows: follows('Month'), initiallyShown: true },
        { name: 'yearShown', follows: follows('Year'), initiallyShown: false },
      ],
    });
    expect(code).toMatch(/period\.set\('Year'\);[^]*period\.set\('Month'\);[^]*expect\(zones\)\.toEqual\(\['always', 'year'\]\);/u);
    expect(code.match(/shows the zones of Period/gu)).toHaveLength(1);
    // Of the zones shown then, the one that was closed at opening is also expected in its own box.
    expect(code).toMatch(/const boxes = [^\n]*\('\[data-rfm-zone="year"\]'\)[^\n]*\[style\.left, style\.top, style\.width, style\.height\][^\n]*\n[^\n]*period\.set\('Month'\);[^]*expect\(boxes\)\.toEqual\(\[\[5, 6, 70, 80\]\]\);/u);
  });

  it('are one case for each other value, without the zones of a closed button or of another parameter\'s other values', () => {
    const control: ZoneRender = { kind: 'parameterControl', input: 'period', mode: 'dropdown' };
    const zone = (domId: string, shownBy?: string): DashboardModule['zones'][number] => ({
      zone: `zone:${domId}`,
      domId,
      rect: { x: 0, y: 0, width: 200, height: 100 },
      frame: { margin: none, padding: none },
      content: control,
      ...(shownBy === undefined ? {} : { shownBy }),
    });
    const follows = (input: string, ...values: string[]) => ({ input, values: values.map((value) => ({ kind: 'string', value }) as const) });
    const code = generated(control, [], new Map(), {
      zones: [zone('month', 'monthShown'), zone('year', 'yearShown'), zone('note', 'yearShownToo'), zone('panel', 'panelShown'), zone('east', 'eastShown'), zone('west', 'westShown')],
      toggles: [
        { name: 'monthShown', follows: follows('period', 'Month'), initiallyShown: true },
        { name: 'yearShown', follows: follows('period', 'Year', 'Quarter'), initiallyShown: false },
        { name: 'yearShownToo', follows: follows('period', 'Year'), initiallyShown: false },
        { name: 'panelShown', button: 'menu', initiallyShown: false },
        { name: 'eastShown', follows: follows('region', 'East'), initiallyShown: true },
        { name: 'westShown', follows: follows('region', 'West'), initiallyShown: false },
      ],
    });
    const cases = [...code.matchAll(/period\.set\(('[^']*')\); \}\);\n {4}const zones[^]*?toEqual\(\[(.*?)\]\);/gu)].map(([, value, zones]) => [value, zones]);
    expect(cases).toEqual([["'Year'", "'year', 'note', 'east'"], ["'Quarter'", "'year', 'east'"]]);
  });
});

describe('the shelves a generated test expects of a map', () => {
  /** The generated test of a dashboard showing one map of two point layers, placed by `lat` and `lon`. */
  function mapTest(dualAxis?: MapSpec['dualAxis']): string {
    const chart: ChartSpec = {
      layers: [
        { planLayer: 0, mark: 'circle' },
        { planLayer: 1, mark: 'circle' },
      ],
      map: { kind: 'symbol', latitude: 'lat', longitude: 'lon', layers: [{ kind: 'symbol' }, { kind: 'symbol' }], ...(dualAxis === undefined ? {} : { dualAxis }) },
    };
    const sheet: SheetModule = { id: 'ws:Map', name: 'Map', component: 'Map', file: 'src/sheets/Map.tsx', domId: 'map', query: 'q:Map', plan: {}, chart };
    return generated({ kind: 'sheet', sheet: sheet.id }, [sheet], new Map([[sheet.id, { layer: 'grammar', chart }]]));
  }

  // The map's probe lists a coordinate on a dual axis once per axis (`describeMap`), as Tableau's
  // description does, so the test expects it twice on that shelf and once on the other.
  it('lists the coordinate of a dual axis twice', () => {
    const lat = "{ field: 'lat', kind: 'continuous' }";
    const lon = "{ field: 'lon', kind: 'continuous' }";
    expect(mapTest({ shelf: 'rows', synchronized: false })).toContain(`rows: [${lat}, ${lat}], columns: [${lon}]`);
    expect(mapTest({ shelf: 'columns', synchronized: true })).toContain(`rows: [${lat}], columns: [${lon}, ${lon}]`);
    expect(mapTest()).toContain(`rows: [${lat}], columns: [${lon}]`);
  });
});
