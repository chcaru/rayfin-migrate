import { describe, expect, it } from 'vitest';

import type { ChartSpec, LayerSpec, MarkTextPart, QueryField, QueryModule, SheetModule } from '../input.js';
import { defaultTooltipFields, matchKpi, render } from '../select.js';
import { sheetModule } from '../sheet.js';

const measure = (key: string): QueryField => ({
  key,
  instance: `sum:${key}:qk`,
  tableauId: `[ds].[sum:${key}:qk]`,
  column: `[${key}]`,
  type: 'number',
  role: 'measure',
  title: key,
});
const query: QueryModule = {
  name: 'q',
  export: 'q',
  sheet: 's',
  fields: [measure('sales'), measure('profit'), { ...measure('region'), type: 'string', role: 'dimension' }],
};
const layer = (mark: string, rest: Omit<LayerSpec, 'planLayer' | 'mark'> = {}): LayerSpec => ({ planLayer: 0, mark, ...rest });
const textLayer = (rest: Omit<LayerSpec, 'planLayer' | 'mark'>): ChartSpec => ({ layers: [layer('text', rest)] });
const sheet = (chart: ChartSpec | undefined, blockers: SheetModule['blockers'] = []): SheetModule => ({
  id: 's',
  name: 'S',
  component: 'S',
  file: 'sheets/S',
  domId: 's',
  query: 'q',
  plan: null,
  ...(chart === undefined ? {} : { chart }),
  blockers,
});

describe('matchKpi', () => {
  it('fits a text sheet labelling one or two measures', () => {
    expect(matchKpi(textLayer({ label: [{ field: 'sales', continuous: true }] }), query)).toEqual({ composite: 'KpiCard', value: 'sales' });
    expect(
      matchKpi(textLayer({ label: [{ field: 'sales', continuous: true }, { field: 'profit', continuous: true }] }), query),
    ).toEqual({ composite: 'KpiCard', value: 'sales', secondary: 'profit' });
  });

  it('fits a default label that writes a field in a format of its own, and carries the format', () => {
    const label = [
      { field: 'sales', continuous: true },
      { field: 'profit', continuous: true },
    ];
    const part = (field: string, format?: string): MarkTextPart => ({ kind: 'field', field, continuous: true, ...(format === undefined ? {} : { format }) });
    const line: MarkTextPart = { kind: 'text', text: '\n' };
    expect(matchKpi(textLayer({ label, labelText: [part('sales', '#,##0,K'), line, part('profit')] }), query)).toEqual({
      composite: 'KpiCard',
      value: 'sales',
      valueFormat: '#,##0,K',
      secondary: 'profit',
    });
    // Any other text is not the default.
    expect(matchKpi(textLayer({ label, labelText: [part('sales'), { kind: 'text', text: ' / ' }, part('profit')] }), query)).toBeUndefined();
    expect(matchKpi(textLayer({ label, labelText: [part('profit'), line, part('sales')] }), query)).toBeUndefined();
    expect(matchKpi(textLayer({ label, labelText: [{ ...part('sales'), style: { bold: true } }, line, part('profit')] }), query)).toBeUndefined();
  });

  it('does not fit when a KPI card would lose something', () => {
    const label = [{ field: 'sales', continuous: true }];
    expect(matchKpi(textLayer({ label: [{ field: 'region', continuous: false }] }), query)).toBeUndefined();
    expect(matchKpi(textLayer({ label, detail: [{ field: 'region', continuous: false }] }), query)).toBeUndefined();
    expect(matchKpi(textLayer({ label, tooltip: [{ field: 'profit', continuous: true }] }), query)).toBeUndefined();
    expect(matchKpi({ ...textLayer({ label }), rows: [{ kind: 'discrete', field: 'region' }] }, query)).toBeUndefined();
    expect(matchKpi({ layers: [layer('bar', { label })] }, query)).toBeUndefined();
  });

  it("does not fit where Tableau shows a tooltip, even one that only repeats the card's numbers", () => {
    const label = [{ field: 'sales', continuous: true }];
    expect(matchKpi(textLayer({ label, tooltipText: defaultTip('sales') }), query)).toBeUndefined();
    expect(matchKpi(textLayer({ label, tooltip: [{ field: 'sales', continuous: true }] }), query)).toBeUndefined();
  });
});

/** Tableau's default tooltip over the fields, as the assembly input writes it. */
function defaultTip(...keys: string[]): MarkTextPart[] {
  return keys.flatMap((key, i): MarkTextPart[] => [
    { kind: 'text', text: `${i > 0 ? '\n' : ''}${key}:\t`, style: { color: '#757575' } },
    { kind: 'field', field: key, continuous: true, style: { bold: true } },
  ]);
}

describe('defaultTooltipFields', () => {
  const title = (key: string): string => key;

  it("reads Tableau's default tooltip whose labels are the fields' titles", () => {
    expect(defaultTooltipFields(defaultTip('region', 'sales'), title)).toEqual([
      { field: 'region', continuous: true },
      { field: 'sales', continuous: true },
    ]);
  });

  it('leaves any other text as written', () => {
    const value: MarkTextPart = { kind: 'field', field: 'sales', continuous: true, style: { bold: true } };
    const label = (text: string, fontFamily?: string): MarkTextPart => ({
      kind: 'text',
      text,
      style: fontFamily === undefined ? { color: '#757575' } : { color: '#757575', fontFamily },
    });
    expect(defaultTooltipFields([label('sales:\t'), value], title)).toEqual([{ field: 'sales', continuous: true }]);
    expect(defaultTooltipFields([label('Sum of sales:\t'), value], title)).toBeUndefined();
    expect(defaultTooltipFields([label('sales:\t', 'Arial'), value], title)).toBeUndefined();
    expect(defaultTooltipFields([label('sales:\t')], title)).toBeUndefined();
    expect(defaultTooltipFields([], title)).toBeUndefined();
  });
});

describe('render', () => {
  it('prefers a composite, then the grammar, then a placeholder naming its blockers', () => {
    expect(render(sheet(textLayer({ label: [{ field: 'sales', continuous: true }] })), query).layer).toBe('composite');
    expect(render(sheet({ layers: [layer('bar')] }), query).layer).toBe('grammar');
    const blocked = render(sheet({ layers: [layer('bar')] }, [{ construct: 'referenceLine', detail: 'average line' }]), query);
    expect(blocked).toEqual({ layer: 'placeholder', blockers: [{ construct: 'referenceLine', detail: 'average line' }] });
    expect(render(sheet(undefined), query).layer).toBe('placeholder');
  });

  it("names a placeholder's omissions after its blockers", () => {
    const omitted: SheetModule = {
      ...sheet({ layers: [layer('bar')] }, [{ construct: 'layout', detail: 'no layout for this chart' }]),
      omissions: [{ construct: 'actions', detail: 'the action `Go` is left out (sourceNotDrawn): …' }],
    };
    const code = sheetModule(omitted, query, render(omitted, query), []);
    expect(code).toContain("reasons={['Layout: no layout for this chart', 'Action: the action `Go` is left out (sourceNotDrawn): …']}");
  });

  it('says on the chart that a reference line is left out, and nothing of another omission', () => {
    const bars = sheet({ rows: [{ kind: 'continuous', field: 'sales' }], layers: [layer('bar')] });
    const code = (construct: 'referenceLine' | 'actions'): string => {
      const drawn: SheetModule = { ...bars, omissions: [{ construct: 'actions', detail: 'left out' }, { construct, detail: 'left out' }] };
      return sheetModule(drawn, query, render(drawn, query), []);
    };
    expect(code('referenceLine')).toContain(' omission="A line, band or label is missing; the scale may differ."');
    expect(code('actions')).not.toContain('omission=');
  });

  it('says it once when several reference lines are left out', () => {
    const bars = sheet({ rows: [{ kind: 'continuous', field: 'sales' }], layers: [layer('bar')] });
    const omission = { construct: 'referenceLine', detail: 'left out' } as const;
    const drawn: SheetModule = { ...bars, omissions: [omission, omission] };
    expect(sheetModule(drawn, query, render(drawn, query), []).split('omission=')).toHaveLength(2);
  });
});
