// The generated code of a query module that reads inputs, executed with the kit, against the
// planner: every conformance state of the synthetic fixture workbooks (the kit's artifact, which
// crates/plan/tests/modules.rs generates) must give the planner's text, its unserved check, or its
// refusal, as the module in the plan does.

import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

import * as kit from '@rayfin-migrate/kit';
import { readConformanceStates } from '@rayfin-migrate/kit/conformance';
import { format } from 'prettier';
import { describe, expect, it } from 'vitest';

import { Imports } from '../code.js';
import type { AppAction, AppFusedQuery, AppParameter, AppQueryModule, AppVariant, FilterInput, PlanInput, SheetModule } from '../input.js';
import { actionsModule, daxText, filtersModule, fusedQuery, moduleQuery, parametersModule, predicateCode, valueCode } from '../module.js';
import { appFused, appRequest, type FusedUnit, queryNames, type RequestUnit } from './groups.js';

interface Case {
  readonly label: string;
  readonly state: kit.State;
  readonly rendered?: number;
  readonly renderedEmpty?: boolean;
  readonly unserved?: { readonly check: string; readonly constructs: readonly string[] };
  readonly error?: string;
}

interface Artifact {
  readonly workbooks: readonly {
    readonly fixture: string;
    readonly inputs: readonly PlanInput[];
    readonly modules: readonly { readonly worksheet: string; readonly module: kit.QueryModule; readonly texts: readonly string[]; readonly cases: readonly Case[] }[];
    readonly fused?: readonly FusedUnit[];
    readonly requests?: readonly RequestUnit[];
    readonly fixedTexts?: readonly string[];
  }[];
}

const artifact = readConformanceStates(kit.parseContract(readFileSync(join(process.cwd(), '../kit/src/dax/__fixtures__/conformance.json'), 'utf8'))) as Artifact;

/** The plan's module as the app input carries it: one unserved variant per case, each with its check. */
function appModule(module: kit.QueryModule): AppQueryModule {
  const variants: AppVariant[] = module.variants.flatMap((v): AppVariant[] => {
    if (v.status === 'served') return [{ status: 'served', ...(v.when === undefined ? {} : { when: v.when }), template: v.template }];
    if (v.status === 'empty') return [v];
    if (v.when === undefined) return [{ status: 'unserved', check: kit.checkName(undefined), constructs: v.constructs }];
    return v.when.map((c) => ({ status: 'unserved', when: c, check: kit.checkName(c.tests), constructs: v.constructs }));
  });
  return { status: module.status, inputs: module.inputs, variants };
}

/** Keys for the inputs (the clock's as the app input gives them); in every other workbook the first is a name the module may not destructure. */
function parametersOf(inputs: readonly PlanInput[], taken: boolean): AppParameter[] {
  return inputs.map((input, i) => {
    if (input.kind === 'clock') return { key: input.valueType === 'date' ? 'today' : 'now', input };
    return { key: taken && i === 0 ? 'values' : `input${i}`, input };
  });
}

/** The handles a module names its inputs by, as the app's `state/` modules declare them. */
function handles(parameters: readonly AppParameter[]): { readonly specs: unknown; readonly clock: unknown; readonly filters: unknown } {
  const spec = ({ input }: AppParameter) =>
    input.kind === 'filter'
      ? { kind: 'filter', id: input.id, caption: input.caption, shape: input.shape, valueTypes: input.valueTypes, default: input.default }
      : { id: input.id, type: input.valueType, default: kit.fromLiteral(input.valueType, input.default) };
  const of = (kind: PlanInput['kind']) => Object.fromEntries(parameters.filter((p) => p.input.kind === kind).map((p) => [p.key, spec(p)]));
  return { specs: of('parameter'), clock: of('clock'), filters: of('filter') };
}

/** What generated code reads of the kit. */
const KIT_NAMES = 'const { compare, dax, fused, hasNull, keepsAll, measureNamesState, noVariant, oneOf, optional, unfused, unserved } = kit;';

/** Evaluates the generated `inputs` and `query` properties with the kit, as the app's module would run. */
function load(name: string, module: AppQueryModule, parameters: readonly AppParameter[]): { code: string; definition: ReturnType<typeof kit.defineQuery> } {
  const code = moduleQuery(name, module, parameters, new Imports());
  const { specs, clock, filters } = handles(parameters);
  // eslint-disable-next-line @typescript-eslint/no-implied-eval -- the code under test is generated source
  const evaluate = new Function('kit', 'parameters', 'clock', 'filters', `${KIT_NAMES}\nreturn { ${code} };`) as (
    k: typeof kit,
    p: unknown,
    c: unknown,
    f: unknown,
  ) => Pick<kit.ModuleSpec<kit.ModuleInputs, Record<string, never>>, 'inputs' | 'query'>;
  const definition = evaluate(kit, specs, clock, filters);
  return { code, definition: kit.defineQuery({ name, ...definition, fields: {} }) };
}

/** Evaluates a generated fused module's `inputs` and `query` over its members' definitions (each bound to its query's export). */
function loadFused(group: AppFusedQuery, members: ReadonlyMap<string, kit.AnyQuery>, parameters: readonly AppParameter[]): kit.FusedDefinition {
  const exports = new Map([...members.keys()].map((name) => [name, name]));
  const code = fusedQuery(group, exports, parameters, new Imports());
  const { specs, clock, filters } = handles(parameters);
  // eslint-disable-next-line @typescript-eslint/no-implied-eval -- the code under test is generated source
  const evaluate = new Function('kit', 'parameters', 'clock', 'filters', ...members.keys(), `${KIT_NAMES}\nreturn { ${code} };`) as (
    ...args: unknown[]
  ) => Pick<kit.FusedSpec<kit.ModuleInputs>, 'inputs' | 'query'>;
  const spec = evaluate(kit, specs, clock, filters, ...members.values());
  return kit.defineFused({ name: group.name, members: group.members.map((m) => members.get(m) ?? kit.defineQuery({ name: m, text: '', fields: {} })), ...spec });
}

describe('generated query modules, against the planner over the fixtures', () => {
  it('render every conformance state as the planner does', async () => {
    const differences: string[] = [];
    let cases = 0;
    const forms = { switch: 0, if: 0 };
    let clocks = 0;
    for (const [w, workbook] of artifact.workbooks.entries()) {
      const parameters = parametersOf(workbook.inputs, w % 2 === 1);
      for (const [m, { worksheet, module, texts, cases: own }] of workbook.modules.entries()) {
        const name = `q${m}`;
        const { code, definition } = load(name, appModule(module), parameters);
        if (code.includes('clock.today') || code.includes('clock.now')) clocks += 1;
        if (code.includes('switch (')) forms.switch += 1;
        else forms.if += 1;
        // The emitted code is valid TypeScript as prettier reads it.
        await format(`const q = { ${code} };\n`, { parser: 'typescript' });
        for (const c of own) {
          cases += 1;
          const where = `${workbook.fixture} ${worksheet} [${c.label}]`;
          let got: kit.QueryRendering | Error;
          try {
            got = definition.render?.(c.state) ?? new Error('no render');
          } catch (error) {
            got = error instanceof Error ? error : new Error(String(error));
          }
          if (c.error !== undefined) {
            if (!(got instanceof Error)) differences.push(`${where}: the planner refuses (${c.error}), the code renders`);
          } else if (got instanceof Error) {
            differences.push(`${where}: the code throws: ${got.message}`);
          } else if (c.unserved !== undefined) {
            if (got.kind !== 'unserved' || got.check !== c.unserved.check || JSON.stringify(got.constructs) !== JSON.stringify(c.unserved.constructs)) {
              differences.push(`${where}: expected ${c.unserved.check}, got ${JSON.stringify(got)}`);
            }
          } else if (c.renderedEmpty === true) {
            if (got.kind !== 'empty') differences.push(`${where}: expected an empty answer, got ${JSON.stringify(got)}`);
          } else if (got.kind !== 'query' || got.text !== texts[c.rendered ?? -1]) {
            differences.push(`${where}: a different text`);
          }
        }
      }
    }
    expect(differences).toEqual([]);
    expect(cases).toBeGreaterThan(200);
    // Both forms of the variants are exercised.
    expect(forms.switch).toBeGreaterThan(0);
    expect(forms.if).toBeGreaterThan(0);
    // The clock's modules are among them, reading the kit's clock.
    expect(clocks).toBeGreaterThan(0);
  });

  it("fused and request modules give every conformance state the planner's query, members and request text", () => {
    const differences: string[] = [];
    const counts = { fused: 0, unfused: 0, requests: 0, several: 0, apart: 0, withoutTotals: 0, totalsOnly: 0 };
    for (const [w, workbook] of artifact.workbooks.entries()) {
      const parameters = parametersOf(workbook.inputs, w % 2 === 1);
      const query = queryNames(workbook.modules);
      // Each worksheet's definition: its module's, or a static text (the one a request case issues
      // it with; a member only ever fused needs none of its own, and a stand-in fails the digest).
      const definitions = new Map<string, kit.AnyQuery>();
      const textOf = new Map<string, string>();
      for (const [m, { module }] of workbook.modules.entries()) definitions.set(`q${m}`, load(`q${m}`, appModule(module), parameters).definition);
      for (const r of workbook.requests ?? [])
        for (const c of r.cases) for (const s of c.statements) if (s.kind === 'worksheet' && s.fixedText !== undefined) textOf.set(query(s.worksheet), workbook.fixedTexts?.[s.fixedText] ?? '');
      const definition = (worksheet: string): kit.AnyQuery => {
        const name = query(worksheet);
        let d = definitions.get(name);
        if (d === undefined) {
          d = kit.defineQuery({ name, text: textOf.get(name) ?? `-- no text of ${worksheet}\n`, fields: {} });
          definitions.set(name, d);
        }
        return d;
      };
      const groups = new Map<string, kit.FusedDefinition>();
      const units = new Map((workbook.fused ?? []).map((u) => [u.fused, u]));
      for (const unit of workbook.fused ?? []) {
        const group = appFused(unit, '', query);
        const members = new Map(unit.worksheets.map((ws) => [query(ws), definition(ws)]));
        const fusedDefinition = loadFused(group, members, parameters);
        groups.set(unit.fused, fusedDefinition);
        for (const c of unit.cases) {
          const where = `${workbook.fixture} ${unit.fused} [${c.label}]`;
          const got = fusedDefinition.render(c.state);
          if (c.rendered === null) {
            counts.unfused += 1;
            if (got.kind !== 'unfused') differences.push(`${where}: the planner sends the members apart, the module fuses them`);
            continue;
          }
          counts.fused += 1;
          if (got.kind !== 'fused') differences.push(`${where}: the planner fuses, the module does not`);
          else if (got.text !== unit.texts[c.rendered]) differences.push(`${where}: a different text`);
          else {
            const key = (q: string, grain: number | undefined, columns: readonly (readonly [string, string])[]) => `${q}@${grain ?? ''}:${columns.join(';')}`;
            const planned = (unit.members[c.rendered] ?? []).map((m) => key(query(m.worksheet), m.grain, m.columns.map((x) => [x.member, x.fused] as const)));
            const own = got.members.map((m) => key(m.query.name, m.grain, m.columns));
            if (JSON.stringify(own) !== JSON.stringify(planned)) differences.push(`${where}: other members: ${own.join(' ')} (the plan's ${planned.join(' ')})`);
          }
        }
      }
      for (const unit of workbook.requests ?? []) {
        const request = appRequest(unit, query);
        // A total is left out of the app's request (no gate yet); a request of totals alone is none.
        if (request === undefined) {
          counts.totalsOnly += 1;
          continue;
        }
        const issuers = unit.request.issuers.flatMap((i): (kit.RequestIssuer | undefined)[] =>
          i.kind === 'fused' ? [groups.get(i.fused)] : i.kind === 'worksheet' ? [definition(i.worksheet)] : [],
        );
        if (issuers.some((i) => i === undefined)) {
          differences.push(`${workbook.fixture} ${request.name}: an issuer has no module`);
          continue;
        }
        const definitionOf = kit.defineRequest({ name: request.name, issuers: issuers as kit.RequestIssuer[] });
        for (const c of unit.cases) {
          counts.requests += 1;
          const where = `${workbook.fixture} ${request.name} [${c.label}]`;
          const statements = definitionOf.statements(c.state);
          if (statements.length > 1) counts.several += 1;
          const sent = c.statements.filter((s) => s.kind !== 'total');
          if (sent.length < c.statements.length) counts.withoutTotals += 1;
          const planned = sent.map((s) => (s.kind === 'fused' ? s.fused : query(s.worksheet)));
          if (JSON.stringify(statements.map((s) => s.name)) !== JSON.stringify(planned)) {
            differences.push(`${where}: statements ${statements.map((s) => s.name).join(', ')} (the plan's ${planned.join(', ')})`);
            continue;
          }
          const expected = sent.map((s) =>
            s.kind === 'fused'
              ? units.get(s.fused)?.texts[s.text]
              : s.fixedText !== undefined
                ? workbook.fixedTexts?.[s.fixedText]
                : workbook.modules[Number(query(s.worksheet).slice(1))]?.texts[s.text ?? -1],
          );
          for (const [i, e] of expected.entries()) if (statements[i]?.dax !== e) differences.push(`${where}: statement ${i} (${planned[i] ?? ''}) has a different text`);
          const text = definitionOf.text(c.state);
          const digest = text === undefined ? null : createHash('sha256').update(text, 'utf8').digest('hex');
          // Without totals the planner's digest is not the app's: the app's is its own statements
          // combined (`combine` is gated on the planner's digests, totals included, in the kit).
          const want =
            sent.length === c.statements.length
              ? c.digest
              : sent.length === 0
                ? null
                : createHash('sha256')
                    .update(kit.combineStatements(expected as string[]), 'utf8')
                    .digest('hex');
          if (digest !== want) differences.push(`${where}: the request's text differs from the planner's combined text`);
        }
      }
      // A fused issuer its state leaves unfused sends its members, each its own statement.
      for (const unit of workbook.requests ?? [])
        for (const c of unit.cases)
          for (const i of unit.request.issuers)
            if (i.kind === 'fused' && !c.statements.some((s) => s.kind === 'fused' && s.fused === i.fused) && c.statements.length > 0) counts.apart += 1;
    }
    expect(differences).toEqual([]);
    expect(counts.fused).toBeGreaterThan(20);
    expect(counts.unfused).toBeGreaterThan(0);
    expect(counts.requests).toBeGreaterThan(20);
    expect(counts.several).toBeGreaterThan(0);
    expect(counts.apart).toBeGreaterThan(0);
    // The totals fixture's requests keep their worksheets' statements without the totals (a total
    // rides in its worksheet's request; one of totals alone would be no request of the app's).
    expect(counts.withoutTotals).toBeGreaterThan(0);
  });

  it('writes every literal form and keeps line breaks in the text', () => {
    expect(valueCode('integer', { kind: 'integer', value: 9007199254740993n })).toBe('9007199254740993n');
    expect(valueCode('real', { kind: 'integer', value: 2 })).toBe('2');
    expect(valueCode('real', { kind: 'real', value: '-0.0' })).toBe('-0');
    expect(valueCode('date', { kind: 'date', value: '2024-02-29' })).toBe("'2024-02-29'");
    expect(daxText('EVALUATE\n\t`x` ${y} \\ \r\u2028')).toBe('EVALUATE\n\t\\`x\\` \\${y} \\\\ \\r\\u2028');
  });

  it("compares a range control's text bounds by the slot's rank column", () => {
    const text = (min: string, max: string): kit.FilterPredicate => ({ kind: 'range', min: { kind: 'string', value: min }, max: { kind: 'string', value: max }, keepNull: false });
    const parameters: AppParameter[] = [
      {
        key: 'area',
        input: {
          kind: 'filter',
          id: 'test:range',
          caption: 'Area',
          shape: 'range',
          valueTypes: ['string'],
          source: { kind: 'control', filters: ['test:range'], worksheets: ['s1'] },
          default: text('Calls', 'Escalations'),
        },
      },
    ];
    const rank = { column: "'Shop'[Area (rank)]", table: "'Shop'" };
    const module: AppQueryModule = {
      status: 'complete',
      inputs: [{ input: 'test:range', effect: 'shape' }],
      variants: [{ status: 'served', template: { segments: [{ kind: 'text', text: 'EVALUATE ' }, { kind: 'slot', input: 'test:range', form: { kind: 'range', column: "'Shop'[Area]", rank } }] } }],
    };
    // By code point "CSAT" sorts before "Calls"; the query compares the members' ranks, never the text.
    const got = load('q', module, parameters).definition.render?.({ 'test:range': text('CSAT', 'Calls') });
    const query = got?.kind === 'query' ? got.text : '';
    expect(query).toContain("MIN('Shop'[Area (rank)])");
    expect(query).not.toContain('>= "CSAT"');
  });

  it('renders the Measure Names condition but issues no statement for an empty selection', () => {
    const input = 'control:measure-names';
    const members = ['first', 'a "quoted", member'] as const;
    const parameters: AppParameter[] = [{
      key: 'names',
      input: {
        kind: 'filter', id: input, caption: 'Measure Names', shape: 'members', valueTypes: ['string'],
        source: { kind: 'control', filters: ['measure-names'], worksheets: ['s1'] },
        default: { kind: 'all' },
      },
    }];
    const module: AppQueryModule = {
      status: 'complete',
      inputs: [{ input, effect: 'shape' }],
      variants: [
        { status: 'empty', when: [{ tests: [{ kind: 'isEmpty', input, members, outcome: true }] }] },
        { status: 'served', template: { segments: [{ kind: 'slot', input, form: { kind: 'memberCondition', column: '[__mv_member]', members } }] } },
      ],
    };
    const { definition } = load('q', module, parameters);
    expect(definition.render?.({ [input]: { kind: 'in', values: [{ kind: 'string', value: members[1] }] } }))
      .toMatchObject({ kind: 'query', text: '[__mv_member] IN {"a ""quoted"", member"}' });
    const empty = { [input]: { kind: 'in', values: [] } } as const;
    expect(definition.render?.(empty)).toEqual({ kind: 'empty' });
    expect(kit.defineRequest({ name: 'request', issuers: [definition] }).statements(empty)).toEqual([]);
  });

  it('declares the parameters with their domains and saved values', async () => {
    const [workbook] = artifact.workbooks.filter((wb) => wb.inputs.filter((i) => i.kind === 'parameter').length > 1);
    expect(workbook).toBeDefined();
    const source = parametersModule(parametersOf(workbook?.inputs ?? [], false).flatMap((p) => (p.input.kind === 'parameter' ? [{ key: p.key, input: p.input }] : [])));
    expect(source).toContain('export const parameters = defineParameters({');
    await format(source, { parser: 'typescript' });
  });

  it('declares the query a parameter opens on, or why it opens refused', async () => {
    const [workbook] = artifact.workbooks.filter((wb) => wb.inputs.some((i) => i.kind === 'parameter'));
    const [first] = parametersOf(workbook?.inputs ?? [], false).flatMap((p) => (p.input.kind === 'parameter' ? [{ key: p.key, input: p.input }] : []));
    expect(first).toBeDefined();
    if (first === undefined) return;
    const queried = parametersModule([{ ...first, opening: { kind: 'query', query: 'opening-x', dax: 'EVALUATE { 1 }\n', column: '[Value]' } }]);
    expect(queried).toContain("opening: { kind: 'query', query: 'opening-x', dax: 'EVALUATE { 1 }\\n', column: '[Value]' }");
    await format(queried, { parser: 'typescript' });
    const refused = parametersModule([{ ...first, opening: { kind: 'refused', reason: 'no `query` ${here}' } }]);
    expect(refused).toContain("opening: { kind: 'refused', reason: 'no `query` ${here}' }");
    expect(parametersModule([first])).not.toContain('opening:');
  });

  it('declares the filters at their saved states, which the store reads back as declared', async () => {
    const control = (id: string, group?: string) =>
      ({ kind: 'control', ...(group === undefined ? {} : { group }), filters: [id], worksheets: group === undefined ? ['s1'] : ['s1', 's2'] }) as const;
    const filters: { key: string; input: FilterInput }[] = [
      {
        key: 'area',
        input: {
          kind: 'filter',
          id: 'test:members',
          caption: 'Area',
          shape: 'members',
          valueTypes: ['string'],
          source: control('test:members', 'g1'),
          default: { kind: 'in', values: [{ kind: 'null' }, { kind: 'string', value: "it's `x` ${y}" }] },
        },
      },
      {
        key: 'amount',
        input: {
          kind: 'filter',
          id: 'test:range',
          caption: 'Amount',
          shape: 'range',
          valueTypes: ['integer'],
          source: control('test:range'),
          default: { kind: 'range', min: { kind: 'integer', value: 9007199254740993n }, keepNull: true },
        },
      },
      {
        key: 'marks',
        input: {
          kind: 'filter',
          id: 'test:tuples',
          caption: 'Marks',
          shape: 'tuples',
          valueTypes: ['date', 'boolean'],
          source: { kind: 'action', actions: ['a1'], worksheet: 's1' },
          default: { kind: 'tuples', rows: [[{ kind: 'date', value: '2024-02-29' }, { kind: 'boolean', value: false }]] },
        },
      },
    ];
    const source = filtersModule(filters);
    await format(source, { parser: 'typescript' });
    const body = source.slice(source.indexOf('defineFilters('));
    // eslint-disable-next-line @typescript-eslint/no-implied-eval -- the code under test is generated source
    const declare = new Function('defineFilters', `return ${body}`) as (d: typeof kit.defineFilters) => Record<string, kit.Filter>;
    const declared = declare(kit.defineFilters);
    for (const { key, input } of filters) {
      const filter = declared[key];
      expect(filter?.id).toBe(input.id);
      expect(kit.sameFilterState(filter?.get() ?? { kind: 'all' }, input.default)).toBe(true);
    }
    expect(declared.area?.source).toEqual({ kind: 'control', group: 'g1' });
    expect(declared.marks?.source).toEqual({ kind: 'action' });
    expect(predicateCode({ kind: 'notIn', values: [] })).toBe("{ kind: 'notIn', values: [] }");
  });
});

describe('the actions module', () => {
  const sheet = (id: string, name: string, domId: string): SheetModule => ({ id, name, component: name, file: `sheets/${name}.tsx`, domId, query: domId, plan: {} });
  const sheets = [sheet('ws:a', 'Bars', 'bars'), sheet('ws:b', 'Map', 'map')];
  const inputs = [
    { key: 'pick', input: { kind: 'parameter', id: 'param:p', caption: 'Pick', valueType: 'string', domain: { kind: 'any' }, default: { kind: 'string', value: 'x' } } },
    { key: 'byRegion', input: { kind: 'filter', id: 'action:actfilter:T/A', caption: 'A', shape: 'members', valueTypes: ['string'], source: { kind: 'action' }, default: { kind: 'all' } } },
  ] as unknown as AppParameter[];
  const actions: AppAction[] = [
    { kind: 'filter', id: 'action:A', caption: 'A', export: 'a', sources: [{ sheet: 'ws:a', panes: [{ pane: 1, fields: ['region'] }, { pane: 2, absent: ['Region'] }] }], targets: [{ filter: 'byRegion', clearing: 'excludeAll', target: 'ws:T/A', fields: [], unserved: true }] },
    { kind: 'parameter', id: 'action:P', caption: 'P', export: 'p', sources: [{ sheet: 'ws:a', field: 'region' }], parameter: 'pick', combine: 'attr', clearing: { kind: 'assign', value: { kind: 'string', value: 'y' } } },
    { kind: 'refused', id: 'action:A', caption: 'A', export: 'aRefused', sources: ['ws:b'], construct: 'actionClearing', reason: 'a clearing' },
  ];
  const selections = [
    { sheet: 'ws:a', export: 'barsSelection', layerPanes: [1, 2], actions: ['a', 'p'] },
    { sheet: 'ws:b', export: 'mapSelection', layerPanes: [0], actions: ['aRefused'] },
  ];

  it('declares each action as code a developer edits, and one registration per source chart', () => {
    const code = actionsModule(actions, selections, sheets, inputs);
    expect(code).toContain(`import { defineFilterAction, defineParameterAction, refusedAction, selectOn } from '@rayfin-migrate/kit';`);
    expect(code).toContain(`bars: { 1: ['region'], 2: { absent: ['Region'] } },`);
    expect(code).toContain(`{ filter: filters.byRegion, clearing: 'excludeAll', target: 'ws:T/A', fields: [], unserved: true },`);
    expect(code).toContain(`parameter: parameters.pick,`);
    expect(code).toContain(`clearing: { kind: 'assign', value: 'y' },`);
    expect(code).toContain(`reason: 'actionClearing: a clearing',`);
    expect(code).toContain(`export const barsSelection = selectOn('bars', [1, 2], [a, p]);`);
    expect(code).toContain(`export const mapSelection = selectOn('map', [0], [aRefused]);`);
    expect(code).not.toContain('noDimension');
  });

  it('uses the once registrar only on charts whose selection ends with the click', () => {
    const mixed = actionsModule(actions, selections.map((s) => s.sheet === 'ws:a' ? { ...s, once: true } : s), sheets, inputs);
    expect(mixed.split('\n')[0]).toBe("import { defineFilterAction, defineParameterAction, refusedAction, selectOn, selectOnce } from '@rayfin-migrate/kit';");
    expect(mixed).toContain("export const barsSelection = selectOnce('bars', [1, 2], [a, p]);");
    expect(mixed).toContain("export const mapSelection = selectOn('map', [0], [aRefused]);");
    const once = actionsModule(actions, selections.map((s) => ({ ...s, once: true })), sheets, inputs);
    expect(once.split('\n')[0]).toBe("import { defineFilterAction, defineParameterAction, refusedAction, selectOnce } from '@rayfin-migrate/kit';");
    expect(once).toContain("export const mapSelection = selectOnce('map', [0], [aRefused]);");
    const ends = 'The selection ends with the click: an action of the workbook filters the clicked mark away. */';
    expect(mixed).toContain(`(by layer: 1, 2). ${ends}\nexport const barsSelection`);
    expect(mixed).toContain('(by layer: 0). */\nexport const mapSelection');
    expect(mixed).toContain('Each `selectOn` or `selectOnce` registers');
    expect(once).toContain('Each `selectOnce` registers');
  });

  it('emits the semantic target and fields without needing a drawn sheet for the target', () => {
    const mapped = actions.map((a) => a.kind === 'filter' ? {
      ...a, targets: [{ filter: 'byRegion', clearing: 'excludeAll' as const, target: 'ws:T/A', fields: ['field:target-region'] }],
    } : a);
    const code = actionsModule(mapped, selections, sheets, inputs);
    expect(code).toContain("target: 'ws:T/A', fields: ['field:target-region']");
  });

  it("declares a highlight action and names it in its sources' registration", () => {
    const highlight = {
      kind: 'highlight',
      id: 'action:H',
      caption: 'Highlight Region',
      export: 'highlightRegion',
      fields: ['Region'],
      sources: [{ sheet: 'ws:a', panes: [{ pane: 1, fields: ['region'] }] }],
      targets: [{ sheet: 'ws:t', fields: [null] }, { sheet: 'ws:r', fields: ['region'] }],
    } as const;
    const registrations = selections.map((s) => s.sheet === 'ws:a' ? { ...s, actions: [...s.actions, highlight.export] } : s);
    const code = actionsModule([...actions, highlight], registrations, [...sheets, sheet('ws:t', 'Totals', 'totals'), sheet('ws:r', 'Regions', 'regions')], inputs);
    expect(code).toContain(`import { defineFilterAction, defineHighlightAction, defineParameterAction, refusedAction, selectOn } from '@rayfin-migrate/kit';`);
    expect(code).toContain(`/** Highlight action 'Highlight Region': selecting marks on Bars highlights, on Totals, Regions, the marks with the same Region; nothing is filtered. Clearing the selection removes the highlight. */`);
    expect(code).toContain(`export const highlightRegion = defineHighlightAction({`);
    expect(code).toContain(`bars: { 1: ['region'] }`);
    expect(code).toContain(`targets: { totals: [null], regions: ['region'] }`);
    expect(code).toContain(`export const barsSelection = selectOn('bars', [1, 2], [a, p, highlightRegion]);`);
  });

  it('marks a pane with no dimension, whose selection changes nothing', () => {
    const hole = actions.map((a) => (a.kind === 'filter' ? { ...a, sources: [{ sheet: 'ws:a', panes: [{ pane: 1, fields: ['region'] }, { pane: 2, absent: ['Region'], noDimension: true }] }] } : a));
    const code = actionsModule(hole, selections, sheets, inputs);
    expect(code).toContain(`bars: { 1: ['region'], 2: { absent: ['Region'], noDimension: true } },`);
    expect(code).toContain('marked `noDimension`');
  });

  it('refuses to name a sheet or an input the app does not declare', () => {
    expect(() => actionsModule(actions, selections, sheets.slice(0, 1), inputs)).toThrow(/does not draw/);
    expect(() => actionsModule(actions, selections, sheets, inputs.slice(1))).toThrow(/does not declare/);
  });
});