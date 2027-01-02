// App-level files: the package manifests and configuration derived from the template, the app
// component and the workbook page, fixture mode, the shared components, the connector wiring and
// the README.

import { doc, Imports, literal, relative, str } from './code.js';
import { isTab, type AppInput } from './input.js';
import { readsUnwritten } from './query.js';
import type { TemplateReader } from './template.js';

/** Where the frontend package lives in the app. */
export const FRONTEND = 'packages/frontend';

/** The skeleton's names, which derived files replace. */
const SKELETON = { package: 'skeleton-app', connector: 'salesmodel', schema: 'Salesmodel', env: 'SKELETON_' } as const;

/** Replaces every occurrence of a pattern, failing when the template no longer contains it. */
function replace(text: string, path: string, from: string, to: string): string {
  if (!text.includes(from)) throw new Error(`template ${path} no longer contains ${JSON.stringify(from)}`);
  return text.replaceAll(from, to);
}

function read(template: TemplateReader, path: string): string {
  return template(path).toString('utf8');
}

const pascal = (name: string): string => name.charAt(0).toUpperCase() + name.slice(1);

/** Files derived from template files by small, checked edits. */
export function derivedFiles(input: AppInput, template: TemplateReader): Map<string, string> {
  const { app } = input;
  const frontend = `@${app.package}/frontend`;
  const out = new Map<string, string>();

  const root = JSON.parse(read(template, 'package.json')) as Record<string, unknown> & { scripts: Record<string, string> };
  const rootScripts: Record<string, string> = {};
  for (const [name, command] of Object.entries(root.scripts)) {
    rootScripts[name] = command.replaceAll(`@${SKELETON.package}/frontend`, frontend);
    if (name === 'build:fabric') rootScripts['build:fixture'] = `npm run -w ${frontend} build:fixture`;
  }
  out.set('package.json', json({ ...root, name: app.package, description: `${app.title}, migrated from Tableau by rayfin-migrate.`, scripts: rootScripts }));

  const path = `${FRONTEND}/package.json`;
  const pkg = JSON.parse(read(template, path)) as Record<string, unknown> & { scripts: Record<string, string> };
  const scripts: Record<string, string> = {};
  for (const [name, command] of Object.entries(pkg.scripts)) {
    scripts[name] = command;
    if (name === 'dev') scripts['dev:fixture'] = 'vite --config vite.fixture.config.ts';
    if (name === 'build:fabric') scripts['build:fixture'] = 'vite build --config vite.fixture.config.ts';
  }
  out.set(path, json({ ...pkg, name: frontend, scripts }));

  const eslint = `${FRONTEND}/eslint.config.js`;
  out.set(eslint, replace(read(template, eslint), eslint, "      'dist',\n", "      'dist',\n      'dist-fixture',\n"));

  let ignore = read(template, '.gitignore');
  ignore = replace(ignore, '.gitignore', 'dist\n', 'dist\ndist-fixture\n');
  ignore = replace(ignore, '.gitignore', '\n\n# Local model deployment output\nmodel/.out/', '\n');
  out.set('.gitignore', ignore);

  const setup = `${FRONTEND}/src/__tests__/setup.ts`;
  out.set(setup, testSetup(read(template, setup), setup, clockReading(input) !== undefined));

  const html = `${FRONTEND}/index.html`;
  out.set(html, replace(read(template, html), html, '<title>Fabric App</title>', `<title>${escapeHtml(app.title)}</title>`));

  const yml = 'rayfin/rayfin.yml';
  let manifest = read(template, yml);
  manifest = replace(manifest, yml, `id: ${SKELETON.package}\n`, `id: ${app.package}\n`);
  manifest = replace(manifest, yml, `name: ${SKELETON.package}\n`, `name: ${app.package}\n`);
  manifest = replace(manifest, yml, `- name: ${SKELETON.connector}\n`, `- name: ${app.connector}\n`);
  manifest = replace(manifest, yml, `\${${SKELETON.env}`, `\${${app.envPrefix}_`);
  out.set(yml, manifest);

  const env = 'rayfin/.env.example';
  out.set(env, replace(read(template, env), env, SKELETON.env, `${app.envPrefix}_`));

  const schemaFrom = `rayfin/connectors/${SKELETON.connector}/schema.ts`;
  out.set(`rayfin/connectors/${app.connector}/schema.ts`, connectorNames(read(template, schemaFrom), schemaFrom, app.connector));
  for (const file of [`${FRONTEND}/src/lib/connectors.ts`, `${FRONTEND}/src/lib/semantic-model.ts`]) {
    out.set(file, connectorNames(read(template, file), file, app.connector));
  }
  return out;
}

function connectorNames(text: string, path: string, connector: string): string {
  const renamed = replace(text, path, SKELETON.connector, connector);
  return renamed.includes(SKELETON.schema) ? renamed.replaceAll(SKELETON.schema, pascal(connector)) : renamed;
}

function json(value: unknown): string {
  return `${JSON.stringify(value, null, 2)}\n`;
}

function escapeHtml(text: string): string {
  return text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
}

/** The prettier options of every emitted module; written to the app as `.prettierrc.json`. */
export const PRETTIER = { printWidth: 120, singleQuote: true, trailingComma: 'all' } as const;

/** Files the assembler writes from scratch, independent of the sheets. */
export function appFiles(
  input: AppInput,
  uses: { readonly unsupported: boolean; readonly legends: LegendUses; readonly requests?: boolean; readonly licensed?: readonly string[] },
): Map<string, string> {
  const out = new Map<string, string>();
  const src = `${FRONTEND}/src`;
  out.set('.prettierrc.json', json(PRETTIER));
  out.set(`${src}/App.tsx`, app(uses.requests === true));
  out.set(`${src}/Workbook.tsx`, workbook(input));
  out.set(`${src}/fixture/executor.ts`, fixtureExecutor());
  out.set(`${src}/fixture/live.ts`, liveExecutor());
  const reading = clockReading(input);
  const unwritten = input.dashboards.some((dashboard) => readsUnwritten(input, dashboard));
  out.set(`${src}/fixture/main.tsx`, fixtureMain(reading !== undefined, uses.requests === true, unwritten));
  if (reading !== undefined) out.set(`${src}/${FIXTURE_CLOCK}.ts`, fixtureClock(reading));
  out.set(`${FRONTEND}/fixture.html`, fixtureHtml(input));
  out.set(`${FRONTEND}/vite.fixture.config.ts`, fixtureConfig());
  if (uses.unsupported) out.set(`${src}/components/Unsupported.tsx`, unsupported());
  if (uses.legends.color || uses.legends.size || uses.legends.shape) out.set(`${src}/components/SheetLegend.tsx`, sheetLegend(uses.legends));
  out.set('README.md', readme(input, uses.licensed ?? []));
  return out;
}

/** The switch that sends every query alone (`?requests=off`), to compare with the requests. */
export const REQUESTS_OFF = 'requests=off';

function app(requests: boolean): string {
  if (!requests) {
    return `import { QueryProvider } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { executeSemanticModelQuery } from './lib/semantic-model';
import { Workbook } from './Workbook';

/** The workbook as an app: its dashboards, every query read through the app's connector. */
export default function App(): ReactElement {
  return (
    <QueryProvider executor={executeSemanticModelQuery}>
      <Workbook />
    </QueryProvider>
  );
}
`;
  }
  return `import { QueryProvider, type QueryRequests } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { executeSemanticModelQuery, sendSemanticModelRequest } from './lib/semantic-model';
import { requests } from './queries/requests';
import { Workbook } from './Workbook';

/**
 * What each dashboard sends together (\`queries/requests.ts\`): the queries its sheets want at one
 * moment go to the model as one request. \`?${REQUESTS_OFF}\` sends every query alone instead.
 */
const together: QueryRequests | undefined =
  new URLSearchParams(window.location.search).get('requests') === 'off'
    ? undefined
    : { modules: requests, transport: sendSemanticModelRequest };

/** The workbook as an app: its dashboards, every query read through the app's connector. */
export default function App(): ReactElement {
  return (
    <QueryProvider executor={executeSemanticModelQuery} requests={together}>
      <Workbook />
    </QueryProvider>
  );
}
`;
}

const PAGE = 'flex min-h-screen items-start justify-center overflow-auto bg-background p-6 text-foreground';

function workbook(input: AppInput): string {
  const imports = new Imports().type('react', 'ReactElement');
  for (const d of input.dashboards) imports.value(relative('Workbook', d.file), d.component);
  const [first, ...rest] = input.dashboards;
  const tabs = input.dashboards.some(isTab);
  if (first === undefined) {
    return `${imports.toString()}

${doc('The workbook publishes no dashboard.')}
export function Workbook(): ReactElement {
  return <main className="${PAGE}" />;
}
`;
  }
  if (rest.length === 0) {
    return `${imports.toString()}

${doc(`The workbook's ${isTab(first) ? 'worksheet' : 'dashboard'}, ${literal(first.name)}.`)}
export function Workbook(): ReactElement {
  return (
    <main className="${PAGE}">
      <${first.component} />
    </main>
  );
}
`;
  }
  imports.value('@rayfin-migrate/kit', 'dashboardHref', 'useDashboardRoute');
  const links = input.dashboards.map((d) => `{ id: ${str(d.domId)}, name: ${str(d.name)} }`).join(', ');
  const what = tabs ? 'dashboards and worksheet tabs in tab order,' : 'dashboards,';
  const cases = rest.map((d) => `    case ${str(d.domId)}:\n      return <${d.component} />;`).join('\n');
  return `${imports.toString()}

const pages = [${links}];

function Current({ id }: { readonly id: string }): ReactElement {
  switch (id) {
${cases}
    default:
      return <${first.component} />;
  }
}

${doc(`The workbook's ${what} one at a time: the page's hash (\`#<page id>\`) names the one shown.`)}
export function Workbook(): ReactElement {
  const shown = useDashboardRoute(pages.map((page) => page.id));
  return (
    <main className="flex min-h-screen flex-col items-center gap-4 overflow-auto bg-background p-6 text-foreground">
      <nav aria-label="${tabs ? 'Sheets' : 'Dashboards'}" className="flex gap-4 text-sm">
        {pages.map((page) => (
          <a key={page.id} href={dashboardHref(page.id)} aria-current={page.id === shown ? 'page' : undefined}>
            {page.name}
          </a>
        ))}
      </nav>
      <Current id={shown} />
    </main>
  );
}
`;
}

/** Text in a fixture module that the production build must never contain. */
export const FIXTURE_MARKER = 'no fixture for query';

function fixtureExecutor(): string {
  return `import type { QueryExecutor, TabularResult } from '@rayfin-migrate/kit';

/** A fixture: Tableau's rows, and for a query that reads inputs, the text they answer. */
type Fixture = TabularResult & { readonly dax?: string };

const fixtures = import.meta.glob<Fixture>(['../../fixtures/*.json', '../../fixtures/scenarios/*/*.json'], { import: 'default' });

/**
 * Answers each query with the rows the workbook showed for its sheet, recorded in
 * \`fixtures/<query>.json\`; a query that reads inputs, only for the text a fixture answers (the
 * dashboard as it opens, or a captured scenario's state in \`fixtures/scenarios/<scenario>/\`). Used
 * by the tests and by fixture mode, never by the production build.
 */
export const fixtureExecutor: QueryExecutor = async ({ name, dax }) => {
  const paths = Object.keys(fixtures)
    .filter((path) => path.endsWith(\`/\${name}.json\`))
    .sort((a, b) => a.split('/').length - b.split('/').length || (a < b ? -1 : a > b ? 1 : 0));
  for (const path of paths) {
    const load = fixtures[path];
    if (load === undefined) continue;
    const fixture = await load();
    if (fixture.dax === undefined || fixture.dax === dax) return fixture;
  }
  throw new Error(\`${FIXTURE_MARKER} \${name}\${paths.length > 0 ? ' in this state' : ''}\`);
};
`;
}

/** The path, on the page's own origin, of the gate harness's validation endpoint (live mode). */
export const LIVE_ENDPOINT = '/__rfm/query';

function liveExecutor(): string {
  return `import type { QueryExecutor, TabularResult } from '@rayfin-migrate/kit';

function isTabular(value: unknown): value is TabularResult {
  if (typeof value !== 'object' || value === null) return false;
  const { columns, rows } = value as { columns?: unknown; rows?: unknown };
  return (
    Array.isArray(columns) &&
    columns.every((c: unknown) => typeof c === 'object' && c !== null && typeof (c as { name?: unknown }).name === 'string') &&
    Array.isArray(rows) &&
    rows.every((r: unknown) => Array.isArray(r))
  );
}

/**
 * Live mode of the gate harness (\`fixture.html?data=live\`): sends each query's name and DAX to the
 * harness's validation endpoint on the page's own origin, which runs it on the semantic model and
 * answers with the result. The page holds no token. Never part of the production build.
 */
export const liveExecutor: QueryExecutor = async ({ name, dax }) => {
  const response = await fetch('${LIVE_ENDPOINT}', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ name, dax }),
  });
  if (!response.ok) throw new Error(\`live query \${name}: \${response.status} \${await response.text()}\`);
  const result: unknown = await response.json();
  if (!isTabular(result)) throw new Error(\`live query \${name}: the answer is not a table\`);
  return result;
};
`;
}

/** The clock reading the data plan was made under (`YYYY-MM-DDTHH:MM:SS`), when a module reads the clock. */
function clockReading(input: AppInput): string | undefined {
  let reading: string | undefined;
  for (const { input: i } of input.inputs ?? []) {
    if (i.kind !== 'clock' || (i.default.kind !== 'date' && i.default.kind !== 'dateTime')) continue;
    if (i.default.kind === 'dateTime') return i.default.value;
    reading = `${i.default.value}T00:00:00`;
  }
  return reading;
}

/** Where the clock is pinned for fixture mode and the tests, under `src/`: one reading for both. */
export const FIXTURE_CLOCK = 'fixture/clock';

/**
 * `src/fixture/clock.ts`: the clock pinned at the plan's reading. The fixtures and the gates hold
 * the planner's text, which writes that reading; the fixture app and the tests (`__tests__/setup.ts`)
 * import this one module, so both read the instant the fixtures answer, whatever the date. The
 * production build never imports it and reads the real clock (`state/clock.ts`).
 */
function fixtureClock(reading: string): string {
  return `import { clock } from '@rayfin-migrate/kit';

${doc("The clock's reading when the plan was made (the capture's time, on the wall clock of the Tableau site's time zone): what TODAY() and NOW() return in fixture mode and in the tests.")}
export const PLAN_READING = ${str(reading)};

// Every query that reads the clock is then the planner's text for this reading, which the fixtures
// answer, on any day. The production build does not import this module: it reads the real clock.
clock.pin(PLAN_READING);
`;
}

/** The test setup (`src/__tests__/setup.ts`): the template's, with the clock pinned as fixture mode pins it when the app reads the clock. */
function testSetup(template: string, path: string, pinned: boolean): string {
  if (!pinned) return template;
  const anchor = "import { afterEach } from 'vitest';\n";
  return replace(template, path, anchor, `${anchor}\n// The clock as fixture mode reads it: the plan's reading, which the fixtures answer.\nimport '../${FIXTURE_CLOCK}';\n`);
}

function fixtureMain(pinned: boolean, requests: boolean, unwritten: boolean): string {
  // The fixtures and the gates hold the planner's text, which writes the plan's reading of the clock.
  const pin = pinned
    ? `// The clock reads what it read when the plan was made (the capture's time), so that every query is the
// planner's text for it: \`./clock\`, which the tests import too.
import './clock';
`
    : '';
  const kit = ['enableProbe', 'enableStateProbe', 'QueryProvider', ...(requests ? ['statementTransport'] : [])];
  const provider = requests
    ? `const params = new URLSearchParams(window.location.search);
const live = params.get('data') === 'live';
const executor = live ? liveExecutor : fixtureExecutor;
// Each dashboard's queries go as its requests (\`queries/requests.ts\`), each statement answered on its own
// by the executor; \`?${REQUESTS_OFF}\` sends every query alone.
const together = params.get('requests') === 'off' ? undefined : { modules: requests, transport: statementTransport(executor) };
const root = document.getElementById('root');
if (root === null) throw new Error('fixture.html has no #root element');
createRoot(root).render(
  <QueryProvider executor={executor} requests={together}${unwritten ? ' sendUnwritten={!live}' : ''}>
    <Workbook />
  </QueryProvider>,
);
`
    : `const live = new URLSearchParams(window.location.search).get('data') === 'live';
const root = document.getElementById('root');
if (root === null) throw new Error('fixture.html has no #root element');
createRoot(root).render(
  <QueryProvider executor={live ? liveExecutor : fixtureExecutor}${unwritten ? ' sendUnwritten={!live}' : ''}>
    <Workbook />
  </QueryProvider>,
);
`;
  return `import { ${kit.join(', ')} } from '@rayfin-migrate/kit';
import { createRoot } from 'react-dom/client';

${requests ? "import { requests } from '../queries/requests';\n" : ''}import { Workbook } from '../Workbook';
import { fixtureExecutor } from './executor';
import { liveExecutor } from './live';
${pin}
import '../global.css';

// Fixture mode: the workbook without sign-in or connector, every query answered from fixtures/, and
// the probe (\`window.__rfmProbe\`) on for the render gates. With \`?data=live\` (the gate harness's live
// mode) every query goes to the harness's validation endpoint instead. The state probe
// (\`window.__rfmState\`) lets gate G3 set the app's inputs and see what each sheet sent and drew.${
    unwritten ? "\n// A query not written yet is answered from its fixture; on live data it sends nothing, as in production." : ''
  }
enableProbe();
enableStateProbe();

${provider}`;
}

export function fixtureHtml(input: Pick<AppInput, 'app'>): string {
  return `<!doctype html>
<html lang="en">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1.0" />
    <link rel="icon" type="image/svg+xml" href="/app-icon.svg" />
    <title>${escapeHtml(input.app.title)} (fixture data)</title>
  </head>

  <body>
    <div id="root"></div>
    <script type="module" src="/src/fixture/main.tsx"></script>
  </body>
</html>
`;
}

export function fixtureConfig(): string {
  return `import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { resolve } from 'node:path';
import { defineConfig } from 'vite';

// Fixture mode (\`npm run build:fixture\`, \`npm run dev:fixture\`): the app from fixture.html, reading
// fixtures/ instead of its connector. Its own entry and output folder keep fixture code and data out of
// the production build.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: { '@': resolve(import.meta.dirname, 'src') },
    dedupe: ['react', 'react-dom'],
  },
  build: {
    outDir: 'dist-fixture',
    rollupOptions: { input: resolve(import.meta.dirname, 'fixture.html') },
  },
});
`;
}

function unsupported(): string {
  return `import type { ReactElement } from 'react';

export interface UnsupportedProps {
  readonly id: string;
  /** What the workbook shows here. */
  readonly label: string;
  /** Why the app does not draw it yet. */
  readonly reasons?: readonly string[];
}

/** A clearly marked stand-in for a part of the workbook the app does not draw yet. */
export function Unsupported({ id, label, reasons = [] }: UnsupportedProps): ReactElement {
  // Reasons that outgrow the box begin at its top and scroll. They may reach its border before they do, so
  // there is no padding above and below them; the least height keeps one line in a zone lower than that.
  const fit =
    reasons.length > 0
      ? 'min-h-4.5 justify-center-safe overflow-x-hidden overflow-y-auto px-2 wrap-break-word'
      : 'justify-center overflow-hidden p-2';
  return (
    <div
      role="note"
      data-rfm-unsupported={id}
      className={\`flex h-full w-full flex-col gap-1 border border-dashed border-muted-foreground text-xs text-muted-foreground \${fit}\`}
    >
      <span className="font-medium">Not migrated: {label}</span>
      {reasons.map((reason) => (
        <span key={reason}>{reason}</span>
      ))}
    </div>
  );
}
`;
}

/** The legend zones of the app: their kinds, and which titles they give in place of the default. */
export interface LegendUses {
  /** Some zone shows a color scale. */
  readonly color: boolean;
  /** Some zone shows the sizes of a sheet's marks. */
  readonly size: boolean;
  /** Some zone shows the shapes of a sheet's marks. */
  readonly shape: boolean;
  /** Some zone hides the title. */
  readonly untitled: boolean;
  /** Some zone draws it in the workbook's style. */
  readonly styled: boolean;
  /** Some color legend follows a wired Measure Names control. */
  readonly measureNames?: boolean;
  /** Some color legend zone draws its swatches at its marks' opacity. */
  readonly faded: boolean;
}

/** `components/SheetLegend.tsx`: a legend zone component per kind the app's dashboards show. */
function sheetLegend({ color, size, shape, untitled, styled, measureNames, faded }: LegendUses): string {
  const types = [...(styled ? ['readonly Paragraph[]'] : []), ...(untitled ? ['null'] : [])];
  const docs = (of: string): string[] => [...(styled ? ["the title in the workbook's style"] : []), ...(untitled ? [`\`null\`: the zone hides ${of}`] : [])];
  const title = (of: string): string => (types.length > 0 ? `\n  /** Default ${of}; ${docs(of).join('; ')}. */\n  readonly title?: ${types.join(' | ')};` : '');
  const titled = types.length > 0;
  const titleProp = titled ? ', title' : '';
  const titleAttr = titled ? ' title={title}' : '';
  const kit = [
    ...(color ? ['ColorLegend'] : []),
    ...(shape ? ['ShapeLegend'] : []),
    ...(size ? ['SizeLegend'] : []),
    'useQuery',
    ...(color ? ['type ColorScale'] : []),
    'type Field',
    ...(measureNames ? ['type Filter'] : []),
    ...(size || shape ? ['type FieldUse'] : []),
    ...(size ? ['type MarkType'] : []),
    ...(styled ? ['type Paragraph'] : []),
    'type QueryDefinition',
    'type Row',
  ];
  const components: string[] = [];
  if (color) {
    const kept = measureNames ? '\n  readonly keptMeasureNames?: readonly string[];' : '';
    const keptProp = measureNames ? ', keptMeasureNames' : '';
    const keptAttr = measureNames ? ' keptMeasureNames={keptMeasureNames}' : '';
    components.push(`export interface SheetLegendProps<R extends Row> {
  readonly id: string;
  /** The query of the sheet whose colors the legend shows. */
  readonly query: QueryDefinition<void, R>;
  readonly scale: ColorScale;
  /** The measures of the layers the scale colors: rows where all are null draw no mark and list no member. */
  readonly measures?: readonly Field[];${faded ? "\n  /** The opacity of the marks the scale colors, which the swatches take. */\n  readonly opacity?: number;" : ''}${title("the scale's title")}${kept}
}

/** A color legend zone: the sheet's scale, with the members of the marks the sheet's rows draw. */
export function SheetLegend<R extends Row>({ id, query, scale, measures${faded ? ', opacity' : ''}${titleProp}${keptProp} }: SheetLegendProps<R>): ReactElement {
  const state = useQuery(query);
  return <ColorLegend id={id} scale={scale} data={state.status === 'success' ? state.rows : undefined} measures={measures}${faded ? ' opacity={opacity}' : ''}${titleAttr}${keptAttr} />;
}
`);
  }
  if (measureNames) {
    components.push(`interface SheetMeasureNamesLegendProps<R extends Row> extends Omit<SheetLegendProps<R>, 'keptMeasureNames'> {
  readonly filter: Filter<'members'>;
  readonly members: readonly { readonly id: string; readonly title: string }[];
}

/** A color legend whose Measure Names members follow the sheet's control. */
export function SheetMeasureNamesLegend<R extends Row>({ filter, members, ...props }: SheetMeasureNamesLegendProps<R>): ReactElement {
  const keptMeasureNames = useKeptMeasureNames(filter, members);
  return <SheetLegend {...props} keptMeasureNames={keptMeasureNames} />;
}
`);
  }
  if (size) {
    components.push(`export interface SheetSizeLegendProps<R extends Row> {
  readonly id: string;
  /** The query of the sheet whose marks the legend sizes. */
  readonly query: QueryDefinition<void, R>;
  /** The field the sheet sizes its marks by, on the library's default scale for the mark. */
  readonly field: FieldUse;
  readonly mark: MarkType;
  /** The measures of the layers it sizes: rows where all are null draw no mark and list no value. */
  readonly measures?: readonly Field[];${title("the field's title")}
}

/** A size legend zone: the sizes the sheet's marks take over the values its rows draw. */
export function SheetSizeLegend<R extends Row>({ id, query, field, mark, measures${titleProp} }: SheetSizeLegendProps<R>): ReactElement {
  const state = useQuery(query);
  return <SizeLegend id={id} scale={field} mark={mark} data={state.status === 'success' ? state.rows : undefined} measures={measures}${titleAttr} />;
}
`);
  }
  if (shape) {
    components.push(`export interface SheetShapeLegendProps<R extends Row> {
  readonly id: string;
  /** The query of the sheet whose marks the legend shapes. */
  readonly query: QueryDefinition<void, R>;
  /** The field the sheet shapes its marks by, in the library's default shapes. */
  readonly field: FieldUse;
  /** The measures of the layers it shapes: rows where all are null draw no mark and list no member. */
  readonly measures?: readonly Field[];${title("the field's title")}
}

/** A shape legend zone: the shapes of the members the sheet's rows draw. */
export function SheetShapeLegend<R extends Row>({ id, query, field, measures${titleProp} }: SheetShapeLegendProps<R>): ReactElement {
  const state = useQuery(query);
  return <ShapeLegend id={id} scale={field} data={state.status === 'success' ? state.rows : undefined} measures={measures}${titleAttr} />;
}
`);
  }
  return `import { ${kit.join(', ')} } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';
${measureNames ? "import { useKeptMeasureNames } from '../state/measureNames';\n" : ''}
${components.join('\n')}`;
}
/** The README's note on fixtures that do not hold what the workbook showed, if there are any. */
function unknownFixtures(input: AppInput): string {
  const lines = (input.fixtures ?? []).filter((f) => f.scenario === undefined).flatMap((f) => {
    const file = `\`packages/frontend/fixtures/${f.query}.json\``;
    if (f.missing !== undefined) return [`- ${file}: no rows (${f.missing.reason}: ${f.missing.message})`];
    const columns = f.missingColumns ?? [];
    return columns.length === 0 ? [] : [`- ${file}: null values in ${columns.map((c) => `\`${c}\``).join(', ')}`];
  });
  if (lines.length === 0) return '';
  return `
The capture the app was generated from did not hold everything the workbook showed. These fixtures
stand in with empty rows or null values, which say nothing about the production data; the tests make no
assertion about them.

${lines.join('\n')}
`;
}

function readme(input: AppInput, licensed: readonly string[]): string {
  const { app } = input;
  const pages = input.dashboards.map((d) => `- \`src/${d.file}.tsx\`: ${d.name}`).join('\n');
  const tabs = input.dashboards.some(isTab)
    ? `\n\nEach worksheet the workbook publishes as a tab of its own is a page too, in \`src/tabs\`: its view,
with its legends and controls where Tableau puts them. The pages are in the workbook's tab order.`
    : '';
  return `# ${app.title}

The Tableau workbook *${app.title}* as a Fabric App, generated by rayfin-migrate. Each dashboard is a
page of absolutely placed zones; each worksheet a component in \`src/sheets\` that reads one query from
\`src/queries\` and draws it with \`@rayfin-migrate/kit\`.${tabs}

${pages}

\`migration/source-map.json\` maps every generated file back to the workbook objects it comes from, says
how each worksheet is drawn, and lists what did not migrate.

## Build and test

\`\`\`sh
npm install
npm run typecheck && npm run lint && npm test && npm run build
\`\`\`

The connector reads the semantic model's ids from \`${app.envPrefix}_MODEL_WORKSPACE_ID\` and
\`${app.envPrefix}_MODEL_ID\` (see \`rayfin/.env.example\`).

## Fixture mode

\`npm run build:fixture\` builds the app from \`packages/frontend/fixture.html\` into \`dist-fixture/\`:
no sign-in, no connector, every query answered from \`packages/frontend/fixtures/<query>.json\` (the rows
the workbook showed), and the render probe on. The tests use the same fixtures. Neither the fixtures nor
the code that reads them is part of the production build.
${unknownFixtures(input)}
Opened as \`fixture.html?data=live\`, the same build sends each query to \`${LIVE_ENDPOINT}\` on its own
origin instead: rayfin-migrate's gate harness serves it, runs the query on the semantic model and answers
with the result, so that the gates can check the app against live data without a sign-in in the page.
${licence(licensed)}`;
}

function licence(licensed: readonly string[]): string {
  if (licensed.length === 0) return '';
  return `
## Licence

\`LICENSE\` is Microsoft's MIT licence of the Rayfin app template. It covers only the files kept from
that template, which name it in their header:

${licensed.map((path) => `- \`${path}\``).join('\n')}

The rest of the app is generated by rayfin-migrate from the workbook and is the app owner's, to license
as they choose. Bundled fonts and map outlines, where the app has them, carry their own licence files.
`;
}
