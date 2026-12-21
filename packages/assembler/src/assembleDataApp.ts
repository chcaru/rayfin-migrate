import { lstatSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { FORMATTED, formatSource, SOURCE_MAP, type FileKind, type SourceMapFile } from './assemble.js';
import { literal, str } from './code.js';
import { DATA_APP_INPUT_VERSION, type DataAppInput, type Literal } from './dataInput.js';
import { writeApp } from './files.js';
import { formModule } from './formModule.js';
import { derivedFiles, fixtureConfig, fixtureHtml, FRONTEND, PRETTIER } from './project.js';
import { defaultTemplate, FORM_FILES, SHELL_FILES, type TemplateReader } from './template.js';

export interface DataAppOptions {
  readonly engine?: string;
  readonly template?: TemplateReader;
}

export interface DataSourceMap {
  readonly version: 1;
  readonly database: string;
  readonly app: string;
  readonly files: readonly SourceMapFile[];
  readonly diagnostics: DataAppInput['diagnostics'];
}

export interface AssembledDataApp {
  readonly files: ReadonlyMap<string, string | Uint8Array>;
  readonly sourceMap: DataSourceMap;
}

interface RecordedEntity {
  readonly columns: readonly { readonly name: string }[];
  readonly rows: readonly (readonly Literal[])[];
}

interface Engine {
  readonly version: 1;
  readonly complete: true;
  readonly entities: Readonly<Record<string, RecordedEntity | { readonly notJudged: string }>>;
  readonly aggregates: readonly { readonly entity: string; readonly field: string; readonly parent: readonly Literal[]; readonly value: Literal }[];
}

const SRC = `${FRONTEND}/src`;
const FORM = `${SRC}/forms`;
const SLUG = /^[a-z0-9]+(?:-[a-z0-9]+)*$/u;
const IDENTIFIER = /^[$_A-Za-z][$_0-9A-Za-z]*$/u;
const WINDOWS_DEVICE = /^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\.|$)/iu;
const sortText = (a: string, b: string): number => a < b ? -1 : a > b ? 1 : 0;
const json = (value: unknown): string => `${JSON.stringify(value, null, 2)}\n`;

function engineFixture(input: DataAppInput, text: string): string {
  const engine = JSON.parse(text) as Engine;
  if (!engine || engine.version !== 1 || engine.complete !== true || !engine.entities || !Array.isArray(engine.aggregates)) {
    throw new Error('Expected a complete engine record, version 1');
  }
  const entities = new Map((input.entities ?? []).map((entity) => [entity.id, entity]));
  const forms = new Map((input.forms ?? []).map((form) => [form.id, form]));
  const links = new Map<string, readonly string[]>();
  const ambiguous = new Set<string>();
  for (const form of forms.values()) {
    for (const { kind } of form.controls ?? []) {
      if (kind.kind !== 'subform' || kind.source.kind !== 'linked') continue;
      const read = forms.get(kind.source.form)?.recordSource?.read;
      if (!read) continue;
      const old = links.get(read);
      if (old && json(old) !== json(kind.source.child)) ambiguous.add(read);
      links.set(read, kind.source.child);
    }
  }
  const observed: Engine['aggregates'] = engine.aggregates;
  const aggregates = observed.filter(({ entity }) => entities.has(entity)).flatMap((entry) => {
    const keys = links.get(entry.entity);
    if (entry.parent.length > 0 && !keys) return [];
    if (entry.parent.length > 0 && (keys?.length !== entry.parent.length || ambiguous.has(entry.entity))) {
      throw new Error(`${entry.entity}: recorded aggregate has no unique link`);
    }
    return [{
      entity: entry.entity, field: entry.field, value: entry.value,
      filter: entry.parent.map((equals, i) => ({ field: keys?.[i], equals })),
    }];
  });
  const records = Object.fromEntries([...entities.keys()].sort(sortText).flatMap<readonly [string, RecordedEntity | { readonly notJudged: string }]>((id) => {
    const entry = Object.hasOwn(engine.entities, id) ? engine.entities[id] : undefined;
    if (!entry) return [];
    if ('notJudged' in entry) return [[id, { notJudged: entry.notJudged }] as const];
    const columns = entry.columns.map(({ name }) => ({ name }));
    let rows = entry.rows;
    const order = entities.get(id)?.sourceOrder;
    if (order !== undefined) {
      if (columns.some(({ name }) => name.toLowerCase() === order.toLowerCase())) {
        throw new Error(`${id}: source-order column ${order} collides with a query field`);
      }
      columns.push({ name: order });
      rows = rows.map((row, i) => [...row, { kind: 'number', decimal: String(i + 1), scale: 0 } as const]);
    }
    return [[id, { columns, rows }] as const];
  }));
  return json({ version: 1, complete: true, entities: records, aggregates });
}

function entitiesModule(input: DataAppInput): string {
  const entityDefs = (input.entities ?? []).map((entity) => ({
    id: entity.id,
    key: entity.key,
    rowVersion: entity.rowVersion,
    fields: (entity.fields ?? []).map(({ name, exact, accessType }) => ({
      name, exact, date: accessType.kind === 'dateTime' || accessType.kind === 'dateTimeExtended' ? true : undefined,
    })),
  }));
  return `import type { RegionalSettings } from '@rayfin-migrate/kit';
import { bindRecordReaders, type ReaderEntity, type TypedRecordReads } from './record-adapter';

export const regional = ${literal(input.regional)} satisfies RegionalSettings;
export const entities = {
  ${entityDefs.map((entity) => `[${str(entity.id)}]: ${literal(entity)}`).join(',\n')}
} satisfies Record<string, ReaderEntity>;

export type EntityBindingTable<Client> = Readonly<Partial<Record<keyof typeof entities, TypedRecordReads<Client>>>>;
export const liveBindings = {} satisfies EntityBindingTable<never>;

export function readersFor<Client>(
  create: (fetch: typeof globalThis.fetch) => Client | Promise<Client>,
  bindings: EntityBindingTable<Client> = liveBindings,
) {
  return bindRecordReaders(Object.values(entities), create, bindings);
}
`;
}

function listsModule(input: DataAppInput): string {
  const lists = input.lists ?? [];
  if (lists.length === 0) return 'export const lists = {};\n';
  const orders = new Map((input.entities ?? []).map(({ id, sourceOrder }) => [id, sourceOrder]));
  const listEntity = (id: string): string => {
    const entity = `entities[${str(id)}]`;
    const order = orders.get(id);
    return order === undefined ? entity
      : `{ ...${entity}, fields: ${entity}.fields.filter(({ name }) => name !== ${str(order)}) }`;
  };
  return `import { defineList } from '@rayfin-migrate/kit/forms';
${lists.some(({ source }) => source.kind === 'entity') ? "import { entities } from './entities';" : ''}
export const lists = {
  ${lists.map(({ source, ...list }) => {
    const read = source.kind === 'values' ? literal({ ...source, values: source.values ?? [] })
      : `{ kind: 'entity', entity: ${listEntity(source.entity)}, order: ${literal(source.order ?? [])} }`;
    return `[${str(list.id)}]: defineList({ ...${literal(list)}, source: ${read} })`;
  }).join(',\n')}
};
`;
}

function slotsModule(input: DataAppInput): string {
  const slots = input.slots ?? [];
  const forms = input.forms ?? [];
  return `import type { FieldValue } from '@rayfin-migrate/kit';

export type SlotId = ${slots.length ? slots.map(({ id }) => str(id)).join(' | ') : 'never'};

export interface FormStates {
${forms.map((form) => {
  const entity = input.entities?.find(({ id }) => id === form.recordSource?.read);
  const fields = (entity?.fields ?? []).filter(({ name }) => name !== entity?.sourceOrder);
  const controls = form.controls ?? [];
  return `  readonly ${str(form.id)}: {
    readonly current: { ${fields.map(({ name }) => `readonly ${str(name)}: FieldValue`).join('; ')} } | null;
    readonly controls: { ${controls.map(({ name }) => `readonly ${str(name)}: FieldValue`).join('; ')} };
    readonly slots: ${slots.filter(({ form: owner }) => owner === form.id).map(({ id }) => str(id)).join(' | ') || 'never'};
    readonly openArgs?: string;
    readonly dirty: false;
    readonly isNew: false;
  };`;
}).join('\n')}
}
`;
}

function appModule(input: DataAppInput): string {
  const forms = input.forms ?? [];
  if (forms.length === 0) throw new Error('Data app has no form');
  return `import type { ReactElement } from 'react';
import type { FormReaders } from '@rayfin-migrate/kit/forms';
import { FormApp } from './forms/form-runtime';
${forms.map((form, i) => `import { ${form.component} as View${i}, definition as form${i} } from './forms/${form.id}';`).join('\n')}

const definitions = [${forms.map((_form, i) => `form${i}`).join(', ')}];
const views = { ${forms.map((form, i) => `[${str(form.id)}]: View${i}`).join(', ')} };

export default function App({ readers }: { readonly readers: FormReaders }): ReactElement {
  return <FormApp definitions={definitions} views={views} readers={readers} initial={${str(forms[0]?.id ?? '')}} />;
}
`;
}

const FIXTURE_MAIN = `import { createRoot } from 'react-dom/client';
import { enableProbe } from '@rayfin-migrate/kit';
import App from '../App';
import { entities } from '../forms/entities';
import { fixtureReaders, type EngineRecord } from '../forms/form-fixtures';
import data from '../../fixtures/records.json';
import '../global.css';

enableProbe();
const node = document.getElementById('root');
if (!node) throw new Error('No root for the forms app');
createRoot(node).render(<App readers={fixtureReaders(Object.values(entities), data as EngineRecord)} />);
`;

const LIVE_MAIN = `import { createRoot } from 'react-dom/client';
import App from './App';
import { readersFor } from './forms/entities';
import { RecordBindingError } from './forms/record-adapter';
import './global.css';

const node = document.getElementById('root');
if (!node) throw new Error('No root for the forms app');
const root = createRoot(node);
try {
  const readers = readersFor(() => { throw new Error('No typed connector client is configured'); });
  root.render(<App readers={readers} />);
} catch (error) {
  if (!(error instanceof RecordBindingError)) throw error;
  root.render(<output role="alert" data-rfm-record-binding-error={error.code}>{error.message}</output>);
}
`;

function validateNames(input: DataAppInput): void {
  if (input.version !== DATA_APP_INPUT_VERSION) throw new Error(`Expected data app input version ${DATA_APP_INPUT_VERSION}`);
  if (!SLUG.test(input.app.package) || !SLUG.test(input.app.connector)) throw new Error('Invalid data app identity');
  const ids = new Set<string>();
  for (const form of input.forms ?? []) {
    if (!SLUG.test(form.id) || WINDOWS_DEVICE.test(form.id) || !IDENTIFIER.test(form.component)) throw new Error('Invalid generated form name');
    if (ids.has(form.id)) throw new Error(`Duplicate form ${form.id}`);
    if (form.view.kind === 'split') throw new Error(`${form.id}: split view is not supported`);
    ids.add(form.id);
  }
}

function checkedTargets(out: string, files: Iterable<string>): void {
  const root = resolve(out);
  for (const path of files) {
    let target = root;
    for (const part of ['', ...path.split('/')]) {
      target = join(target, part);
      if (lstatSync(target, { throwIfNoEntry: false })?.isSymbolicLink()) {
        throw new Error(`Refused symbolic link in output path ${path}`);
      }
    }
  }
}

/** Emit a data app and map the files it writes and the slots left for finishing. */
export async function assembleDataApp(input: DataAppInput, out: string, options: DataAppOptions = {}): Promise<AssembledDataApp> {
  validateNames(input);
  const template = options.template ?? defaultTemplate();
  const entries = new Map<string, { kind: FileKind; content?: string | Uint8Array; nodes?: readonly string[] }>();
  const paths = new Set<string>();
  function add(path: string, kind: FileKind, content?: string | Uint8Array, nodes?: readonly string[]): void {
    const folded = path.toLowerCase();
    if (paths.has(folded)) throw new Error(`Duplicate output path ${path}`);
    paths.add(folded);
    entries.set(path, { kind, ...(nodes === undefined ? {} : { nodes }), ...(content === undefined ? {} : { content }) });
  }
  for (const path of SHELL_FILES) {
    if (path === 'LICENSE' || path === 'tsconfig.base.json' || path.startsWith(`${FRONTEND}/public/`)
      || [`${SRC}/global.css`, `${SRC}/vite-env.d.ts`, `${FRONTEND}/tsconfig.json`, `${FRONTEND}/vitest.config.ts`].includes(path)) {
      add(path, 'template', template(path));
    }
  }
  for (const [path, base] of derivedFiles({ ...input, version: 0, workbook: input.database, dashboards: [], sheets: [], queries: [] }, template)) {
    if (path === 'package.json') {
      const pkg = JSON.parse(base) as Record<string, unknown>;
      add(path, 'derived', json({ ...pkg, description: `${input.app.title}, a forms app.` }));
    } else if (!path.startsWith('rayfin/') && !path.startsWith(`${SRC}/lib/`)) {
      add(path, 'derived', base);
    }
  }
  for (const path of FORM_FILES) add(path, 'template', template(path));
  const forms = input.forms ?? [];
  const slots = input.slots ?? [];
  add('.prettierrc.json', 'emitted', json(PRETTIER));
  add(`${SRC}/main.tsx`, 'emitted', LIVE_MAIN);
  add(`${SRC}/App.tsx`, 'emitted', appModule(input), forms.map(({ source }) => source));
  add(`${FORM}/entities.ts`, 'emitted', entitiesModule(input), (input.entities ?? []).map(({ source }) => source));
  add(`${FORM}/lists.ts`, 'emitted', listsModule(input));
  add(`${FORM}/slots.ts`, 'emitted', slotsModule(input), slots.map(({ id }) => `slot:${id}`));
  for (const form of forms) {
    const own = slots.filter(({ form: owner }) => owner === form.id).map(({ id }) => `slot:${id}`);
    add(`${FORM}/${form.id}.tsx`, 'emitted', formModule(input, form), [form.source, ...(form.controls ?? []).map(({ source }) => source), ...own]);
    if (own.length > 0) add(`${SRC}/finishing/${form.id}.ts`, 'finishing', undefined, own);
  }
  for (const asset of input.assets ?? []) {
    const name = /^assets\/forms\/([a-z0-9_-][a-z0-9_.-]*\.(?:png|jpe?g|gif|bmp|ico|webp))$/iu.exec(asset.file)?.[1];
    if (!name || WINDOWS_DEVICE.test(name) || /[^A-Za-z0-9+/=]/u.test(asset.base64)) throw new Error('Invalid forms asset');
    add(`${FRONTEND}/public/${asset.file}`, 'data', Buffer.from(asset.base64, 'base64'), [asset.source]);
  }
  if (options.engine !== undefined) {
    add(`${FRONTEND}/fixtures/records.json`, 'data', engineFixture(input, options.engine));
    add(`${FRONTEND}/fixture.html`, 'emitted', fixtureHtml(input));
    add(`${FRONTEND}/vite.fixture.config.ts`, 'emitted', fixtureConfig());
    add(`${SRC}/fixture/main.tsx`, 'emitted', FIXTURE_MAIN);
  }
  const sourceMap: DataSourceMap = {
    version: 1, database: input.database, app: input.app.package, diagnostics: input.diagnostics,
    files: [...entries].sort(([a], [b]) => sortText(a, b)).map(([path, { kind, nodes }]) => ({ path, kind, ...(nodes === undefined ? {} : { nodes }) })),
  };
  const files = new Map<string, string | Uint8Array>();
  for (const { path, kind } of sourceMap.files) {
    const entry = entries.get(path);
    if (entry?.content === undefined) continue;
    files.set(path, typeof entry.content === 'string' && FORMATTED.test(path) && (kind === 'emitted' || kind === 'data')
      ? await formatSource(path, entry.content) : entry.content);
  }
  files.set(SOURCE_MAP, json(sourceMap));
  checkedTargets(out, files.keys());
  writeApp(out, files);
  return { files, sourceMap };
}
