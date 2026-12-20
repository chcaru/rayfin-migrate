import { describe, expect, it } from 'vitest';

import type { ChartSpec, LayerSpec, QueryField, QueryModule, SheetModule } from '../input.js';
import { render } from '../select.js';
import { sheetModule } from '../sheet.js';
import { matchValueCard } from '../valueCard.js';

const field = (key: string, role: 'measure' | 'dimension', type: QueryField['type'] = 'number'): QueryField => ({
  key,
  instance: `${key}:qk`,
  tableauId: `[ds].[${key}:qk]`,
  column: `[${key}]`,
  type,
  role,
  title: key,
});
const query: QueryModule = {
  name: 'q',
  export: 'q',
  sheet: 's',
  fields: [field('sales', 'measure'), field('profit', 'measure'), field('region', 'dimension', 'string')],
};
const sales = { field: 'sales', continuous: true };
const region = { field: 'region', continuous: false };
const card = (rest: Omit<LayerSpec, 'planLayer' | 'mark'>, chart: Omit<ChartSpec, 'layers'> = {}): ChartSpec => ({
  ...chart,
  layers: [{ planLayer: 0, mark: 'text', ...rest }],
});
const sheet = (chart: ChartSpec): SheetModule => ({
  id: 's',
  name: 'S',
  component: 'S',
  file: 'sheets/S',
  domId: 's',
  query: 'q',
  plan: null,
  chart,
  blockers: [],
});

describe('matchValueCard', () => {
  it('fits a text sheet without shelves showing a measure, whatever its label text, tooltip and title', () => {
    expect(matchValueCard(card({ label: [sales] }), query)).toEqual({ composite: 'ValueCard' });
    expect(
      matchValueCard(
        card(
          {
            label: [sales, region],
            labelText: [{ kind: 'field', field: 'region', continuous: false }, { kind: 'text', text: ': ' }, { kind: 'field', field: 'sales', continuous: true }],
            tooltip: [{ field: 'profit', continuous: true }],
            tooltipText: [{ kind: 'text', text: 'Profit ' }, { kind: 'field', field: 'profit', continuous: true }],
          },
          { title: [{ runs: [{ text: 'Sales', bold: true, fontSize: 14 }] }] },
        ),
        query,
      ),
    ).toEqual({ composite: 'ValueCard' });
  });

  it('does not fit what a value card would lose or what is not a value', () => {
    expect(matchValueCard(card({ label: [region] }), query)).toBeUndefined();
    expect(matchValueCard(card({}), query)).toBeUndefined();
    expect(matchValueCard(card({ label: [sales], color: { kind: 'fixed', color: '#f00' } }), query)).toBeUndefined();
    expect(matchValueCard(card({ label: [sales], detail: [region] }), query)).toBeUndefined();
    expect(matchValueCard(card({ label: [sales], labelsHidden: true }), query)).toBeUndefined();
    expect(matchValueCard(card({ label: [sales] }, { rows: [{ kind: 'discrete', field: 'region' }] }), query)).toBeUndefined();
    expect(matchValueCard({ layers: [{ planLayer: 0, mark: 'bar', label: [sales] }] }, query)).toBeUndefined();
  });
});

describe('a sheet a zone places with Standard fit', () => {
  it('takes `standard` beside `untitled` and passes it to its chart', () => {
    const bars: ChartSpec = { columns: [{ kind: 'discrete', field: 'region' }], rows: [{ kind: 'continuous', field: 'sales' }], layers: [{ planLayer: 0, mark: 'bar' }] };
    const both = sheetModule(sheet(bars), query, { layer: 'grammar', chart: bars }, [], [], true, true);
    expect(both).toContain('export function S({ untitled, standard }: { readonly untitled?: boolean; readonly standard?: boolean }): ReactElement {');
    expect(both).toMatch(/<Chart[^\n]* standard=\{standard\}/);
    const plain = sheetModule(sheet(bars), query, { layer: 'grammar', chart: bars }, []);
    expect(plain).toContain('export function S(): ReactElement {');
    expect(plain).not.toContain('standard');
  });
});

describe('a value card sheet', () => {
  it('stays a KPI card where the KPI card fits, and is a value card where only the value card does', () => {
    const kpi = render(sheet(card({ label: [sales] })), query);
    expect(kpi.layer === 'composite' && 'kpi' in kpi).toBe(true);
    const value = render(sheet(card({ label: [sales], tooltipText: [{ kind: 'field', field: 'sales', continuous: true }] })), query);
    expect(value.layer === 'composite' && 'valueCard' in value).toBe(true);
  });

  it('is written as the grammar chart it stands for: the same props, declarations and tooltip styles', () => {
    const chart = card(
      {
        label: [sales, region],
        labelText: [{ kind: 'field', field: 'region', continuous: false }, { kind: 'text', text: ': ' }, { kind: 'field', field: 'sales', continuous: true }],
        tooltip: [{ field: 'profit', continuous: true }],
        tooltipText: [
          { kind: 'text', text: 'Profit ', style: { bold: true, fontSize: 9 } },
          { kind: 'field', field: 'profit', continuous: true },
        ],
      },
      { title: [{ runs: [{ text: 'Sales' }] }] },
    );
    const asCard = sheetModule(sheet(chart), query, render(sheet(chart), query), []);
    const asGrammar = sheetModule(sheet(chart), query, { layer: 'grammar', chart }, []);
    const grammar = /<Chart([^\n]*)>\n\s*<Layer mark="text"([^\n]*) \/>\n\s*<\/Chart>/.exec(asGrammar);
    expect(grammar).not.toBeNull();
    expect(asCard).toContain(`  return <ValueCard${grammar?.[1] ?? ''}${grammar?.[2] ?? ''} />;`);
    expect(asCard).toMatch(/^import \{ [^}]*\bValueCard\b[^}]*\} from '@rayfin-migrate\/kit';$/m);
    expect(asCard).not.toMatch(/\b(Chart|Layer)\b/);
    // Apart from the imports, the component's body and its summary, the two modules are the same text:
    // the field declarations and the tooltip's text style constants.
    const rest = (code: string): string =>
      code
        .replace(/^import [^\n]*\n/gm, '')
        .replace(/^\/\*\* Worksheet [^\n]*\n/m, '')
        .replace(/ {2}return [\s\S]*?;\n\}/, '');
    expect(rest(asCard)).toEqual(rest(asGrammar));
    expect(asCard).toContain('textStyle({ bold: true, fontSize: 9 })');
    expect(asCard).toContain('shown as a value card');
  });

  it('declares each label run style once and passes the base font to the value card', () => {
    const normal = { bold: false, color: '#287758' };
    const emphatic = { bold: true, fontSize: 18 };
    const module = sheet(card({
      label: [sales],
      labelText: [
        { kind: 'field', ...sales, style: normal },
        { kind: 'text', text: ' crates', style: emphatic },
        { kind: 'text', text: ' packed', style: normal },
      ],
      labelFontFamily: 'Verdana',
      labelFontSize: 11,
      labelBold: true,
    }));
    const code = sheetModule(module, query, render(module, query), []);
    expect(code.match(/^const \w+ = textStyle\(.+\);$/gm)).toEqual([
      "const normalIn287758 = textStyle({ bold: false, color: '#287758' });",
      'const bold18pt = textStyle({ bold: true, fontSize: 18 });',
    ]);
    expect(code).toContain('labelText={text`${normalIn287758}${sales}${bold18pt} crates${normalIn287758} packed`}');
    expect(code).toContain("labelStyle={{ fontFamily: 'Verdana', fontSize: 11, fontWeight: 'bold' }}");
  });

  it('keeps the generated module byte-identical without a base font or run styles', () => {
    const module = sheet(card({
      label: [sales],
      labelText: [{ kind: 'field', ...sales }, { kind: 'text', text: ' crates packed' }],
      labelColor: '#113355',
    }));
    const before = [
      "import { text, useQuery, ValueCard } from '@rayfin-migrate/kit';",
      "import type { ReactElement } from 'react';",
      '',
      "import { q } from '../queries/q';",
      "import { SheetStatus } from './SheetStatus';",
      '',
      'const { sales } = q.fields;',
      '',
      "/** Worksheet 'S'. A text sheet with no rows or columns, shown as a value card. */",
      'export function S(): ReactElement {',
      '  const state = useQuery(q);',
      "  if (state.status !== 'success') return <SheetStatus state={state} />;",
      '  return <ValueCard id="s" data={state.rows} label={sales.continuous} labelText={text`${sales} crates packed`} labelStyle={{ color: \'#113355\' }} />;',
      '}',
      '',
    ].join('\n');
    expect(sheetModule(module, query, render(module, query), [])).toBe(before);
  });
});