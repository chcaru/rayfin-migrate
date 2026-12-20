import { describe, expect, it } from 'vitest';

import type { AppInput, ChartSpec, DashboardModule, MapSpec, SheetModule, ZoneRender } from '../input.js';
import type { SheetRendering } from '../select.js';
import { dashboardTest } from '../tests.js';

const none = { top: 0, right: 0, bottom: 0, left: 0 };

/** The generated test of a dashboard whose one zone is `content`, over a parameter captioned "Period". */
function generated(content: ZoneRender, sheets: readonly SheetModule[] = [], renderings: ReadonlyMap<string, SheetRendering> = new Map()): string {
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
