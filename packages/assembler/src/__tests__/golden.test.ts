import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { runInNewContext } from 'node:vm';
import { MARK_BUDGET, measureNamesState } from '@rayfin-migrate/kit';
import ts from 'typescript';
import { describe, expect, it } from 'vitest';

import { assemble } from '../assemble.js';
import { checkApp } from '../files.js';
import { isTab, PageShapeError, parseAppInput, type AppInput, type AppQueryModule, type FilterPredicate, type HeaderSort, type ScaleModule, type SheetTotal, type ZoneModule } from '../input.js';
import { appFiles, derivedFiles } from '../project.js';
import { defaultTemplate, directoryTemplate, SHELL_FILES } from '../template.js';

const repo = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', '..');
const input = parseAppInput(readFileSync(join(repo, 'crates', 'assemble', 'tests', 'golden', 'app-input.json'), 'utf8'));

// Each test assembles and formats the whole example: seconds alone, several times that on a
// machine busy with other builds.
describe('the golden example', { timeout: 30_000 }, () => {
  it('refuses an input of the version before', () => {
    const json = JSON.stringify({ ...input, version: 22 });
    expect(() => parseAppInput(json)).toThrow('assembly input version 22 is not supported (expected 23)');
  });

  it('refuses an input of the next version', () => {
    const json = JSON.stringify({ ...input, version: 24 });
    expect(() => parseAppInput(json)).toThrow('assembly input version 24 is not supported (expected 23)');
  });

  it('refuses a page with neither a layout plan nor a page descriptor', () => {
    const [page] = input.dashboards;
    const json = JSON.stringify({ ...input, dashboards: [{ ...page, plan: undefined }] });
    expect(() => parseAppInput(json)).toThrow(PageShapeError);
    expect(() => parseAppInput(json)).toThrow(`page ${JSON.stringify(page?.name)} has neither`);
  });

  it('refuses a page with both a layout plan and a page descriptor', () => {
    const [page] = input.dashboards;
    const json = JSON.stringify({ ...input, dashboards: [{ ...page, page: { size: { width: 714, height: 436 } } }] });
    expect(() => parseAppInput(json)).toThrow(PageShapeError);
    expect(() => parseAppInput(json)).toThrow(`page ${JSON.stringify(page?.name)} has both`);
  });

  it('treats a null page descriptor as absent', () => {
    const [page] = input.dashboards;
    expect(() => parseAppInput(JSON.stringify({
      ...input, dashboards: [{ ...page, page: null }],
    }))).not.toThrow();
    expect(() => parseAppInput(JSON.stringify({
      ...input, dashboards: [{ ...page, plan: undefined, page: null }],
    }))).toThrow(PageShapeError);
  });

  it('assembles a planless dashboard with planless sheets at the descriptor size', async () => {
    const [first] = input.dashboards;
    if (first === undefined) throw new Error('the example has no dashboard');
    const planless = parseAppInput(JSON.stringify({
      ...input,
      dashboards: [{ ...first, plan: undefined, page: { size: { width: 714, height: 436 } } }],
      sheets: input.sheets.map((sheet) => ({ ...sheet, plan: undefined })),
    }));
    const page = planless.dashboards[0];
    if (page === undefined) throw new Error('the planless input has no dashboard');
    expect(isTab(page)).toBe(false);
    expect(isTab({ ...page, page: { kind: 'worksheet', size: { width: 714, height: 436 } } })).toBe(true);
    const app = await assemble(planless, defaultTemplate());
    expect(app.files.get(`packages/frontend/src/${page.file}.tsx`)).toMatch(/width=\{714\}\s+height=\{436\}/);
  });

  it('ships the placeholder component for an unknown zone kind', async () => {
    const [page] = input.dashboards;
    const zone = page?.zones[0];
    if (page === undefined || zone === undefined) throw new Error('the example has no dashboard zone');
    const future = parseAppInput(JSON.stringify({
      ...input,
      dashboards: [{ ...page, zones: [{ ...zone, content: { kind: 'futureZone' } }] }],
      sheets: [],
      actions: [],
      selections: [],
    }));
    const app = await assemble(future, defaultTemplate());
    expect(app.files.has('packages/frontend/src/components/Unsupported.tsx')).toBe(true);
    expect(app.files.get(`packages/frontend/src/${page.file}.tsx`)).toContain('label="Unsupported zone kind: futureZone"');
  });

  it('begins the reasons of a placeholder at its top when they outgrow it, and leaves one without reasons as it was', async () => {
    const app = await assemble(input, defaultTemplate());
    const source = String(app.files.get('packages/frontend/src/components/Unsupported.tsx'));
    const js = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }).outputText;
    const element = (_type: string, props: object): object => props;
    const draw = runInNewContext(`${js}\nexports.Unsupported`, {
      exports: {}, require: () => ({ jsx: element, jsxs: element }),
    }) as (props: { id: string; label: string; reasons?: readonly string[] | undefined }) => { className: string };
    const classes = (reasons?: readonly string[]): string[] => draw({ id: 'sheet-1', label: 'Sales', reasons }).className.split(' ').sort();
    const box = ['border', 'border-dashed', 'border-muted-foreground', 'flex', 'flex-col', 'gap-1', 'h-full', 'text-muted-foreground', 'text-xs', 'w-full'];

    // No layout here: these classes are what keeps the name in the box, the end in reach and words that fit in place.
    expect(classes(['Mark type: Polygon'])).toEqual(
      [...box, 'justify-center-safe', 'min-h-4.5', 'overflow-x-hidden', 'overflow-y-auto', 'px-2', 'wrap-break-word'].sort(),
    );
    expect(classes()).toEqual([...box, 'justify-center', 'overflow-hidden', 'p-2'].sort());
    expect(classes([])).toEqual(classes());
    expect(draw({ id: 'sheet-1', label: 'Sales', reasons: ['Mark type: Polygon', 'urlAction: Open'] })).toMatchObject({
      role: 'note', children: [{ children: ['Not migrated: ', 'Sales'] }, [{ children: 'Mark type: Polygon' }, { children: 'urlAction: Open' }]],
    });
  });

  it('is what the assembler writes, byte for byte (regenerate with `npm run golden -w @rayfin-migrate/assembler`)', async () => {
    const app = await assemble(input, defaultTemplate());
    expect(checkApp(join(repo, 'examples', 'generated-app'), app.files)).toEqual({ missing: [], changed: [], extra: [] });
  });

  it('is deterministic', async () => {
    const [first, second] = await Promise.all([assemble(input, defaultTemplate()), assemble(input, defaultTemplate())]);
    expect([...second.files.keys()]).toEqual([...first.files.keys()]);
    for (const [path, content] of first.files) expect(second.files.get(path)).toEqual(content);
  });

  it('lets a wired Measure Names control mask its scrolling chart and legend by drawing title', async () => {
    const sheet = input.sheets.find((s) => s.name === 'Segment Summary');
    const chart = sheet?.chart;
    const mv = chart?.measureValues;
    if (sheet === undefined || chart === undefined || mv === undefined) throw new Error('the example has no unpivoted Segment Summary');
    const members = mv.members.map(({ key: id, title }) => ({ id, title }));
    const ids = members.map(({ id }) => id);
    const filter = 'control:segment-summary-names';
    const selected: FilterPredicate = { kind: 'in', values: ids.slice(1).map((value) => ({ kind: 'string', value })) };
    const scale: ScaleModule = {
      name: 'measureNameColors', file: 'sheets/measure-name-colors', sheet: sheet.id, query: sheet.query,
      field: mv.names, members: members.map((m) => m.title),
    };
    const module: AppQueryModule = {
      status: 'complete',
      inputs: [{ input: filter, effect: 'shape' }],
      variants: [
        { status: 'empty', when: [{ tests: [{ kind: 'isEmpty', input: filter, members: ids, outcome: true }] }] },
        { status: 'served', template: { segments: [
          { kind: 'text', text: 'EVALUATE FILTER(ROW("Measure Names", "sample", "Measure Values", 1, "Segment", "Sample"), ' },
          {
            kind: 'optional', when: [{ kind: 'keepsAll', input: filter, outcome: false }],
            segments: [{ kind: 'slot', input: filter, form: { kind: 'memberCondition', column: '[Measure Names]', members: ids } }],
          },
          {
            kind: 'optional', when: [{ kind: 'keepsAll', input: filter, outcome: true }],
            segments: [{ kind: 'text', text: 'TRUE()' }],
          },
          { kind: 'text', text: ')' },
        ] } },
      ],
    };
    const wired: AppInput = {
      ...input,
      inputs: [...(input.inputs ?? []), { key: 'names', input: {
        kind: 'filter', id: filter, caption: 'Measure Names', shape: 'members', valueTypes: ['string'],
        source: { kind: 'control', filters: ['segment-summary-names'], worksheets: [sheet.id] }, default: selected,
      } }],
      queries: input.queries.map((q) => q.name === sheet.query ? { ...q, module } : q),
      fused: [],
      requests: [],
      sheets: input.sheets.map((s) => s.id !== sheet.id ? s : {
        ...s, chart: { ...chart, layers: chart.layers.map((l) => ({ ...l, color: { kind: 'categorical', scale: scale.name } })) },
      }),
      scales: [...(input.scales ?? []), scale],
      dashboards: input.dashboards.map((d) => ({
        ...d,
        zones: d.zones.flatMap<ZoneModule>((z) => z.content.kind !== 'legend' || z.content.scale !== 'segmentColors' ? [z] : [
          z,
          { ...z, zone: `${z.zone}/names-legend`, domId: 'legend-names', content: { kind: 'legend', channel: 'color', scale: scale.name } },
          { ...z, zone: `${z.zone}/names-control`, domId: 'control-names', content: {
            kind: 'filterControl', input: 'names', mode: 'list', multiple: true, title: 'Measure Names',
            search: false,
            shown: { kind: 'members', members: ids.slice(1) },
            measures: members.map(({ id, title }) => ({ id, label: `${title} on control` })),
          } },
        ]),
      })),
    };
    const app = await assemble(wired, defaultTemplate());
    const source = (file: string): string => String(app.files.get(`packages/frontend/src/${file}`));
    const view = source('sheets/SegmentSummary.tsx').replace(/\s+/g, ' ');
    expect(view).toContain('<ScrollingTable ');
    expect(view).toContain('keptMeasureNames={keptMeasureNames}');
    expect(view).toContain('useKeptMeasureNames(filters.names,');
    const page = source('dashboards/Overview.tsx').replace(/\s+/g, ' ');
    expect(page).toContain('<SheetLegend id="legend-12"');
    expect(page).toContain('<SheetMeasureNamesLegend id="legend-names"');
    expect(page).toContain('filter={filters.names}');
    expect(page).toContain(`{ id: '${ids[0]}', title: 'Sales' }`);
    expect(page).toContain("label: 'Sales on control'");
    expect(source('components/SheetLegend.tsx')).toContain('return <SheetLegend {...props} keptMeasureNames={keptMeasureNames} />;');
    expect(source('sheets/MonthlySales.tsx')).not.toContain('useKeptMeasureNames');

    const withMarks = (set: { readonly opacity?: number; readonly blankShape?: boolean }) => assemble({
      ...wired,
      sheets: wired.sheets.map((s) => s.id !== sheet.id || s.chart === undefined ? s : { ...s, chart: { ...s.chart, layers: s.chart.layers.map((l) => ({ ...l, ...set })) } }),
    }, defaultTemplate());
    const faded = await withMarks({ opacity: 0.6 });
    const fadedSource = (file: string, app = faded): string => String(app.files.get(`packages/frontend/src/${file}`)).replace(/\s+/g, ' ');
    for (const app of [faded, await withMarks({ opacity: 0.6, blankShape: true })])
      expect(fadedSource('dashboards/Overview.tsx', app)).toMatch(/<SheetMeasureNamesLegend id="legend-names"[^>]* opacity=\{0\.6\}/);
    const unfaded = await withMarks({ blankShape: true });
    const legend = String(unfaded.files.get('packages/frontend/src/dashboards/Overview.tsx'))
      .replace(/\s+/g, ' ')
      .match(/<SheetMeasureNamesLegend id="legend-names"[^>]*>/)?.[0];
    expect(legend).toBeDefined();
    expect(legend).not.toContain('opacity=');
    expect(fadedSource('components/SheetLegend.tsx')).toContain('readonly opacity?: number;');
    expect(fadedSource('components/SheetLegend.tsx')).toContain('measures={measures} opacity={opacity}');

    const js = ts.transpileModule(source('state/measureNames.ts'), { compilerOptions: { module: ts.ModuleKind.CommonJS } }).outputText;
    let predicate: FilterPredicate = selected;
    const kept = runInNewContext(`${js}\nexports.useKeptMeasureNames`, {
      exports: {}, require: () => ({ measureNamesState, useInput: () => [predicate] }),
    }) as (filter: object, domain: typeof members) => readonly string[];
    expect(kept({}, members)).toEqual(['Profit']);
    predicate = { kind: 'empty' };
    expect(kept({}, members)).toEqual([]);
    predicate = { kind: 'all' };
    expect(kept({}, members)).toEqual(['Sales', 'Profit']);
  });

  it.each([undefined, 0.6])('paints a blank custom shape at zero opacity with authored opacity %s', async (opacity) => {
    const sheet = input.sheets.find((s) => s.name === 'Segment Shapes');
    if (sheet?.chart === undefined) throw new Error('the example has no drawn Segment Shapes');
    const region = { field: 'region', continuous: false };
    const written = async (fact: { readonly blankShape?: true }): Promise<string> => {
      const app = await assemble({
        ...input,
        sheets: input.sheets.map((s) => s.id !== sheet.id || s.chart === undefined ? s : {
          ...s, chart: { ...s.chart, layers: s.chart.layers.map((layer) => ({
            ...layer, label: [region], labelText: [{ kind: 'field' as const, ...region }], tooltip: [region],
            ...fact, ...(opacity === undefined ? {} : { opacity }),
          })) },
        }),
      }, defaultTemplate());
      return String(app.files.get('packages/frontend/src/sheets/SegmentShapes.tsx')).replace(/\s+/g, ' ');
    };
    const source = await written({ blankShape: true });
    expect(source).toMatch(/<Layer mark="shape" color=\{profitColors\}/);
    expect(source.match(/\bopacity=\{[^}]+\}/g)).toEqual(['opacity={0}']);
    // Nothing else of the chart changes, and a card without the fact keeps its authored opacity.
    expect(await written({})).toBe(source.replace(' opacity={0}', opacity === undefined ? '' : ` opacity={${opacity}}`));
  });

  it('draws the legends of a sheet refused for its layout from the query the sheet would read', async () => {
    const sheet = input.sheets.find((s) => s.name === 'Segment Shapes');
    if (sheet?.chart === undefined) throw new Error('the example has no drawn Segment Shapes');
    const query = input.queries.find((q) => q.name === sheet.query);
    if (query === undefined) throw new Error(`no query ${sheet.query}`);
    const refused = (dashboards = input.dashboards): Promise<Awaited<ReturnType<typeof assemble>>> => assemble({
      ...input,
      dashboards,
      sheets: input.sheets.map((s) => s.id !== sheet.id ? s : { ...s, blockers: [{ construct: 'layout', detail: 'no layout for this chart: packed bubbles, marks sized by `Profit`' }] }),
    }, defaultTemplate());
    const path = (file: string): string => `packages/frontend/src/${file}`;

    const app = await refused();
    expect(String(app.files.get(path('sheets/SegmentShapes.tsx')))).toContain('<Unsupported');
    const tab = String(app.files.get(path('tabs/SegmentShapesTab.tsx'))).replace(/\s+/g, ' ');
    expect(tab).toMatch(/<SheetLegend id="legend-4-2" query=\{\w+\} scale=\{profitColors\}/);
    expect(tab).toMatch(/<SheetSizeLegend id="legend-5" query=\{\w+\} field=\{\w+\.fields\.profit\.continuous\}/);
    expect(app.files.has(path(`queries/${query.name}.ts`))).toBe(true);
    expect(app.files.has(path('sheets/profit-colors.ts'))).toBe(true);

    const unshown = await refused(input.dashboards.map((d) => ({ ...d, zones: d.zones.filter((z) => !(z.content.kind === 'fieldLegend' || (z.content.kind === 'legend' && z.content.scale === 'profitColors'))) })));
    expect(unshown.files.has(path(`queries/${query.name}.ts`))).toBe(false);
    expect(unshown.files.has(path('sheets/profit-colors.ts'))).toBe(false);
  });

  it('carries the template shell unchanged', async () => {
    const app = await assemble(input, defaultTemplate());
    const skeleton = directoryTemplate(join(repo, 'examples', 'skeleton-app'));
    for (const path of SHELL_FILES) {
      const content = app.files.get(path);
      expect(content, path).toBeDefined();
      expect(Buffer.compare(Buffer.from(content ?? ''), skeleton(path)), path).toBe(0);
    }
  });

  it("declares Tableau's families once each in its theme, and a face only the workbook names when it names it", async () => {
    const declared = (files: ReadonlyMap<string, string | Uint8Array>): Map<string, number> => {
      const out = new Map<string, number>();
      for (const [, family] of String(files.get('packages/frontend/src/theme/fonts.css')).matchAll(/font-family: '([^']+)'/g)) out.set(family ?? '', (out.get(family ?? '') ?? 0) + 1);
      return out;
    };
    const plain = await assemble(input, defaultTemplate());
    const families = declared(plain.files);
    expect(families.get('Tableau Book')).toBe(2);
    expect(families.has('Montserrat Light')).toBe(false);
    expect(plain.files.get('packages/frontend/src/theme/fonts/OFL-public-sans.txt')).toBeDefined();
    expect(String(plain.files.get('packages/frontend/src/dashboards/Overview.tsx'))).toContain("import '../theme/fonts.css';");
    // Every file the stylesheet names is in the app.
    for (const [, file] of String(plain.files.get('packages/frontend/src/theme/fonts.css')).matchAll(/url\('\.\/([^']+)'\)/g)) {
      expect(plain.files.has(`packages/frontend/src/theme/${file}`), file).toBe(true);
    }

    const dashboards = input.dashboards.map((d) => ({
      ...d,
      zones: d.zones.map((z) => (z.content.kind === 'text' ? { ...z, content: { ...z.content, paragraphs: [{ runs: [{ text: 'x', fontFamily: 'Montserrat Light' }] }] } } : z)),
    }));
    const named = await assemble({ ...input, dashboards }, defaultTemplate());
    expect(declared(named.files).get('Montserrat Light')).toBe(2);
    expect(named.files.get('packages/frontend/src/theme/fonts/OFL-montserrat.txt')).toBeDefined();
  });

  it('writes the query a parameter opens on, and its fixture', async () => {
    const inputs = (input.inputs ?? []).map((p) =>
      p.key === 'asOf' ? { ...p, opening: { kind: 'query' as const, query: 'opening-as-of', dax: 'EVALUATE { 1 }\n', column: '[Value]' } } : p,
    );
    const fixtures = [...(input.fixtures ?? []), { query: 'opening-as-of', columns: ['[Value]'], rows: [[1]] }];
    const app = await assemble({ ...input, inputs, fixtures }, defaultTemplate());
    expect(app.files.get('packages/frontend/src/queries/opening-as-of.dax')).toBe('EVALUATE { 1 }\n');
    const fixture = [...app.files.keys()].filter((path) => path.includes('opening-as-of') && path.endsWith('.json'));
    expect(fixture).toHaveLength(1);
    expect(String(app.files.get('packages/frontend/src/state/parameters.ts'))).toContain("kind: 'query', query: 'opening-as-of'");
  });

  it('sends nothing for a query not written yet, and answers it from its fixture only in fixture mode and tests', async () => {
    const queries = input.queries.map(({ dax, ...q }) => (q.name === 'monthly-sales' ? q : dax === undefined ? q : { ...q, dax }));
    const app = await assemble({ ...input, queries }, defaultTemplate());
    const file = (path: string): string => String(app.files.get(`packages/frontend/src/${path}`));
    expect(app.files.has('packages/frontend/src/queries/monthly-sales.dax')).toBe(false);
    expect(file('queries/monthly-sales.ts')).not.toMatch(/\.dax\?raw|\btext\b,/);
    expect(file('queries/monthly-sales.ts')).toContain('the app sends nothing');
    expect(file('fixture/main.tsx')).toContain('sendUnwritten={!live}');
    expect(file('main.tsx')).not.toContain('sendUnwritten');
    // Only the tests of a page that draws from it answer it from its fixture.
    expect(file('__tests__/Overview.test.tsx')).toContain('<QueryProvider executor={fixtureExecutor} sendUnwritten>');
    expect(file('__tests__/MonthlySalesTab.test.tsx')).toContain('sendUnwritten');
    expect(file('__tests__/Details.test.tsx')).not.toContain('sendUnwritten');

    const written = await assemble(input, defaultTemplate());
    for (const [path, content] of written.files) if (typeof content === 'string') expect(content, path).not.toContain('sendUnwritten');
  });

  it('reports each sheet with the library layer it landed on', async () => {
    const app = await assemble(input, defaultTemplate());
    expect(app.sourceMap.layers).toEqual({ composite: 7, grammar: 2, placeholder: 0 });
    expect(app.sourceMap.sheets.map((s) => [s.name, s.layer])).toEqual([
      ['Totals', 'composite'],
      ['Sales by Region', 'composite'],
      ['Monthly Sales', 'grammar'],
      ['Segment Summary', 'composite'],
      ['Sales by Breakdown', 'composite'],
      ['Sales Mix', 'grammar'],
      ['Profit Grid', 'composite'],
      ['Segment Shapes', 'composite'],
      ['Packing Card', 'composite'],
    ]);
  });

  it('colors each combination of several fields with one scale over their combined members', async () => {
    const scales = (input.scales ?? []).map((s) =>
      s.name === 'segmentColors' ? { ...s, combination: ['segment', 'orderDateMonth'], assign: { 'Consumer\n2024-01-01T00:00:00.000Z': '#e15759' } } : s,
    );
    const app = await assemble({ ...input, scales }, defaultTemplate());
    const module = String(app.files.get('packages/frontend/src/sheets/segment-colors.ts'));
    expect(module).toContain("import { colorScale, combine } from '@rayfin-migrate/kit';");
    expect(module).toContain('Colors of each combination of Segment and Month of Order Date as the workbook assigns them');
    expect(module).toContain('combine(monthlySales.fields.segment, monthlySales.fields.orderDateMonth).discrete,');
    expect(module).toContain("{ assign: { 'Consumer\\n2024-01-01T00:00:00.000Z': '#e15759' } },");
    const test = String(app.files.get('packages/frontend/src/__tests__/Overview.test.tsx'));
    expect(test.replace(/\s+/g, ' ')).toContain(
      "{ channel: 'color', field: 'segment', kind: 'discrete' }, { channel: 'color', field: 'orderDateMonth', kind: 'discrete' },",
    );
  });

  it("writes label and tooltip texts as the library's templates, escaping what a template literal would read", async () => {
    const sheets = input.sheets.map((s) =>
      s.name === 'Monthly Sales' && s.chart !== undefined
        ? {
            ...s,
            chart: {
              ...s.chart,
              layers: s.chart.layers.map((l, i) =>
                i === 0
                  ? {
                      ...l,
                      label: [{ field: 'sales', continuous: true }],
                      labelText: [
                        { kind: 'field' as const, field: 'segment', continuous: false },
                        { kind: 'text' as const, text: ': ' },
                        { kind: 'field' as const, field: 'sales', continuous: true },
                      ],
                      tooltipText: [
                        { kind: 'text' as const, text: 'Sales: ' },
                        { kind: 'field' as const, field: 'sales', continuous: true },
                        { kind: 'text' as const, text: '\nof `${all}` \\ ' },
                        { kind: 'parameter' as const, input: 'breakdown' },
                      ],
                    }
                  : l,
              ),
            },
          }
        : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    const sheet = String(app.files.get('packages/frontend/src/sheets/MonthlySales.tsx')).replace(/\s+/g, ' ');
    expect(sheet).toMatch(/import \{[^}]*\btext\b[^}]*\} from '@rayfin-migrate\/kit';/);
    expect(sheet).toContain('label={sales.continuous} labelText={text`${segment}: ${sales}`} ');
    // A parameter's value is the label its control shows, read once from the app's store.
    const label = /const (\w+) = useParameterLabel\(/.exec(sheet)?.[1];
    expect(label).toBeDefined();
    expect(sheet).toContain(`tooltipText={text\`Sales: \${sales}\\nof \\\`\\\${all}\\\` \\\\ \${${label}}\`}`);
  });

  it("draws a reference line at a parameter's value, read from the app's store", async () => {
    const sheets = input.sheets.map((s) =>
      s.name === 'Monthly Sales' && s.chart !== undefined
        ? {
            ...s,
            chart: {
              ...s.chart,
              references: [{ kind: 'line' as const, axis: 'orderDateMonth', scope: 'table' as const, value: { kind: 'parameter' as const, input: 'asOf' }, plan: 'refline:a' }],
            },
          }
        : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    const sheet = String(app.files.get('packages/frontend/src/sheets/MonthlySales.tsx')).replace(/\s+/g, ' ');
    expect(sheet).toMatch(/import \{[^}]*\binputReference\b[^}]*\buseInput\b[^}]*\} from '@rayfin-migrate\/kit';/);
    expect(sheet).toContain("import { parameters } from '../state/parameters';");
    expect(sheet).toContain('const asOfReference = inputReference(useInput(parameters.asOf)[0]); const state = useQuery(');
    expect(sheet).toContain('value={asOfReference}');
    expect(sheet).toContain('With a reference line at the value of parameter asOf across the table.');
  });

  it('writes a tooltip field in its cell format when that is not the format of its axis', async () => {
    const sheets = input.sheets.map((s) =>
      s.name === 'Monthly Sales' && s.chart !== undefined
        ? {
            ...s,
            chart: {
              ...s.chart,
              layers: s.chart.layers.map((l, i) =>
                i === 0
                  ? {
                      ...l,
                      tooltipText: [
                        { kind: 'field' as const, field: 'orderDateMonth', continuous: true, format: '*dd mmmm yyyy' },
                        { kind: 'text' as const, text: ': ' },
                        { kind: 'field' as const, field: 'sales', continuous: true },
                      ],
                    }
                  : l,
              ),
            },
          }
        : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    const sheet = String(app.files.get('packages/frontend/src/sheets/MonthlySales.tsx')).replace(/\s+/g, ' ');
    expect(sheet).toMatch(/import \{[^}]*\bwithFormat\b[^}]*\} from '@rayfin-migrate\/kit';/);
    expect(sheet).toMatch(/import \{[^}]*\btableauDateFormat\b[^}]*\} from '@rayfin-migrate\/kit';/);
    expect(sheet).toMatch(/tooltipText=\{text`\$\{withFormat\(\w+, tableauDateFormat\('\*dd mmmm yyyy'\)\)\}: \$\{sales\}`\}/);
  });

  it("writes only the axis lines that differ from the library's", async () => {
    const lines = { ruler: { kind: 'hidden' }, ticks: { kind: 'drawn', color: '#595959' }, grid: { kind: 'drawn', pattern: 'dotted' }, zero: { kind: 'drawn' } };
    const sheets = input.sheets.map((s) =>
      s.name === 'Sales by Region' && s.chart !== undefined ? { ...s, chart: { ...s.chart, axes: [{ field: 'sales', lines }] } } : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    const sheet = String(app.files.get('packages/frontend/src/sheets/SalesByRegion.tsx'));
    expect(sheet).toContain("<Axis field={sales} ticks={{ color: '#595959' }} grid={{ pattern: 'dotted' }} zeroLine />");
  });

  it('writes a ruler that is drawn, as the library draws none unless told', async () => {
    const sheets = input.sheets.map((s) =>
      s.name === 'Sales by Region' && s.chart !== undefined ? { ...s, chart: { ...s.chart, axes: [{ field: 'sales', lines: { ruler: { kind: 'drawn' } } }] } } : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    const sheet = String(app.files.get('packages/frontend/src/sheets/SalesByRegion.tsx'));
    expect(sheet).toContain('<Axis field={sales} ruler />');
  });

  it("writes a ruler's width", async () => {
    const lines = { ruler: { kind: 'drawn', color: '#595959', width: 2 } };
    const sheets = input.sheets.map((s) =>
      s.name === 'Sales by Region' && s.chart !== undefined ? { ...s, chart: { ...s.chart, axes: [{ field: 'sales', lines }] } } : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    const sheet = String(app.files.get('packages/frontend/src/sheets/SalesByRegion.tsx'));
    expect(sheet).toContain("<Axis field={sales} ruler={{ color: '#595959', width: 2 }} />");
  });

  it("writes a divider's level, edges, color and pattern only where they differ from the library's", async () => {
    const dividers = [
      { shelf: 'rows', level: 1, edges: 'both', color: '#CBCBCB' },
      { shelf: 'columns', level: 0, edges: 'start', color: '#000000', pattern: 'dashed' },
    ] as const;
    const sheets = input.sheets.map((s) =>
      s.name === 'Sales by Region' && s.chart !== undefined ? { ...s, chart: { ...s.chart, dividers } } : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    const sheet = String(app.files.get('packages/frontend/src/sheets/SalesByRegion.tsx'));
    expect(sheet).toMatch(/import \{[^}]*\bDivider\b[^}]*\} from '@rayfin-migrate\/kit';/);
    expect(sheet).toContain('<Divider shelf="rows" level={1} />');
    expect(sheet).toContain('<Divider shelf="columns" edges="start" color="#000000" pattern="dashed" />');
  });

  it("gives a chart the table's fill where the worksheet sets one", async () => {
    const sheets = input.sheets.map((s) =>
      s.name === 'Sales by Region' && s.chart !== undefined ? { ...s, chart: { ...s.chart, background: 'transparent' } } : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    expect(String(app.files.get('packages/frontend/src/sheets/SalesByRegion.tsx'))).toMatch(/<(Chart|ScrollingTable)\b[^>]*\sbackground="transparent"/);
    expect(String((await assemble(input, defaultTemplate())).files.get('packages/frontend/src/sheets/SalesByRegion.tsx'))).not.toContain('background=');
  });

  it("gives a chart the pane border the workbook's theme draws", async () => {
    const sheets = input.sheets.map((s) =>
      s.name === 'Sales by Region' && s.chart !== undefined ? { ...s, chart: { ...s.chart, paneBorder: '#d7d7d7' } } : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    expect(String(app.files.get('packages/frontend/src/sheets/SalesByRegion.tsx'))).toMatch(/<(Chart|ScrollingTable)\b[^>]*\spaneBorder="#d7d7d7"/);
  });

  it("writes a scrolling table's row height only when it differs from the default", async () => {
    const table = async (rowHeight?: number): Promise<string> => {
      const sheets = input.sheets.map((s) => (s.name === 'Sales by Region' && rowHeight !== undefined ? { ...s, rowHeight } : s));
      const app = await assemble({ ...input, sheets }, defaultTemplate());
      return String(app.files.get('packages/frontend/src/sheets/SalesByRegion.tsx'));
    };
    const [set, defaulted, absent] = await Promise.all([table(26), table(20), table()]);
    expect(set).toMatch(/<ScrollingTable\b[^>]*\srowHeight=\{26\}/);
    for (const sheet of [defaulted, absent]) {
      expect(sheet).toContain('<ScrollingTable');
      expect(sheet).not.toContain('rowHeight');
    }
  });

  it('labels the marks the workbook names, stating only what differs from the library', async () => {
    const lines = { planLayer: 0, mark: 'line', labelMarks: { mode: 'lineEnds', first: false, last: true } } as const;
    const range = { planLayer: 0, mark: 'bar', labelMarks: { mode: 'range', min: true, max: true, scope: 'table', field: { field: 'sales', continuous: true } } } as const;
    const sheets = input.sheets.map((s) =>
      s.name === 'Sales by Region' && s.chart !== undefined ? { ...s, chart: { ...s.chart, layers: [...s.chart.layers, lines, range] } } : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    const sheet = String(app.files.get('packages/frontend/src/sheets/SalesByRegion.tsx'));
    expect(sheet).toContain("<Layer mark=\"line\" labelMarks={{ mode: 'lineEnds', first: false }} />");
    expect(sheet).toMatch(/<Layer mark="bar" labelMarks=\{\{ mode: 'range', scope: 'table', field: [^}]+\.continuous \}\} \/>/);
  });

  it('writes the label side only on the layer that sets it', async () => {
    const left = { planLayer: 0, mark: 'circle', labelSide: 'left' } as const;
    const automatic = { planLayer: 1, mark: 'shape' } as const;
    const sheets = input.sheets.map((s) =>
      s.name === 'Sales by Region' && s.chart !== undefined ? { ...s, chart: { ...s.chart, layers: [left, automatic] } } : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    const sheet = String(app.files.get('packages/frontend/src/sheets/SalesByRegion.tsx'));
    expect(sheet).toContain('<Layer mark="circle" labelSide="left" />');
    expect(sheet).toContain('<Layer mark="shape" />');
    expect(sheet.match(/labelSide=/g)).toHaveLength(1);
  });

  it('sizes a pie by the diameter the workbook fixes', async () => {
    const pie = { planLayer: 0, mark: 'pie', color: { kind: 'fixed', color: '#ffffff' }, pieDiameter: 0.3128 } as const;
    const sheets = input.sheets.map((s) =>
      s.name === 'Sales by Region' && s.chart !== undefined ? { ...s, chart: { ...s.chart, layers: [...s.chart.layers, pie] } } : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    const sheet = String(app.files.get('packages/frontend/src/sheets/SalesByRegion.tsx'));
    expect(sheet).toMatch(/<Layer mark="pie" color="#ffffff" size=\{0\.3128\} \/>/);
  });

  it('writes the size an axis has stored', async () => {
    const sheets = input.sheets.map((s) =>
      s.name === 'Sales by Region' && s.chart !== undefined ? { ...s, chart: { ...s.chart, axes: [{ field: 'sales', size: 24 }] } } : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    expect(String(app.files.get('packages/frontend/src/sheets/SalesByRegion.tsx'))).toContain('<Axis field={sales} size={24} />');
  });

  it('writes the height a column header has stored and the width a row header has stored', async () => {
    const sheets = input.sheets.map((s) =>
      s.name === 'Sales by Region' && s.chart !== undefined ? { ...s, chart: { ...s.chart, headers: [{ field: 'region', height: 32, width: 96 }] } } : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    expect(String(app.files.get('packages/frontend/src/sheets/SalesByRegion.tsx'))).toContain('<Header field={region} height={32} width={96} />');
  });

  it('writes a computed member order without its defaults', async () => {
    const withHeader = (sort: HeaderSort) =>
      input.sheets.map((s) => (s.name === 'Sales by Region' && s.chart !== undefined ? { ...s, chart: { ...s.chart, headers: [{ field: 'region', sort }] } } : s));
    const sheet = async (sort: HeaderSort) =>
      String((await assemble({ ...input, sheets: withHeader(sort) }, defaultTemplate())).files.get('packages/frontend/src/sheets/SalesByRegion.tsx'));
    expect(await sheet({ by: 'field', field: 'sales', direction: 'descending' })).toContain(
      "<Header field={region} order={{ by: sales, direction: 'descending' }} />",
    );
    expect(await sheet({ by: 'field', field: 'sales', aggregate: 'max', direction: 'ascending', nested: true })).toContain(
      "<Header field={region} order={{ by: sales, aggregate: 'max', nested: true }} />",
    );
    expect(await sheet({ by: 'field', field: 'sales', direction: 'descending', ties: 'descending' })).toContain(
      "<Header field={region} order={{ by: sales, direction: 'descending', ties: 'descending' }} />",
    );
    expect(await sheet({ by: 'member', direction: 'ascending' })).toContain("<Header field={region} order={{ by: 'member' }} />");
  });

  it('writes a member list that places the others before its last members', async () => {
    const sheet = async (header: { order?: string[]; orderLast?: string[] }) => {
      const sheets = input.sheets.map((s) =>
        s.name === 'Sales by Region' && s.chart !== undefined ? { ...s, chart: { ...s.chart, headers: [{ field: 'region', ...header }] } } : s,
      );
      return String((await assemble({ ...input, sheets }, defaultTemplate())).files.get('packages/frontend/src/sheets/SalesByRegion.tsx'));
    };
    expect(await sheet({ order: ['East'], orderLast: ['West'] })).toContain("<Header field={region} order={{ first: ['East'], last: ['West'] }} />");
    expect(await sheet({ orderLast: ['West'] })).toContain("<Header field={region} order={{ last: ['West'] }} />");
    expect(await sheet({ order: ['East'] })).toContain("<Header field={region} order={['East']} />");
  });

  // An unused declaration fails the app's typecheck and lint (gate G6).
  it('declares the members of Measure Values only in a sheet whose code reads them', async () => {
    const sheets = input.sheets.map((s) =>
      s.name === 'Sales Mix' && s.chart !== undefined
        ? {
            ...s,
            chart: {
              ...s.chart,
              rows: [{ kind: 'continuous' as const, field: 'avgSales' }],
              // Measure Values' default tooltip reads its members too.
              layers: s.chart.layers.map(({ tooltipText, ...l }) => {
                void tooltipText;
                return { ...l, measure: 'avgSales', detail: [] };
              }),
            },
          }
        : s,
    );
    const app = await assemble({ ...input, sheets }, defaultTemplate());
    const sheet = String(app.files.get('packages/frontend/src/sheets/SalesMix.tsx'));
    expect(sheet).not.toContain('measures');
    expect(sheet).not.toContain('unpivotedMeasures');
  });
  it('marks fixtures that do not hold what the workbook showed', async () => {
    const fixtures = (input.fixtures ?? []).map((f) =>
      f.query === 'monthly-sales'
        ? { ...f, rows: [], missing: { reason: 'dataNotCaptured', message: 'a story point returns no summary data' } }
        : f.query === 'sales-by-region'
          ? { ...f, missingColumns: ['[Region]'] }
          : f,
    );
    const app = await assemble({ ...input, fixtures }, defaultTemplate());
    const text = (path: string): string => {
      const content = app.files.get(path) ?? '';
      return typeof content === 'string' ? content : Buffer.from(content).toString('utf8');
    };
    const fixture = (query: string): unknown => JSON.parse(text(`packages/frontend/fixtures/${query}.json`));
    expect(fixture('monthly-sales')).toMatchObject({ rows: [], missing: { reason: 'dataNotCaptured' } });
    expect(fixture('sales-by-region')).toMatchObject({ missingColumns: ['[Region]'] });
    expect(fixture('totals')).not.toHaveProperty('missing');
    const readme = text('README.md');
    expect(readme).toContain('`packages/frontend/fixtures/monthly-sales.json`: no rows (dataNotCaptured: a story point returns no summary data)');
    expect(readme).toContain('`packages/frontend/fixtures/sales-by-region.json`: null values in `[Region]`');
  });

  it('draws a sheet over the mark budget in its test, as the app draws it: its first rows', async () => {
    const fixtures = (input.fixtures ?? []).map((f) =>
      f.query === 'monthly-sales' && f.scenario === undefined ? { ...f, rows: Array.from({ length: MARK_BUDGET + 1 }, () => f.rows[0] ?? []) } : f,
    );
    const app = await assemble({ ...input, fixtures }, defaultTemplate());
    const plain = await assemble(input, defaultTemplate());
    const sheet = input.sheets.find((s) => s.id === 'ws:Monthly Sales');
    const tests = [...app.files].filter(([path]) => path.includes('__tests__/') && path.endsWith('.test.tsx'));
    expect(tests.some(([, text]) => String(text).includes(`grammar.get('${sheet?.domId}')`))).toBe(true);
    for (const [path, text] of tests) expect(text, path).toEqual(plain.files.get(path));
  });

  // A test that renders a fixture made for the plan's reading under the date it runs on fails from
  // the day after generation: the fixture app and the tests must pin one reading, from one module.
  it('draws a grand total from its own query, sent in the request of its sheet', async () => {
    const totalOf = (sheetName: string, across: string, label: string): SheetTotal => {
      const sheet = input.sheets.find((s) => s.name === sheetName);
      const query = input.queries.find((q) => q.name === sheet?.query);
      if (query === undefined) throw new Error(sheetName);
      const fields = query.fields.filter((f) => f.key !== across);
      return { kind: 'rows', across: [across], label, query: { name: `${query.name}-total-rows`, export: `${query.export}TotalRows`, sheet: query.sheet, fields, dax: 'EVALUATE {1}' } };
    };
    const summary = totalOf('Segment Summary', 'segment', 'Grand Total');
    const card = totalOf('Totals', 'sales', 'Grand Total');
    const sheets = input.sheets.map((s) => (s.name === 'Segment Summary' ? { ...s, totals: [summary] } : s.name === 'Totals' ? { ...s, totals: [card] } : s));
    const requests = (input.requests ?? []).map((r) => (r.name === 'request-1' ? { ...r, issuers: [...r.issuers, { kind: 'query' as const, query: summary.query.name }] } : r));
    const app = await assemble({ ...input, sheets, requests }, defaultTemplate());
    const sheet = String(app.files.get('packages/frontend/src/sheets/SegmentSummary.tsx')).replace(/\s+/g, ' ');
    expect(sheet).toContain("import { segmentSummaryTotalRows } from '../queries/segment-summary-total-rows';");
    expect(sheet).toContain('const segmentSummaryTotalRowsState = useQuery(segmentSummaryTotalRows);');
    // The sheet waits for its total as for its own rows, and draws without it when it fails.
    expect(sheet).toContain("if (segmentSummaryTotalRowsState.status === 'loading') return <SheetStatus state={segmentSummaryTotalRowsState} />;");
    expect(sheet).toContain("totals={[ { rows: segmentSummaryTotalRowsState.status === 'success' ? segmentSummaryTotalRowsState.rows : [], across: [segment], }, ]}");
    const module = String(app.files.get('packages/frontend/src/queries/segment-summary-total-rows.ts'));
    expect(module).toContain("name: 'segment-summary-total-rows',");
    expect(module).toContain('The marks of the row of grand totals below the table');
    expect(module).not.toContain('segment: {');
    expect(app.files.get('packages/frontend/src/queries/segment-summary-total-rows.dax')).toBe('EVALUATE {1}\n');
    expect(String(app.files.get('packages/frontend/src/queries/request-1.ts'))).toContain('segmentSummaryTotalRows');
    // A KPI card draws no total, so its total has no module.
    expect(app.files.has('packages/frontend/src/queries/totals-total-rows.ts')).toBe(false);
    expect(String(app.files.get('packages/frontend/src/sheets/Totals.tsx'))).not.toContain('totals=');

    const labelled = await assemble({ ...input, sheets: input.sheets.map((s) => (s.name === 'Segment Summary' ? { ...s, totals: [{ ...summary, label: 'All segments' }] } : s)) }, defaultTemplate());
    expect(String(labelled.files.get('packages/frontend/src/sheets/SegmentSummary.tsx')).replace(/\s+/g, ' ')).toContain("across: [segment], label: 'All segments', }, ]}");
  });

  it('pins the clock the plan read for its fixture app and its tests from one module, and tests on another day', async () => {
    const app = await assemble(input, defaultTemplate());
    const text = (path: string): string => String(app.files.get(`packages/frontend/${path}`));
    expect(text('src/fixture/clock.ts')).toContain("clock.pin(PLAN_READING);");
    expect(text('src/fixture/main.tsx')).toContain("import './clock';");
    expect(text('src/fixture/main.tsx')).not.toContain('clock.pin(');
    expect(text('src/__tests__/setup.ts')).toContain("import '../fixture/clock';");
    expect(text('src/__tests__/clock.test.ts')).toContain('vi.setSystemTime(');
    expect(text('src/__tests__/clock.test.ts')).toContain("import './Details.test';");
  });

  it('keeps the template test setup and writes no clock module when no query reads the clock', () => {
    const timeless = { ...input, inputs: (input.inputs ?? []).filter(({ input: i }) => i.kind !== 'clock') };
    const files = derivedFiles(timeless, defaultTemplate());
    const skeleton = directoryTemplate(join(repo, 'examples', 'skeleton-app'));
    const setup = 'packages/frontend/src/__tests__/setup.ts';
    expect(Buffer.compare(Buffer.from(files.get(setup) ?? ''), skeleton(setup))).toBe(0);
    const app = appFiles(timeless, { unsupported: false, legends: { color: false, size: false, shape: false, untitled: false, styled: false, faded: false } });
    expect(app.has('packages/frontend/src/fixture/clock.ts')).toBe(false);
    expect(app.get('packages/frontend/src/fixture/main.tsx')).not.toContain("import './clock';");
  });
});
