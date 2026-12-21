import { createHash, randomUUID } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ExactNumber, fixtureReader } from '@rayfin-migrate/kit';
import { defineList } from '@rayfin-migrate/kit/forms';
import { expect, it } from 'vitest';
import type { Literal } from '../dataInput.js';
import { formModule } from '../formModule.js';
import { assembleDataApp, parseDataAppInput } from '../index.js';

const root = fileURLToPath(new URL('../../../../', import.meta.url));
const src = 'packages/frontend/src';
const load = (file: string): string => readFileSync(join(root, ...file.split('/')), 'utf8');
const engine = load('crates/testkit/fixtures/access/forms/engine.json');

async function withAssemblyOutput(run: (out: string) => Promise<void>): Promise<void> {
  const out = join(tmpdir(), `rfm-forms-assembly-${randomUUID()}`);
  try {
    await run(out);
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
}

it('uses the temporary root and removes failed assembly output', async () => {
  let location: string | undefined;
  try {
    await expect(withAssemblyOutput((out) => {
      location = out;
      mkdirSync(out, { recursive: true });
      writeFileSync(join(out, 'partial.txt'), 'partial assembly');
      return Promise.reject(new Error('synthetic assembly failure'));
    })).rejects.toThrow('synthetic assembly failure');
    if (!location) throw new Error('Expected an assembly output directory');
    expect({
      underScratchRoot: dirname(location) === tmpdir(),
      leftFiles: existsSync(location),
    }).toEqual({ underScratchRoot: true, leftFiles: false });
  } finally {
    if (location) rmSync(location, { recursive: true, force: true });
  }
});

it.each([
  ['format helper index', 'formatter', 'index', '1 + 2'],
  ['format decimals', 'display', 'decimals', '1 + 2'],
  ['format pattern', 'display', 'format', []],
  ['linked form helper index', 'subform', 'index', {}],
  ['linked form left', 'rect', 'left', NaN],
  ['linked form top', 'rect', 'top', {}],
  ['linked form width', 'rect', 'width', NaN],
  ['linked form height', 'rect', 'height', {}],
  ['linked form id', 'source', 'form', null],
  ['linked form name', 'subform', 'name', []],
  ['datasheet width', 'form', 'width', '1 + 2'],
  ['datasheet height', 'section', 'height', NaN],
  ['datasheet selectors', 'form', 'recordSelectors', []],
] as const)('refuses an invalid %s with its input path', (_label, target, field, invalid) => {
  const shape = target === 'form' || target === 'section' ? 2 : 1;
  const input = parseDataAppInput(load(`crates/access/tests/expected/forms_f${shape}.json`));
  const forms = input.forms ?? [];
  const form = forms.find(({ id }) => id === `f-${shape}`);
  if (!form) throw new Error('Expected the fixture form');
  const formPath = `forms[${forms.indexOf(form)}]`;
  let location: string;
  if (target === 'form') {
    Object.assign(form, { [field]: invalid });
    location = `${formPath}.${field}`;
  } else if (target === 'section') {
    const sections = form.sections ?? [];
    const section = sections.find(({ kind }) => kind === 'detail');
    if (!section) throw new Error('Expected the detail section');
    Object.assign(section, { [field]: invalid });
    location = `${formPath}.sections[${sections.indexOf(section)}].${field}`;
  } else {
    const isFormatter = target === 'formatter' || target === 'display';
    const controls = form.controls ?? [];
    const control = controls.find(({ kind }) => isFormatter ? kind.kind === 'textBox'
      : kind.kind === 'subform' && kind.source.kind === 'linked');
    if (!control) throw new Error('Expected the fixture control');
    const controlPath = `${formPath}.controls[${controls.indexOf(control)}]`;
    if (isFormatter && control.kind.kind === 'textBox') {
      Object.assign(control.kind.display, { format: 'General Number' });
      if (target === 'display') {
        Object.assign(control.kind.display, { [field]: invalid });
        location = `${controlPath}.display.${field}`;
      } else {
        Object.assign(control, { [field]: invalid });
        location = `${controlPath}.${field}`;
      }
    } else if (target === 'rect') {
      Object.assign(control.rect, { [field]: invalid });
      location = `${controlPath}.rect.${field}`;
    } else if (target === 'source' && control.kind.kind === 'subform' && control.kind.source.kind === 'linked') {
      Object.assign(control.kind.source, { [field]: invalid });
      location = `${controlPath}.kind.source.${field}`;
    } else {
      Object.assign(control, { [field]: invalid });
      location = `${controlPath}.${field}`;
    }
  }
  expect(() => formModule(input, form)).toThrow(`${location}: expected`);
});

it.each([1, 2, 3, 4, 5])('emits form %i byte for byte without overwriting a slot file', async (shape) => {
  const input = parseDataAppInput(load(`crates/access/tests/expected/forms_f${shape}.json`));
  await withAssemblyOutput(async (out) => {
    const finishing = join(out, ...`${src}/finishing`.split('/'));
    const saved = join(finishing, `f-${shape}.ts`);
    mkdirSync(finishing, { recursive: true });
    writeFileSync(saved, 'export const marker = true;\n');
    const app = await assembleDataApp(input, out);
    const again = await assembleDataApp(input, out);
    expect(again.files).toEqual(app.files);
    expect(readFileSync(saved, 'utf8')).toBe('export const marker = true;\n');
    expect([...app.files.keys()].some((file) => file.startsWith(`${src}/finishing/`))).toBe(false);
    expect(app.sourceMap.files.filter((file) => file.kind === 'finishing').every((file) =>
      file.nodes?.every((node) => node.startsWith('slot:')))).toBe(true);
    const names = [...app.files].map(([path, content]) => `${createHash('sha256').update(content).digest('hex')}  ${path}`).join('\n');
    const host = app.files.get(`${src}/forms/f-${shape}.tsx`);
    if (typeof host !== 'string') throw new Error('Expected a host form module');
    await expect(`${names}\n\n${host}`).toMatchFileSnapshot(`./forms-expected/f-${shape}.txt`);
  });
});

it('emits recorded cells and linked aggregate filters in the separate fixture build', async () => {
  const input = parseDataAppInput(load('crates/access/tests/expected/forms_f1.json'));
  await withAssemblyOutput(async (out) => {
    const app = await assembleDataApp(input, out, { engine });
    expect(app.files.has('packages/frontend/fixture.html')).toBe(true);
    const payload = app.files.get('packages/frontend/fixtures/records.json');
    if (typeof payload !== 'string') throw new Error('Expected fixture records');
    expect(payload).toContain('922337203685477.5807');
    expect(payload).toContain('9007199254740993');
    expect(JSON.parse(payload)).toMatchObject({
      aggregates: expect.arrayContaining([
        {
          entity: 'query:qLotLines', field: 'rfm_sum_4',
          value: { kind: 'number', decimal: '3703.7036', scale: 4 },
          filter: [{ field: 'LotID', equals: { kind: 'number', decimal: '1', scale: 0 } }],
        },
      ]) as unknown,
    });
    expect(app.files.get(`${src}/App.tsx`)).not.toContain('fixtures');
    expect(app.files.get(`${src}/forms/entities.ts`)).toContain('liveBindings = {}');
    expect(app.files.get(`${src}/main.tsx`)).toContain('RecordBindingError');
  });
});

it('emits a datasheet rank without making the column a tab stop', async () => {
  const input = parseDataAppInput(load('crates/access/tests/expected/forms_f2.json'));
  const forms = input.forms ?? [];
  const form = forms.find(({ id }) => id === 'f-2');
  if (!form?.controls) throw new Error('Expected a datasheet form with columns');
  const controls = form.controls.map((control) => {
    const { kind, ...other } = control;
    if (control.name !== 'LineTotalBox' || kind.kind !== 'textBox') return control;
    delete other.tab;
    return { ...other, kind: { ...kind, column: { ...kind.column, tabIndex: 0 } } };
  });
  await withAssemblyOutput(async (out) => {
    const app = await assembleDataApp({
      ...input, forms: forms.map((entry) => entry === form ? { ...form, controls } : entry),
    }, out);
    expect(app.files.get(`${src}/forms/f-2.tsx`)).toMatch(/id: 'f-2-line-total-box'[^}]*tabIndex: 0,\s*tabStop: false/);
  });
});

it('reads a saved query in its recorded source order without showing the order column', async () => {
  const input = parseDataAppInput(load('crates/access/tests/expected/forms_f3.json'));
  const id = 'query:qStageList';
  const sourceOrder = 'rfm_source_order';
  const order = [{ field: sourceOrder }];
  const fields = [{ name: 'StageID' }, { name: 'StageName' }];
  const recorded = {
    columns: fields,
    rows: [[3, 'Zinc'], [1, 'Amber'], [2, 'Copper']].map(([key, value]) => [
      { kind: 'number', decimal: String(key), scale: 0 },
      { kind: 'text', value: String(value) },
    ]),
  };
  const fixture = JSON.stringify({ version: 1, complete: true, entities: { [id]: recorded }, aggregates: [] });
  await withAssemblyOutput(async (out) => {
    const app = await assembleDataApp({
      ...input,
      entities: (input.entities ?? []).map((entity) => entity.id === id ? {
        ...entity, sourceOrder,
        fields: [...entity.fields ?? [], { name: sourceOrder, accessType: { kind: 'largeNumber' }, exact: true }],
      } : entity),
      lists: (input.lists ?? []).map((list) => list.source.kind === 'entity' && list.source.entity === id ? {
        ...list, source: { ...list.source, order },
      } : list),
    }, out, { engine: fixture });
    expect(app.files.get(`${src}/forms/lists.ts`)).toContain(`.filter(({ name }) => name !== '${sourceOrder}')`);
    expect(app.files.get(`${src}/forms/lists.ts`)).toContain(`order: [{ field: '${sourceOrder}' }]`);
    const payload = app.files.get('packages/frontend/fixtures/records.json');
    if (typeof payload !== 'string') throw new Error('Expected fixture records');
    const snapshot = JSON.parse(payload) as { entities: Record<string, { columns: { name: string }[]; rows: Literal[][] }> };
    const query = snapshot.entities[id];
    if (!query) throw new Error('Expected recorded query rows');
    const entity = { id, fields: [...fields, { name: sourceOrder, exact: true }] };
    const rows = [...query.rows].reverse().map((row) => Object.fromEntries(query.columns.map(
      ({ name }, i): [string, string | number | ExactNumber] => {
        const cell = row[i];
        if (cell?.kind === 'text') return [name, cell.value];
        if (cell?.kind === 'number') return [name, name === sourceOrder ? ExactNumber.fromJSON(cell) : Number(cell.decimal)];
        throw new Error('Expected a recorded number or label');
      },
    )));
    const reader = fixtureReader(entity, rows);
    const list = defineList({
      id: 'stages', source: { kind: 'entity', entity: { id, fields }, order }, columns: 2, boundColumn: 1,
    });
    expect(await list.read({ [id]: reader })).toEqual([[3, 'Zinc'], [1, 'Amber'], [2, 'Copper']]);
    await expect(reader.list({ order: [{ field: 'Unprojected' }], skip: 0, take: 1 }))
      .rejects.toThrow('unknown record field');
  });
});

it('does not copy source SQL into any generated app file', async () => {
  const input = parseDataAppInput(load('crates/access/tests/expected/forms_f1.json'));
  const entities = input.entities ?? [];
  const inline = entities.find(({ sourceText }) => sourceText !== undefined);
  if (!inline) throw new Error('Expected an inline row source');
  const { sourceText, ...withoutSql } = inline;
  expect(sourceText).toMatch(/^SELECT /);
  await withAssemblyOutput(async (out) => {
    const app = await assembleDataApp(input, out, { engine });
    const comparison = await assembleDataApp({
      ...input, entities: entities.map((entity) => entity === inline ? withoutSql : entity),
    }, out, { engine });
    expect(comparison.files).toEqual(app.files);
  });
});

it('refuses an input path outside its generated form directory', async () => {
  const input = parseDataAppInput(load('crates/access/tests/expected/forms_f5.json'));
  const form = input.forms?.[0];
  if (!form) throw new Error('Expected a form');
  await withAssemblyOutput(async (out) => {
    await expect(assembleDataApp({ ...input, forms: [{ ...form, id: '../finishing/local' }] }, out)).rejects.toThrow('Invalid generated form name');
  });
});
