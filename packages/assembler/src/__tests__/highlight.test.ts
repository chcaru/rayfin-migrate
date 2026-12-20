import { describe, expect, it } from 'vitest';

import type { AppSelection, ChartSpec, QueryModule, SheetModule } from '../input.js';
import type { SheetRendering } from '../select.js';
import { sheetModule } from '../sheet.js';

const chart: ChartSpec = { layers: [{ planLayer: 0, mark: 'bar' }] };
const query: QueryModule = {
  name: 'q',
  export: 'q',
  sheet: 's',
  fields: [{ key: 'units', instance: 'units:qk', tableauId: '[ds].[units:qk]', column: '[units]', type: 'number', role: 'measure', title: 'Units' }],
};
const selection: AppSelection = { sheet: 's', export: 'sSelection', layerPanes: [0], actions: ['a'] };

function emit(highlighted: boolean, rendering: SheetRendering = { layer: 'grammar', chart }): string {
  const sheet: SheetModule = { id: 's', name: 'S', component: 'S', file: 'sheets/S', domId: 's', query: 'q', plan: null, chart, blockers: [] };
  return sheetModule(sheet, query, rendering, [], [], false, false, selection, highlighted);
}

describe('highlight targets in sheet modules', () => {
  it('passes a highlight after the onSelect of a highlighted chart', () => {
    const code = emit(true);
    expect(code).toMatch(/^import \{ [^}]*\buseHighlight\b[^}]*\} from '@rayfin-migrate\/kit';$/m);
    expect(code).toContain("const highlight = useHighlight('s');");
    expect(code).toContain(' selected={selected} onSelect={onSelect} highlight={highlight}');
  });

  it('does not emit any highlight code when not highlighted', () => {
    const code = emit(false);
    expect(code).toContain(' selected={selected} onSelect={onSelect}');
    expect(code).not.toContain('useHighlight');
    expect(code).not.toContain('highlight={highlight}');
  });

  it('refuses to emit a highlight target drawn as a map', () => {
    const map: ChartSpec = { ...chart, map: { kind: 'symbol', location: 'units', background: 'countries.json' } };
    expect(() => emit(true, { layer: 'grammar', chart: map })).toThrow('S: a highlight target drawn as a map');
  });

  it('refuses to emit a highlight target drawn as a KPI card', () => {
    expect(() => emit(true, { layer: 'composite', chart, kpi: { composite: 'KpiCard', value: 'units' } })).toThrow('S: a highlight target drawn as a KPI card');
  });
});
