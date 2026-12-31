// A query module that reads inputs, as code: `queries/<name>.ts` with a `query` function that returns,
// for the values of the inputs it names, the planner's query (a `dax` tagged template whose holes take
// typed fragments), an empty answer, or why there is no answer (`unserved`), and the app's inputs: `state/parameters.ts` and
// `state/filters.ts`. What a developer would write by hand; the app-gate conformance check holds it
// to the planner.

import { doc, Imports, key, str } from './code.js';
import { formatCode, formatOf } from './formats.js';
import type {
  AppAction,
  AppActionPane,
  AppFusedQuery,
  AppOpening,
  AppParameter,
  AppQueryModule,
  AppSelection,
  AppVariant,
  FilterInput,
  FilterPredicate,
  InputTest,
  Literal,
  ParameterDomain,
  ParameterInput,
  PlanInput,
  ScalarType,
  SheetModule,
  TemplateSegment,
  VariantCase,
} from './input.js';

const KIT = '@rayfin-migrate/kit';

/** Names a generated module imports or declares: an input key equal to one is not destructured. */
const TAKEN = new Set([
  'aliasFormat',
  'clock',
  'compare',
  'dax',
  'defineFused',
  'defineQuery',
  'defineRequest',
  'filters',
  'formats',
  'fused',
  'hasNull',
  'keepsAll',
  'measureNamesState',
  'noVariant',
  'oneOf',
  'optional',
  'parameters',
  'tableauDateFormat',
  'tableauFormat',
  'text',
  'unfused',
  'unserved',
  'values',
]);

/** A value of type `type` as a TypeScript expression of the kit's `InputValue` for it. */
export function valueCode(type: ScalarType, value: Literal): string {
  switch (value.kind) {
    case 'null':
      throw new Error(`a value of type ${type} is null`);
    case 'string':
    case 'date':
    case 'dateTime':
      return str(value.value);
    case 'boolean':
      return String(value.value);
    case 'integer':
      if (type === 'real') return realCode(String(value.value));
      return typeof value.value === 'bigint' ? `${value.value}n` : String(value.value);
    case 'real':
      return realCode(value.value);
  }
}

function realCode(text: string): string {
  const n = Number(text);
  if (!Number.isFinite(n)) throw new Error(`not a finite real: ${text}`);
  return Object.is(n, -0) ? '-0' : String(n);
}

/** Text inside a `dax` tagged template: line breaks kept, so that the query reads as the planner wrote it. */
export function daxText(text: string): string {
  let out = '';
  for (const [i, ch] of [...text].entries()) {
    const code = ch.codePointAt(0) ?? 0;
    if (ch === '\\' || ch === '`') out += `\\${ch}`;
    else if (ch === '$' && text[i + 1] === '{') out += '\\$';
    else if (ch === '\n' || ch === '\t') out += ch;
    else if (ch === '\r') out += '\\r';
    else if (code < 0x20 || /[\v\f\u0085\u00a0\u1680\u180e\u2000-\u200b\u2028\u2029\u202f\u205f\u3000\ufeff]/.test(ch)) {
      out += `\\u${code.toString(16).padStart(4, '0')}`;
    } else out += ch;
  }
  return out;
}

export interface Context {
  readonly name: string;
  readonly imports: Imports;
  /** Input id → its key and the input. */
  readonly inputs: ReadonlyMap<string, { readonly key: string; readonly input: PlanInput }>;
  /** How the query function names an input's value. */
  readonly ref: (key: string) => string;
}

function entryOf(ctx: Context, id: string): { readonly key: string; readonly input: PlanInput } {
  const entry = ctx.inputs.get(id);
  if (entry === undefined) throw new Error(`query ${ctx.name}: ${id} is not an input of the app`);
  return entry;
}

/** An input that holds a value (a parameter, the clock), with its type. */
function inputOf(ctx: Context, id: string): { readonly key: string; readonly type: ScalarType } {
  const { key: k, input } = entryOf(ctx, id);
  if (input.kind === 'filter') throw new Error(`query ${ctx.name}: ${id} is a filter, whose state is no value`);
  return { key: k, type: input.valueType };
}

/** A filter input. */
function filterOf(ctx: Context, id: string): { readonly key: string; readonly input: FilterInput } {
  const { key: k, input } = entryOf(ctx, id);
  if (input.kind !== 'filter') throw new Error(`query ${ctx.name}: ${id} is not a filter`);
  return { key: k, input };
}

const NUMERIC: ReadonlySet<string> = new Set(['integer', 'real']);

/** A test as a condition on the input's value: exact, as the kit's `holds` decides it. */
function testCode(ctx: Context, test: InputTest): string {
  if (test.kind === 'isEmpty') {
    ctx.imports.value(KIT, 'measureNamesState');
    const ref = ctx.ref(filterOf(ctx, test.input).key);
    return `measureNamesState(${ref}, [${test.members.map(str).join(', ')}]).kind ${test.outcome ? '===' : '!=='} 'empty'`;
  }
  if (test.kind === 'keepsAll' || test.kind === 'hasNull') {
    // The kit's `keepsAll` and `hasNull` test the state normalised, as the renderer does.
    ctx.imports.value(KIT, test.kind);
    return `${test.outcome ? '' : '!'}${test.kind}(${ctx.ref(filterOf(ctx, test.input).key)})`;
  }
  const { key: k, type } = inputOf(ctx, test.input);
  const ref = ctx.ref(k);
  if (test.kind === 'oneOf') {
    // A value of another type is never the same value (the kit's `holds` compares literals as they are).
    const values = test.values.filter((v) => v.kind === type);
    if (values.length === 0) return 'false';
    const [only] = values;
    if (values.length === 1 && only !== undefined && type !== 'real') return `${ref} === ${valueCode(type, only)}`;
    ctx.imports.value(KIT, 'oneOf');
    return `oneOf(${ref}, [${values.map((v) => valueCode(type, v)).join(', ')}])`;
  }
  const constant = test.value;
  let compareType: ScalarType | undefined;
  if (constant.kind === type) compareType = type;
  else if (NUMERIC.has(constant.kind) && NUMERIC.has(type)) compareType = 'real';
  if (compareType === undefined || constant.kind === 'null') {
    // A null, or a value of another type, never compares: Tableau's answer is undecided.
    return String(test.outcome === 'undecided');
  }
  ctx.imports.value(KIT, 'compare');
  return `compare.${compareType}(${ref}, ${str(test.op)}, ${valueCode(compareType, constant)}) === ${str(test.outcome)}`;
}

function caseCode(ctx: Context, c: VariantCase): string {
  if (c.tests.length === 0) return 'true';
  return c.tests.map((t) => testCode(ctx, t)).join(' && ');
}

function casesCode(ctx: Context, cases: readonly VariantCase[]): string {
  if (cases.length === 1 && cases[0] !== undefined) return caseCode(ctx, cases[0]);
  return cases.map((c) => (c.tests.length > 1 ? `(${caseCode(ctx, c)})` : caseCode(ctx, c))).join(' || ');
}

function segmentsCode(ctx: Context, segments: readonly TemplateSegment[]): string {
  let out = '';
  for (const segment of segments) {
    switch (segment.kind) {
      case 'text':
        out += daxText(segment.text);
        break;
      case 'slot': {
        const form = segment.form;
        if (form.kind === 'literal') {
          const { key: k, type } = inputOf(ctx, segment.input);
          out += `\${dax.${type}(${ctx.ref(k)})}`;
          break;
        }
        const { key: k, input } = filterOf(ctx, segment.input);
        const shape = form.kind === 'rankEnds' ? 'range' : form.kind === 'memberCondition' ? 'members' : form.kind;
        if (input.shape !== shape) throw new Error(`query ${ctx.name}: a ${form.kind} slot reads ${input.id}, a filter of ${input.shape}`);
        const on = form.kind === 'tuples' ? `[${form.columns.map(str).join(', ')}]` : str(form.column);
        const rank = (form.kind === 'range' || form.kind === 'rankEnds') && form.rank !== undefined ? `, { column: ${str(form.rank.column)}, table: ${str(form.rank.table)} }` : '';
        const members = form.kind === 'memberCondition' ? `, [${form.members.map(str).join(', ')}]` : '';
        out += `\${dax.${form.kind}(${on}, ${ctx.ref(k)}${rank}${members})}`;
        break;
      }
      case 'optional': {
        ctx.imports.value(KIT, 'optional');
        const when = segment.when.length === 0 ? 'true' : segment.when.map((t) => testCode(ctx, t)).join(' && ');
        // A filter slot refuses the states its group leaves out (one that keeps every row): such a group is written only when it holds.
        const lazy = writesFilter(segment.segments) ? '() => ' : '';
        out += `\${optional(${when}, ${lazy}dax\`${segmentsCode(ctx, segment.segments)}\`)}`;
        break;
      }
    }
  }
  return out;
}

function writesFilter(segments: readonly TemplateSegment[]): boolean {
  return segments.some((s) => (s.kind === 'slot' && s.form.kind !== 'literal') || (s.kind === 'optional' && writesFilter(s.segments)));
}

/** The statement returning a variant's query, or why there is none. */
function returnCode(ctx: Context, variant: AppVariant): string {
  if (variant.status === 'unserved') {
    ctx.imports.value(KIT, 'unserved');
    return `return unserved(${str(variant.check)}, [${variant.constructs.map(str).join(', ')}]);`;
  }
  ctx.imports.value(KIT, 'dax');
  if (variant.status === 'empty') return 'return dax.empty();';
  const columns = Object.entries(variant.columns ?? {});
  const renamed = columns.length === 0 ? '' : `.columns({ ${columns.map(([k, c]) => `${key(k)}: ${str(c)}`).join(', ')} })`;
  return `return dax\`${segmentsCode(ctx, variant.template.segments)}\`${renamed};`;
}

function casesOf(variant: AppVariant): readonly VariantCase[] {
  if (variant.status !== 'unserved') return variant.when ?? [];
  return variant.when === undefined ? [] : [variant.when];
}

/** A branch of a module's `query` function: the cases it applies in (none: every state left), and the statement it returns. */
export interface Arm {
  readonly cases: readonly VariantCase[];
  readonly code: () => string;
}

/**
 * The arms as a `switch` on one input, when every case is one `oneOf` test of it and its type
 * compares exactly with `===` (text, integers, booleans, dates); otherwise `undefined`.
 */
function switchCode(ctx: Context, variants: readonly Arm[], fallback: () => string): string | undefined {
  let on: string | undefined;
  for (const variant of variants) {
    for (const c of variant.cases) {
      const [test] = c.tests;
      if (c.tests.length !== 1 || test === undefined || test.kind !== 'oneOf') return undefined;
      if (on !== undefined && test.input !== on) return undefined;
      on = test.input;
    }
  }
  if (on === undefined) return undefined;
  const { key: k, type } = inputOf(ctx, on);
  if (type === 'real') return undefined;
  const seen = new Set<string>();
  const arms: string[] = [];
  let covered = false;
  for (const variant of variants) {
    const cases = variant.cases;
    if (cases.length === 0) {
      arms.push(`default:\n${variant.code()}`);
      covered = true;
      break;
    }
    const labels: string[] = [];
    for (const c of cases) {
      for (const v of c.tests[0]?.kind === 'oneOf' ? c.tests[0].values : []) {
        if (v.kind !== type) continue;
        const code = valueCode(type, v);
        if (seen.has(code)) continue;
        seen.add(code);
        labels.push(`case ${code}:`);
      }
    }
    if (labels.length > 0) arms.push(`${labels.join('\n')}\n${variant.code()}`);
  }
  if (!covered) arms.push(`default:\n${fallback()}`);
  return `switch (${ctx.ref(k)}) {\n${arms.join('\n')}\n}`;
}

/** The arms as `if` statements in order, the first whose case holds returning. */
function ifCode(ctx: Context, variants: readonly Arm[], fallback: () => string): string {
  const lines: string[] = [];
  for (const variant of variants) {
    if (variant.cases.length === 0) {
      lines.push(variant.code());
      return lines.join('\n');
    }
    lines.push(`if (${casesCode(ctx, variant.cases)}) {\n${variant.code()}\n}`);
  }
  lines.push(fallback());
  return lines.join('\n');
}

/** The `inputs` and `query` properties of a module's `defineQuery`. */
export function moduleQuery(name: string, module: AppQueryModule, parameters: readonly AppParameter[], imports: Imports): string {
  return queryFunction(name, module.inputs, parameters, imports, new Set(), (ctx) => {
    const arms = module.variants.map((variant): Arm => ({ cases: casesOf(variant), code: () => returnCode(ctx, variant) }));
    const fallback = (): string => {
      ctx.imports.value(KIT, 'noVariant');
      return `return noVariant(${str(ctx.name)});`;
    };
    return switchCode(ctx, arms, fallback) ?? ifCode(ctx, arms, fallback);
  });
}

/**
 * The `inputs` and `query` properties of a module whose `query` function `body` writes: the
 * function destructures the inputs it reads, unless a key is a name the module already uses
 * (`TAKEN`, or one of `reserved`), when it reads them from `values`.
 */
export function queryFunction(
  name: string,
  inputs: readonly { readonly input: string }[],
  parameters: readonly AppParameter[],
  imports: Imports,
  reserved: ReadonlySet<string>,
  body: (ctx: Context) => string,
): string {
  const byId = new Map(parameters.map((p) => [p.input.id, { key: p.key, input: p.input }]));
  const handles = new Map(parameters.map((p) => [p.input.id, handleCode(p)]));
  const read = inputs.map(({ input }) => {
    const p = byId.get(input);
    if (p === undefined) throw new Error(`query ${name}: ${input} is not an input of the app`);
    return { key: p.key, handle: handles.get(input) ?? '' };
  });
  const destructure = read.every(({ key: k }) => !TAKEN.has(k) && !reserved.has(k));
  const used = new Set<string>();
  const ref = (k: string): string => {
    used.add(k);
    return destructure ? k : `values.${k}`;
  };
  const ctx: Context = { name, imports, inputs: byId, ref };
  if (read.some(({ handle }) => handle.startsWith('parameters.'))) imports.value('../state/parameters', 'parameters');
  if (read.some(({ handle }) => handle.startsWith('clock.'))) imports.value('../state/clock', 'clock');
  if (read.some(({ handle }) => handle.startsWith('filters.'))) imports.value('../state/filters', 'filters');
  const code = body(ctx);
  // The function names only the inputs a case tests or a slot fills. Every input of the plan's
  // module stays in `inputs`, even one no case reads (an input that changes the plan's shape while
  // every state renders one text): the kit checks each declared filter's state against the size
  // bound, as the planner does, and `useQuery` follows each.
  const names = read.map(({ key: k }) => k).filter((k) => used.has(k));
  let params = 'values';
  if (names.length === 0) params = '';
  else if (destructure) params = `{ ${names.join(', ')} }`;
  return `inputs: { ${read.map(({ key: k, handle }) => `${k}: ${handle}`).join(', ')} },
  query: (${params}) => {
    ${code}
  },`;
}

/**
 * The `inputs` and `query` properties of a fused module's `defineFused`: for the values of the
 * inputs any member reads, the fused query and where each member's rows and columns are in it, or
 * that the members each send their own (`unfused`), also in a state no variant names.
 */
export function fusedQuery(fused: AppFusedQuery, members: ReadonlyMap<string, string>, parameters: readonly AppParameter[], imports: Imports): string {
  const exportOf = (query: string): string => {
    const name = members.get(query);
    if (name === undefined) throw new Error(`fused query ${fused.name}: its member ${query} is not a module of the app`);
    return name;
  };
  return queryFunction(fused.name, fused.inputs ?? [], parameters, imports, new Set(members.values()), (ctx) => {
    const unfusedCode = (): string => {
      ctx.imports.value(KIT, 'unfused');
      return 'return unfused();';
    };
    const arms = fused.variants.map(
      (variant): Arm => ({
        cases: variant.when ?? [],
        code: () => {
          if (variant.status === 'unfused') return unfusedCode();
          ctx.imports.value(KIT, 'dax', 'fused');
          const list = variant.members.map((m) => {
            const parts = [`query: ${exportOf(m.query)}`];
            if (m.grain !== undefined) parts.push(`grain: ${m.grain}`);
            parts.push(`columns: [${m.columns.map((c) => `[${str(c.member)}, ${str(c.fused)}]`).join(', ')}]`);
            return `{ ${parts.join(', ')} }`;
          });
          return `return fused(dax\`${segmentsCode(ctx, variant.template.segments)}\`, [${list.join(', ')}]);`;
        },
      }),
    );
    return switchCode(ctx, arms, unfusedCode) ?? ifCode(ctx, arms, unfusedCode);
  });
}

/** The handle a module names an input by: the parameter's in `state/parameters.ts`, the filter's in `state/filters.ts`, or the clock's in `state/clock.ts`. */
function handleCode({ key: k, input }: AppParameter): string {
  if (input.kind === 'clock') return input.valueType === 'date' ? 'clock.today' : 'clock.now';
  if (input.kind === 'filter') return `filters.${k}`;
  return `parameters.${k}`;
}

/** The filters among the app's inputs: what `state/filters.ts` declares. */
export function filterInputs(inputs: readonly AppParameter[]): { readonly key: string; readonly input: FilterInput }[] {
  return inputs.flatMap(({ key: k, input }) => (input.kind === 'filter' ? [{ key: k, input }] : []));
}

/** A literal as the plan writes it, as a TypeScript expression of the kit's `Literal`. */
export function literalCode(value: Literal): string {
  switch (value.kind) {
    case 'null':
      return `{ kind: 'null' }`;
    case 'integer':
      return `{ kind: 'integer', value: ${typeof value.value === 'bigint' ? `${value.value}n` : String(value.value)} }`;
    case 'boolean':
      return `{ kind: 'boolean', value: ${String(value.value)} }`;
    default:
      return `{ kind: ${str(value.kind)}, value: ${str(value.value)} }`;
  }
}

/** A filter's state as a TypeScript expression of the kit's `FilterPredicate`. */
export function predicateCode(p: FilterPredicate): string {
  switch (p.kind) {
    case 'all':
    case 'empty':
      return `{ kind: ${str(p.kind)} }`;
    case 'in':
    case 'notIn':
      return `{ kind: ${str(p.kind)}, values: [${p.values.map(literalCode).join(', ')}] }`;
    case 'range': {
      const parts = [`kind: 'range'`];
      if (p.min !== undefined) parts.push(`min: ${literalCode(p.min)}`);
      if (p.max !== undefined) parts.push(`max: ${literalCode(p.max)}`);
      if (p.keepNull === true) parts.push('keepNull: true');
      return `{ ${parts.join(', ')} }`;
    }
    case 'tuples':
      return `{ kind: 'tuples', rows: [${p.rows.map((row) => `[${row.map(literalCode).join(', ')}]`).join(', ')}] }`;
  }
}

function sourceCode(source: FilterInput['source']): string {
  if (source.kind === 'action') return `{ kind: 'action' }`;
  return source.group === undefined ? `{ kind: 'control' }` : `{ kind: 'control', group: ${str(source.group)} }`;
}

function readByCode(source: FilterInput['source']): string {
  if (source.kind === 'action') return 'Set by selecting marks: the filter actions that target one sheet.';
  const n = source.worksheets.length;
  return source.group === undefined
    ? `A filter control on ${n === 1 ? 'one sheet' : `${n} sheets`}.`
    : `A filter control shared by ${n === 1 ? 'one sheet' : `${n} sheets`} of its filter group.`;
}

/** `src/state/filters.ts`: the filters a viewer changes, each at its state in the workbook's saved state. */
export function filtersModule(inputs: readonly AppParameter[]): string {
  const entries = filterInputs(inputs).map(({ key: k, input }) => {
    return `${doc(`${readByCode(input.source)}`)}
  ${key(k)}: {
    id: ${str(input.id)},
    caption: ${str(input.caption)},
    shape: ${str(input.shape)},
    valueTypes: [${input.valueTypes.map(str).join(', ')}],
    source: ${sourceCode(input.source)},
    default: ${predicateCode(input.default)},
  },`;
  });
  return `import { defineFilters } from '${KIT}';

${doc("The filters a viewer changes: one per filter control (one for every sheet of its filter group) and one per sheet that filter actions target, each at its state in the workbook's saved state (where the app opens). A state is a predicate: every member (`all`), a list kept (`in`) or left out (`notIn`), none (`empty`), a range, or the selected marks (`tuples`). The query modules that read one re-run when it changes; controls set them through `useInput`, a chart's selection through the actions.")}
export const filters = defineFilters({
  ${entries.join('\n')}
});
`;
}

/** The IANA time zone the app reads the clock in (`state/clock.ts`): the plan's, the Tableau site's; none when no module reads the clock. @throws {Error} when the clock's inputs disagree. */
export function clockZone(inputs: readonly AppParameter[]): string | undefined {
  const zones = new Set(inputs.flatMap(({ input }) => (input.kind === 'clock' ? [input.timeZone] : [])));
  if (zones.size > 1) throw new Error(`the clock's inputs read it in different time zones: ${[...zones].join(', ')}`);
  return [...zones][0];
}

/** `src/state/clock.ts`: the kit's clock, set to read in the Tableau site's time zone before any module reads it. */
export function clockModule(timeZone: string): string {
  return `import { clock } from '${KIT}';

${doc(`TODAY() and NOW() read the clock in the time zone of the Tableau site the workbook was published to (the plan's, ${timeZone}), never the viewer's: the app reads it there, from one reading at page load. The query modules that read the clock import it from here, so the zone is set before the first reading.`)}
clock.setZone(${str(timeZone)});

export { clock };
`;
}

/** The parameters among the app's inputs: what `state/parameters.ts` declares (the clock is `state/clock.ts`). */
export function parameterInputs(
  inputs: readonly AppParameter[],
): (AppParameter & { readonly input: ParameterInput })[] {
  return inputs.flatMap((p) => (p.input.kind === 'parameter' ? [{ ...p, input: p.input }] : []));
}

function domainCode(type: ScalarType, domain: ParameterDomain): string {
  switch (domain.kind) {
    case 'any':
      return `{ kind: 'any' }`;
    case 'list':
      return `{ kind: 'list', values: [${domain.values.filter((v) => v.kind !== 'null').map((v) => valueCode(type, v)).join(', ')}] }`;
    case 'range': {
      const parts = [`kind: 'range'`];
      if (domain.min !== undefined && domain.min.kind !== 'null') parts.push(`min: ${valueCode(type, domain.min)}`);
      if (domain.max !== undefined && domain.max.kind !== 'null') parts.push(`max: ${valueCode(type, domain.max)}`);
      const step = domain.step;
      if (step !== undefined && (step.kind === 'integer' || step.kind === 'real')) parts.push(`step: ${valueCode(step.kind, step)}`);
      return `{ ${parts.join(', ')} }`;
    }
  }
}

/** `src/state/parameters.ts`: the app's inputs, each at its value in the workbook's saved state. */
export function parametersModule(parameters: readonly AppParameter[]): string {
  const used = new Set<string>();
  const entries = parameterInputs(parameters).map(({ key: k, input, tableauFormat, opening }) => {
    const numeric = input.valueType === 'integer' || input.valueType === 'real';
    const ref = numeric && tableauFormat !== undefined ? formatOf({ type: 'number', tableauFormat }) : undefined;
    const format = ref === undefined ? undefined : formatCode(ref, (name) => used.add(name));
    const notes = (input.unread ?? []).map((u) => `${u.construct}: ${u.message}`);
    const note = notes.length === 0 ? '' : `${doc(`What the workbook does not hold of this parameter: ${notes.join('; ')}.`)}\n  `;
    return `${note}${key(k)}: {
    id: ${str(input.id)},
    caption: ${str(input.caption)},
    type: ${str(input.valueType)},
    domain: ${domainCode(input.valueType, input.domain)},
    default: ${valueCode(input.valueType, input.default)},${format === undefined ? '' : `\n    format: ${format},`}${opening === undefined ? '' : `\n    opening: ${openingCode(opening)},`}
  },`;
  });
  return `import { ${['defineParameters', ...[...used].sort()].join(', ')} } from '${KIT}';

${doc("The workbook's parameters: the inputs a viewer can change, each with the values it can take and its value in the workbook's saved state (where the app opens). The query modules that read one re-run when it changes; controls set them through `useInput`.")}
export const parameters = defineParameters({
  ${entries.join('\n')}
});
`;
}

/** A parameter's opening as `state/parameters.ts` declares it: the query read at load, or why there is none. */
function openingCode(opening: AppOpening): string {
  return opening.kind === 'query'
    ? `{ kind: 'query', query: ${str(opening.query)}, dax: ${str(opening.dax)}, column: ${str(opening.column)} }`
    : `{ kind: 'refused', reason: ${str(opening.reason)} }`;
}

/** A property access of a generated object by key: `.key`, or `['a key']`. */
function prop(k: string): string {
  return key(k) === k ? `.${k}` : `[${key(k)}]`;
}

function list(names: readonly string[]): string {
  if (names.length <= 1) return names.join('');
  return `${names.slice(0, -1).join(', ')} and ${names[names.length - 1] ?? ''}`;
}

function paneCode(pane: AppActionPane): string {
  if ((pane.absent ?? []).length > 0) return `{ absent: [${(pane.absent ?? []).map(str).join(', ')}]${pane.noDimension === true ? ', noDimension: true' : ''} }`;
  return `[${(pane.fields ?? []).map(str).join(', ')}]`;
}

const CLEARING: Readonly<Record<string, string>> = {
  keepFiltered: 'keeps its last selection',
  showAll: 'shows every row',
  excludeAll: 'shows no row',
};

/**
 * `src/state/actions.ts`: the workbook's filter and parameter actions as the app answers them, and
 * each source chart's selection registration. A developer changes an action here: its sources,
 * its targets, what clearing does.
 * @throws {Error} when an action names a sheet, filter or parameter the app does not declare.
 */
export function actionsModule(
  actions: readonly AppAction[],
  selections: readonly AppSelection[],
  sheets: readonly SheetModule[],
  inputs: readonly AppParameter[],
): string {
  const sheetOf = (id: string): SheetModule => {
    const sheet = sheets.find((s) => s.id === id);
    if (sheet === undefined) throw new Error(`an action names the sheet ${id}, which the app does not draw`);
    return sheet;
  };
  const sourceCode = (source: { readonly sheet: string; readonly panes?: readonly AppActionPane[] }): string => {
    const panes = (source.panes ?? []).map((p) => `${String(p.pane)}: ${paneCode(p)}`);
    return `${key(sheetOf(source.sheet).domId)}: { ${panes.join(', ')} }`;
  };
  const inputOfKey = (k: string): AppParameter => {
    const input = inputs.find((i) => i.key === k);
    if (input === undefined) throw new Error(`an action sets the input ${k}, which the app does not declare`);
    return input;
  };
  const once = selections.some((s) => s.once === true);
  const registrars = [...(!once || selections.some((s) => s.once !== true) ? ['selectOn'] : []), ...(once ? ['selectOnce'] : [])];
  const kit = new Set<string>(registrars);
  let usesFilters = false;
  let usesParameters = false;
  const declarations = actions.map((action) => {
    switch (action.kind) {
      case 'filter': {
        kit.add('defineFilterAction');
        usesFilters = true;
        const names = action.sources.map((s) => `'${sheetOf(s.sheet).name}'`);
        const sources = action.sources.map((s) => `${sourceCode(s)},`);
        const targets = action.targets.map((target) => {
          inputOfKey(target.filter);
          const parts = [
            `filter: filters${prop(target.filter)}`, `clearing: ${str(target.clearing)}`,
            `target: ${str(target.target)}`, `fields: [${target.fields.map(str).join(', ')}]`,
          ];
          if (target.unserved === true) parts.push('unserved: true');
          if ((target.sources ?? []).length > 0) {
            // Only drawn sheets select marks: a source the app does not draw sets nothing.
            const drawn = (target.sources ?? []).flatMap((id) => sheets.filter((s) => s.id === id).map((s) => str(s.domId)));
            parts.push(`sources: [${drawn.join(', ')}]`);
          }
          return `{ ${parts.join(', ')} },`;
        });
        const clearing = [...new Set(action.targets.map((t) => CLEARING[t.clearing] ?? t.clearing))];
        const unserved = action.targets.some((t) => t.unserved === true)
          ? ' A target marked `unserved` is one the plan does not filter by the selection: any selection sets it to `empty`, which its sheet shows as unserved by name.'
          : '';
        const noDimension = action.sources.some((s) => (s.panes ?? []).some((p) => p.noDimension === true))
          ? ' A selection only of marks from a pane marked `noDimension` (no dimension at all, as a donut\'s hole) changes nothing, as in Tableau.'
          : '';
        const bySource = action.targets.some((t) => (t.sources ?? []).length > 0)
          ? ' A target listing `sources` is the filter of the sources that show its fields: a selection there sets it, and a selection on another source returns it to its clearing state, as Tableau replaces the selection.'
          : '';
        return `${doc(`Filter action '${action.caption}': selecting marks on ${list(names)} filters ${action.targets.length === 1 ? 'one target' : `${action.targets.length} targets`} to them, by the fields each pane carries (pane numbers as Tableau's; a pane listing \`absent\` fields refuses the selection). Clearing the selection ${list(clearing)}.${unserved}${noDimension}${bySource} The \`target\` and \`fields\` IDs name the worksheet and its fields so another action can release its filter.`)}
export const ${action.export} = defineFilterAction({
  id: ${str(action.id)},
  caption: ${str(action.caption)},
  sources: {
    ${sources.join('\n    ')}
  },
  targets: [
    ${targets.join('\n    ')}
  ],
});`;
      }
      case 'parameter': {
        kit.add('defineParameterAction');
        usesParameters = true;
        const parameter = inputOfKey(action.parameter);
        if (parameter.input.kind !== 'parameter') throw new Error(`the parameter action ${action.id} sets ${action.parameter}, which is not a parameter`);
        const type = parameter.input.valueType;
        const names = action.sources.map((s) => `'${sheetOf(s.sheet).name}'`);
        const sources = action.sources.map((s) => `${key(sheetOf(s.sheet).domId)}: ${str(s.field)},`);
        const clearing = action.clearing.kind === 'keep' ? `{ kind: 'keep' }` : `{ kind: 'assign', value: ${valueCode(type, action.clearing.value)} }`;
        return `${doc(`Parameter action '${action.caption}': selecting marks on ${list(names)} sets the parameter '${parameter.input.caption}' to the ${action.combine === 'attr' ? 'one value of the field the selected marks share' : `${action.combine} of the field over the selected marks`}. Clearing the selection ${action.clearing.kind === 'keep' ? 'keeps its value' : 'sets it back to the value below'}.`)}
export const ${action.export} = defineParameterAction({
  id: ${str(action.id)},
  caption: ${str(action.caption)},
  sources: {
    ${sources.join('\n    ')}
  },
  parameter: parameters${prop(action.parameter)},
  combine: ${str(action.combine)},
  clearing: ${clearing},
});`;
      }
      case 'refused': {
        kit.add('refusedAction');
        const names = action.sources.map((s) => `'${sheetOf(s).name}'`);
        return `${doc(`Action '${action.caption}' on ${list(names)}: the app does not answer it (${action.construct}), so a selection of marks there is refused, naming why, and changes nothing.`)}
export const ${action.export} = refusedAction({
  id: ${str(action.id)},
  caption: ${str(action.caption)},
  reason: ${str(`${action.construct}: ${action.reason}`)},
});`;
      }
      case 'highlight': {
        kit.add('defineHighlightAction');
        const sources = action.sources.map(sourceCode);
        const targets = action.targets.map((t) => `${key(sheetOf(t.sheet).domId)}: [${t.fields.map((f) => f === null ? 'null' : str(f)).join(', ')}]`);
        const sourceNames = action.sources.map((s) => sheetOf(s.sheet).name).join(', ');
        const targetNames = action.targets.map((t) => sheetOf(t.sheet).name).join(', ');
        return `${doc(`Highlight action '${action.caption}': selecting marks on ${sourceNames} highlights, on ${targetNames}, the marks with the same ${action.fields.join(', ')}; nothing is filtered. Clearing the selection removes the highlight.`)}
export const ${action.export} = defineHighlightAction({
  id: ${str(action.id)},
  caption: ${str(action.caption)},
  sources: { ${sources.join(', ')} },
  targets: { ${targets.join(', ')} },
});`;
      }
    }
  });
  const known = new Set(actions.map((a) => a.export));
  const registrations = selections.map((selection) => {
    const sheet = sheetOf(selection.sheet);
    for (const name of selection.actions) if (!known.has(name)) throw new Error(`the selection of ${sheet.name} applies ${name}, which is not declared`);
    const registrar = selection.once === true ? 'selectOnce' : 'selectOn';
    const onceNote = selection.once === true ? ' The selection ends with the click: an action of the workbook filters the clicked mark away.' : '';
    return `${doc(`What selecting marks on '${sheet.name}' changes: each mark through the pane its layer draws (by layer: ${selection.layerPanes.join(', ')}).${onceNote}`)}
export const ${selection.export} = ${registrar}(${str(sheet.domId)}, [${selection.layerPanes.join(', ')}], [${selection.actions.join(', ')}]);`;
  });
  const imports = [`import { ${[...kit].sort().join(', ')} } from '${KIT}';`];
  if (usesFilters) imports.push(`import { filters } from './filters';`);
  if (usesParameters) imports.push(`import { parameters } from './parameters';`);
  return `${imports.join('\n')}

${doc(`The workbook's actions: what selecting marks on a chart changes. A filter action sets filters of \`state/filters.ts\` to the selected marks, a parameter action sets a parameter of \`state/parameters.ts\` from them; an action the app does not answer refuses the selection by name. Each ${registrars.map((name) => `\`${name}\``).join(' or ')} registers a chart's actions so the selection store can apply them together.`)}

${declarations.join('\n\n')}

${registrations.join('\n\n')}
`;
}