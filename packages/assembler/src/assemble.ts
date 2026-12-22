// The assembler: an assembly input in, the app's source tree out, as a map from paths (relative to
// the app root, `/`-separated) to contents. Deterministic: the same input and template give the same
// bytes.

import { format } from 'prettier';

import { dashboardModule, legendOpacity, ZONE_KINDS } from './dashboard.js';
import { GEOGRAPHY_LICENCE, isUsCensusOutline, libraryFonts, libraryGeography, namedFamilies, THEME, themeFonts, US_CENSUS_LICENCE, type FontReader } from './fonts.js';
import { filledAreas, regionIndex, regionsModule, REGIONS_MODULE } from './geo.js';
import type { AppInput, AppSelection, ChartSpec, Diagnostic, Fixture, QueryModule } from './input.js';
import { MEASURE_NAMES_HOOK, measureNamesBinding, measureNamesLegend, type MeasureNamesBinding } from './measureNames.js';
import { actionsModule, clockModule, clockZone, filterInputs, filtersModule, parameterInputs, parametersModule } from './module.js';
import { appFiles, derivedFiles, FRONTEND, PRETTIER } from './project.js';
import { domainModule, isUnwritten, queryModule, queryText, totalModule } from './query.js';
import { fusedModule, requestModule, requestsIndex, requestsOver } from './request.js';
import { composite, render, type LibraryLayer, type SheetRendering } from './select.js';
import { drawsTotals, reason, scaleModule, sheetModule } from './sheet.js';
import { SHELL_FILES, TEMPLATE_COPYRIGHT, type TemplateReader } from './template.js';
import { CLOCK_TEST, clockTest, dashboardTest, DRAWING, DRAWING_HELPER } from './tests.js';

/**
 * How a file came to be: copied from the template, derived from it, written, recorded data, or
 * copied from the component library (its fonts), or left for finishing.
 */
export type FileKind = 'template' | 'derived' | 'emitted' | 'data' | 'library' | 'finishing';

export interface SourceMapFile {
  readonly path: string;
  readonly kind: FileKind;
  /** The source objects the file comes from. */
  readonly nodes?: readonly string[];
}

/** How one worksheet is drawn. */
export interface SheetReport {
  readonly sheet: string;
  readonly name: string;
  readonly component: string;
  readonly layer: LibraryLayer;
  readonly composite?: string;
  /** The composite draws the sheet as a chart of the grammar: the gates check it as they check the grammar's charts. */
  readonly grammar?: true;
  /** Why a placeholder stands in for the sheet. */
  readonly blockers?: readonly string[];
}

/** `migration/source-map.json`. */
export interface SourceMap {
  readonly version: 1;
  readonly workbook: string;
  readonly app: string;
  readonly layers: Readonly<Record<LibraryLayer, number>>;
  readonly sheets: readonly SheetReport[];
  readonly files: readonly SourceMapFile[];
  readonly diagnostics: readonly Diagnostic[];
}

export interface AssembledApp {
  /** File contents by path. */
  readonly files: ReadonlyMap<string, string | Uint8Array>;
  readonly sourceMap: SourceMap;
}

export const SOURCE_MAP = 'migration/source-map.json';

/** Extensions prettier formats; emitted files with these are formatted and format-checked. */
export const FORMATTED = /\.(?:tsx?|jsx?|json)$/;

/** Formats one emitted file as the app's prettier configuration does. */
export function formatSource(path: string, text: string): Promise<string> {
  return format(text, { ...PRETTIER, filepath: path });
}

/** A scenario id as a folder name: characters other than letters, digits, `-`, `_` and `.` as `~` and their code. */
function folder(scenario: string): string {
  return scenario.replace(/[^A-Za-z0-9_.-]/gu, (ch) => `~${(ch.codePointAt(0) ?? 0).toString(16)}~`);
}

/** Whether a legend zone shows the sheet's colour scale, or the field it sizes or shapes its marks by. */
function showsLegend(input: AppInput, sheet: string): boolean {
  const scales = new Set((input.scales ?? []).filter((s) => s.sheet === sheet).map((s) => s.name));
  return input.dashboards.some((d) =>
    d.zones.some(({ content }) => (content.kind === 'legend' && scales.has(content.scale)) || (content.kind === 'fieldLegend' && content.sheet === sheet)),
  );
}

/**
 * Where a fixture is: `fixtures/<query>.json` for the dashboard as it opens, and
 * `fixtures/scenarios/<scenario>/<query>.json` for a query that reads inputs, answered in another
 * captured state.
 */
function fixturePath(fixture: Fixture): string {
  const dir = fixture.scenario === undefined ? 'fixtures' : `fixtures/scenarios/${folder(fixture.scenario)}`;
  return `${FRONTEND}/${dir}/${fixture.query}.json`;
}

/** A fixture as the fixture executor reads it: a result table, with the text it answers when that is checked. */
function fixtureJson(fixture: Fixture): string {
  const columns = fixture.columns.map((name) => ({ name }));
  const { dax, rows, missing, missingColumns } = fixture;
  return JSON.stringify({ columns, rows, missing, missingColumns, dax });
}

/** Builds the app's source tree. */
export async function assemble(
  input: AppInput,
  template: TemplateReader,
  fonts: FontReader = libraryFonts(),
  geography: FontReader = libraryGeography(),
): Promise<AssembledApp> {
  const src = (file: string, extension: string): string => `${FRONTEND}/src/${file}.${extension}`;
  const entries: { path: string; kind: FileKind; nodes?: readonly string[]; content: string | Uint8Array }[] = [];
  const add = (path: string, kind: FileKind, content: string | Uint8Array, nodes?: readonly string[]): void => {
    if (entries.some((e) => e.path === path)) throw new Error(`two files at ${path}`);
    entries.push(nodes === undefined ? { path, kind, content } : { path, kind, content, nodes });
  };

  for (const path of SHELL_FILES) add(path, 'template', template(path));
  for (const [path, content] of derivedFiles(input, template)) add(path, 'derived', content);

  const renderings = new Map<string, SheetRendering>();
  const queries = new Map(input.queries.map((q) => [q.name, q]));
  const queryOf = (name: string): QueryModule => {
    const query = queries.get(name);
    if (query === undefined) throw new Error(`no query module ${name}`);
    return query;
  };
  for (const sheet of input.sheets) renderings.set(sheet.id, render(sheet, queryOf(sheet.query)));

  const scales = input.scales ?? [];
  const selections = new Map((input.selections ?? []).map((s) => [s.sheet, s]));
  const selectionOf = (sheet: string): AppSelection | undefined => selections.get(sheet);
  const actions = input.actions ?? [];
  const highlighted = new Set<string>();
  for (const action of actions) {
    if (action.kind !== 'highlight') continue;
    for (const target of action.targets) if (target.fields.some((f) => f !== null)) highlighted.add(target.sheet);
  }
  const reports: SheetReport[] = [];
  const emitted = new Map<string, { readonly query: QueryModule; readonly sheet: string }>();
  const measureNames = new Map<string, MeasureNamesBinding>();
  for (const sheet of input.sheets) {
    const rendering = renderings.get(sheet.id);
    if (rendering === undefined) continue;
    const query = queryOf(sheet.query);
    const binding = rendering.layer !== 'placeholder' && !('kpi' in rendering) && !('valueCard' in rendering) && rendering.chart.map === undefined
      ? measureNamesBinding(query, rendering.chart.measureValues, input.inputs ?? [])
      : undefined;
    if (binding !== undefined) measureNames.set(sheet.id, binding);
    const placed = (flag: 'untitled' | 'standard'): boolean => input.dashboards.some((d) => d.zones.some((z) => z.content.kind === 'sheet' && z.content.sheet === sheet.id && z.content[flag] === true));
    add(src(sheet.file, 'tsx'), 'emitted', sheetModule(sheet, query, rendering, scales, input.inputs, placed('untitled'), placed('standard'), selectionOf(sheet.id), highlighted.has(sheet.id), binding), [sheet.id]);
    if (query.remainder !== undefined) add(src(`queries/${query.name}.remainder`, 'md'), 'emitted', query.remainder, [sheet.id]);
    const emitQuery = (): void => {
      emitted.set(query.name, { query, sheet: sheet.id });
      add(src(`queries/${query.name}`, 'ts'), 'emitted', queryModule(query, sheet.name, input.inputs ?? [], input.locale), [sheet.id]);
      if (!isUnwritten(query)) add(src(`queries/${query.name}`, 'dax'), 'emitted', queryText(query), [sheet.id]);
      for (const fixture of (input.fixtures ?? []).filter((f) => f.query === query.name)) {
        add(fixturePath(fixture), 'data', fixtureJson(fixture), [sheet.id]);
      }
    };
    const emitScales = (chart: ChartSpec): void => {
      for (const scale of scales.filter((s) => s.sheet === sheet.id && s.file !== sheet.file)) {
        add(src(scale.file, 'ts'), 'emitted', scaleModule(scale, query, sheet.name, chart.measureValues), [sheet.id]);
      }
    };
    if (rendering.layer === 'placeholder') {
      reports.push({ sheet: sheet.id, name: sheet.name, component: sheet.component, layer: 'placeholder', blockers: rendering.blockers.map(reason) });
      // A sheet refused for its layout keeps its chart, and a legend of its still reads its query.
      if (sheet.chart !== undefined && showsLegend(input, sheet.id)) {
        emitQuery();
        emitScales(sheet.chart);
      }
      continue;
    }
    reports.push(
      rendering.layer === 'composite'
        ? { sheet: sheet.id, name: sheet.name, component: sheet.component, layer: 'composite', ...compositeReport(rendering) }
        : { sheet: sheet.id, name: sheet.name, component: sheet.component, layer: 'grammar' },
    );
    emitQuery();
    for (const total of drawsTotals(rendering) ? (sheet.totals ?? []) : []) {
      const t = total.query;
      emitted.set(t.name, { query: t, sheet: sheet.id });
      add(src(`queries/${t.name}`, 'ts'), 'emitted', totalModule(total, sheet.name, input.inputs ?? [], input.locale), [sheet.id]);
      add(src(`queries/${t.name}`, 'dax'), 'emitted', queryText(t), [sheet.id]);
      for (const fixture of (input.fixtures ?? []).filter((f) => f.query === t.name)) add(fixturePath(fixture), 'data', fixtureJson(fixture), [sheet.id]);
    }
    emitScales(rendering.chart);
  }

  const sheetNames = new Map(input.sheets.map((s) => [s.id, s.name]));
  for (const domain of input.domains ?? []) {
    const query = domain.query;
    const filter = (input.inputs ?? []).find((p) => p.key === domain.input)?.input.id;
    const nodes = filter === undefined ? [query.sheet] : [query.sheet, filter];
    add(src(`queries/${query.name}`, 'ts'), 'emitted', domainModule(domain, sheetNames.get(query.sheet) ?? query.sheet, input.inputs ?? []), nodes);
    if (!isUnwritten(query)) add(src(`queries/${query.name}`, 'dax'), 'emitted', queryText(query), nodes);
    for (const fixture of (input.fixtures ?? []).filter((f) => f.query === query.name)) add(fixturePath(fixture), 'data', fixtureJson(fixture), nodes);
  }

  const { fused, requests } = requestsOver(input, new Set(emitted.keys()));
  const modules = new Map([...emitted].map(([name, { query }]) => [name, query]));
  const sheetsOf = (names: readonly string[]): string[] => names.flatMap((n) => {
    const sheet = emitted.get(n)?.sheet;
    return sheet === undefined ? [] : [sheet];
  });
  for (const group of fused) {
    add(src(`queries/${group.name}`, 'ts'), 'emitted', fusedModule(group, modules, input.inputs ?? []), [group.dashboard, ...sheetsOf(group.members)]);
  }
  const fusedByName = new Map(fused.map((f) => [f.name, f]));
  for (const request of requests) {
    add(src(`queries/${request.name}`, 'ts'), 'emitted', requestModule(request, modules, fusedByName), [request.dashboard]);
  }
  if (requests.length > 0) add(src('queries/requests', 'ts'), 'emitted', requestsIndex(requests), [...new Set(requests.map((r) => r.dashboard))]);
  let unsupported = reports.some((r) => r.layer === 'placeholder');
  const legends = { color: false, size: false, shape: false, untitled: false, styled: false, measureNames: false, faded: false };
  const waiting: string[] = [];
  for (const dashboard of input.dashboards) {
    for (const zone of dashboard.zones) {
      if (zone.content.kind === 'placeholder' || !ZONE_KINDS.has(zone.content.kind)) unsupported = true;
      if (zone.content.kind === 'legend' || zone.content.kind === 'fieldLegend') {
        legends[zone.content.kind === 'legend' ? 'color' : zone.content.channel] = true;
        legends.untitled ||= zone.content.untitled === true;
        legends.styled ||= zone.content.title !== undefined;
        if (zone.content.kind === 'legend') {
          const { scale } = zone.content;
          const declared = scales.find((s) => s.name === scale);
          legends.measureNames ||= declared !== undefined && measureNamesLegend(declared, measureNames) !== undefined;
          legends.faded ||= declared !== undefined && legendOpacity(input, declared) !== undefined;
        }
      }
    }
    add(src(dashboard.file, 'tsx'), 'emitted', dashboardModule(input, dashboard, measureNames), [dashboard.id, ...dashboard.zones.map((z) => z.zone)]);
    const test = dashboardTest(input, dashboard, renderings);
    add(src(`__tests__/${dashboard.component}.test`, 'tsx'), 'emitted', test.code, [dashboard.id]);
    if (test.waits) waiting.push(dashboard.id);
  }
  if (waiting.length > 0) add(src(DRAWING, 'ts'), 'emitted', DRAWING_HELPER, waiting);
  const clockTests = clockTest(input, emitted);
  if (clockTests !== undefined) add(src(CLOCK_TEST, 'ts'), 'emitted', clockTests.code, clockTests.nodes);
  for (const asset of input.assets ?? []) {
    add(`${FRONTEND}/src/assets/${asset.file}`, 'data', Buffer.from(asset.base64, 'base64'), [asset.source]);
  }
  const parameters = parameterInputs(input.inputs ?? []);
  for (const parameter of parameters) {
    const opening = parameter.opening;
    if (opening?.kind !== 'query') continue;
    const nodes = [parameter.input.id];
    add(src(`queries/${opening.query}`, 'dax'), 'emitted', opening.dax, nodes);
    for (const fixture of (input.fixtures ?? []).filter((f) => f.query === opening.query)) add(fixturePath(fixture), 'data', fixtureJson(fixture), nodes);
  }
  if (parameters.length > 0) add(src('state/parameters', 'ts'), 'emitted', parametersModule(parameters), parameters.map((p) => p.input.id));
  const filters = filterInputs(input.inputs ?? []);
  if (filters.length > 0) add(src('state/filters', 'ts'), 'emitted', filtersModule(filters), filters.map((f) => f.input.id));
  if (measureNames.size > 0) add(src('state/measureNames', 'ts'), 'emitted', MEASURE_NAMES_HOOK, [...measureNames.keys()]);
  if (actions.length > 0) {
    add(src('state/actions', 'ts'), 'emitted', actionsModule(actions, input.selections ?? [], input.sheets, input.inputs ?? []), actions.map((a) => a.id));
  }
  const zone = clockZone(input.inputs ?? []);
  if (zone !== undefined) {
    const clocks = (input.inputs ?? []).filter((p) => p.input.kind === 'clock');
    add(src('state/clock', 'ts'), 'emitted', clockModule(zone), clocks.map((p) => p.input.id));
  }
  const text = (content: string | Uint8Array): string => (typeof content === 'string' ? content : new TextDecoder().decode(content));
  const licensed = entries
    .filter((e) => e.kind !== 'emitted' && e.path !== 'LICENSE' && text(e.content).includes(TEMPLATE_COPYRIGHT))
    .map((e) => e.path)
    .sort();
  for (const [path, content] of appFiles(input, { unsupported, legends, requests: requests.length > 0, licensed })) add(path, 'emitted', content);
  const families = namedFamilies({ ...input, fixtures: undefined, assets: undefined });
  for (const [path, content] of themeFonts(fonts, families)) {
    add(`${FRONTEND}/src/${THEME}/${path}`, path.endsWith('.css') ? 'emitted' : 'library', content);
  }

  // Outlines of the experimental maps, with their licence: only in an app that draws a map.
  const outlines = new Map<string, string[]>();
  for (const sheet of input.sheets) {
    const map = sheet.chart?.map;
    if (map === undefined || renderings.get(sheet.id)?.layer === 'placeholder') continue;
    for (const file of [...filledAreas(map), ...(map.background === undefined ? [] : [map.background]), ...(map.basemap?.borders ?? [])]) {
      outlines.set(file, [...(outlines.get(file) ?? []), sheet.id]);
    }
  }
  if (outlines.size > 0) {
    for (const [file, nodes] of outlines) add(`${FRONTEND}/src/geo/${file}`, 'library', geography(file), nodes);
    add(`${FRONTEND}/src/geo/${GEOGRAPHY_LICENCE}`, 'library', geography(GEOGRAPHY_LICENCE));
    if ([...outlines.keys()].some(isUsCensusOutline)) {
      add(`${FRONTEND}/src/geo/${US_CENSUS_LICENCE}`, 'library', geography(US_CENSUS_LICENCE));
    }
  }
  const regions = regionIndex(input, (sheet) => renderings.get(sheet)?.layer !== 'placeholder');
  if (regions.size > 0) {
    const users = input.sheets.filter((s) => s.chart?.map?.regions !== undefined).map((s) => s.id);
    for (const file of new Set([...regions.values()].flat())) {
      if (!outlines.has(file)) add(`${FRONTEND}/src/geo/${file}`, 'library', geography(file), users);
    }
    add(src(REGIONS_MODULE, 'ts'), 'emitted', regionsModule(regions), users);
  }
  const layers: Record<LibraryLayer, number> = { composite: 0, grammar: 0, placeholder: 0 };
  for (const report of reports) layers[report.layer] += 1;
  const files: SourceMapFile[] = [...entries.map(({ path, kind, nodes }) => ({ path, kind, nodes })), { path: SOURCE_MAP, kind: 'emitted' as const, nodes: undefined }]
    .map(({ path, kind, nodes }) => (nodes === undefined ? { path, kind } : { path, kind, nodes }))
    .sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  const sourceMap: SourceMap = { version: 1, workbook: input.workbook, app: input.app.package, layers, sheets: reports, files, diagnostics: input.diagnostics };

  const out = new Map<string, string | Uint8Array>();
  for (const entry of [...entries, { path: SOURCE_MAP, kind: 'emitted' as const, content: JSON.stringify(sourceMap) }].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0))) {
    const formatted = (entry.kind === 'emitted' || entry.kind === 'data') && typeof entry.content === 'string' && FORMATTED.test(entry.path);
    out.set(entry.path, formatted && typeof entry.content === 'string' ? await formatSource(entry.path, entry.content) : entry.content);
  }
  return { files: out, sourceMap };
}

/** The report's fields naming the composite that draws a sheet. */
function compositeReport(rendering: SheetRendering): { composite: string; grammar?: true } {
  const drawn = composite(rendering);
  if (drawn === undefined) throw new Error('not a composite');
  return drawn.grammar ? { composite: drawn.name, grammar: true } : { composite: drawn.name };
}
