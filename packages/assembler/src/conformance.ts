// Conformance in the app gates: the generated app's own query modules, as they are on disk, run
// in every state the planner checks its modules under (`conformance.json`, as `migrate plan --out`
// writes it), each compared with the plan's module for that state. A module that differs from the
// assembler's output was changed by hand: it is the developer's now, and a difference in it is
// reported as theirs rather than the tool's. The states the planner bounded away (`excess`: past its
// bounds, or a filter size state it checks on another worksheet) are not in the file: each module
// counts its own as left out, with the planner's reason. The fused and request modules are checked
// alike (`fused` and `requests` in the file): a fused module's query and the members it answers, a
// request's text and the statements it issues, each against the plan's in every state; they are
// reported among the modules, under their own names and their dashboard. A sheet the app does not
// draw, or draws as a placeholder, sends nothing: what the app leaves out for it is not run, and a
// request it keeps is compared with the plan's statements less those it leaves out.

import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

import { combine } from '@rayfin-migrate/kit/combine';
import { readConformance } from '@rayfin-migrate/kit/conformance';

import type { AppInput, FilterPredicate, Literal } from './input.js';
import { requestsOver } from './request.js';

/** An input's value in a state: a literal for a parameter or the clock, a predicate for a filter. */
export type StateValue = Literal | FilterPredicate;

/** One state of `conformance.json` (`rfm_plan::template::ConformanceCase`). */
export interface ConformanceCase {
  readonly worksheet: string;
  readonly label: string;
  /** A value per input id: a literal for a parameter or the clock, a predicate for a filter. */
  readonly state: Readonly<Record<string, StateValue>>;
  /** The planner's query in the state. */
  readonly query: string | null;
  readonly blocked?: readonly string[];
  /** The plan's module's query in the state. */
  readonly rendered: string | null;
  /** The plan's module answers the state with no rows and requires no query. */
  readonly renderedEmpty?: boolean;
  /** The constructs the plan's module names when it leaves the state unserved. */
  readonly unserved?: readonly string[];
  /** Why the plan's module has no answer for the state. */
  readonly problem?: string;
}

/** States of a worksheet's module the planner left out of `conformance.json` (`rfm_plan::template::ExcessStates`). */
export interface ExcessStates {
  readonly worksheet: string;
  readonly states: number;
  readonly reason: string;
}

/** Where a member's rows and columns are in a fused result, as the planner writes it (`rfm_ir::plan::FusedMember`). */
export interface PlannedFusedMember {
  readonly worksheet: string;
  readonly grain?: number;
  readonly columns: readonly { readonly member: string; readonly fused: string }[];
}

/** One state of a fused query's module (`rfm_plan::template::FusedConformanceCase`). */
export interface FusedConformanceCase {
  readonly fused: string;
  readonly label: string;
  readonly state: Readonly<Record<string, StateValue>>;
  /** The planner's fused query in the state; `null` where it does not fuse the members. */
  readonly query: string | null;
  readonly members?: readonly PlannedFusedMember[];
  /** The plan's module's query in the state; `null` where it is unfused. */
  readonly rendered: string | null;
  readonly renderedMembers?: readonly PlannedFusedMember[];
  readonly problem?: string;
}

/** Where a statement of a request comes from (`rfm_plan::requests::StatementSource`). */
export type PlannedStatement =
  | { readonly kind: 'fused'; readonly fused: string; readonly members: readonly PlannedFusedMember[] }
  | { readonly kind: 'worksheet'; readonly worksheet: string }
  | { readonly kind: 'total'; readonly worksheet: string; readonly total: string };

/** A statement of a request in a state with its own text and, for a fused query, its members' own texts (`rfm_plan::requests::StatementPart`). */
export interface StatementPart {
  readonly text: string;
  /** A fused query's members in the plan's order, each with its own text in the state; `null` where it issues nothing. */
  readonly members?: readonly { readonly worksheet: string; readonly text: string | null }[];
}

/** One state of a request (`rfm_plan::requests::RequestConformanceCase`). */
export interface RequestConformanceCase {
  readonly dashboard: string;
  readonly request: string;
  readonly label: string;
  readonly state: Readonly<Record<string, StateValue>>;
  readonly statements: readonly PlannedStatement[];
  /** The planner's statements in the state, combined; `null` where there are none. */
  readonly query: string | null;
  /** The plan's request in the state; `null` where it issues nothing. */
  readonly rendered: string | null;
  /**
   * Each of `statements` with its own text (a fused query's with its members'): what an app that
   * leaves a sheet out combines in their place. Absent from a file of before it was written.
   */
  readonly parts?: readonly StatementPart[];
  readonly problem?: string;
}

/** States of a fused query or a request the planner left out (`rfm_plan::template::GroupExcess`). */
export interface GroupExcess {
  readonly name: string;
  readonly states: number;
  readonly reason: string;
}

/** `conformance.json`: the states checked, and those the planner left out. */
export interface Conformance {
  readonly cases: readonly ConformanceCase[];
  readonly excess: readonly ExcessStates[];
  readonly fused?: readonly FusedConformanceCase[];
  readonly requests?: readonly RequestConformanceCase[];
  readonly fusedExcess?: readonly GroupExcess[];
  readonly requestExcess?: readonly GroupExcess[];
}

/**
 * What a module gave for a state. A fused module where it is unfused, and a request where it
 * issues no statement, give `unserved` with no construct.
 */
export type Answer =
  | { readonly kind: 'query'; readonly text: string }
  | { readonly kind: 'empty' }
  | { readonly kind: 'unserved'; readonly check?: string; readonly constructs: readonly string[] }
  | { readonly kind: 'error'; readonly message: string };

/** A state where the app's module and the plan's differ. */
export interface StateDifference {
  readonly label: string;
  readonly state: Readonly<Record<string, StateValue>>;
  readonly expected: Answer;
  readonly got: Answer;
  /** For two texts, the offset of the first character that differs (UTF-16 units). */
  readonly position?: number;
}

/** One query, fused or request module of the app (`rfm_ir::gates::ModuleConformance`). */
export interface ModuleConformance {
  /** The module's name: a query's, a fused query's or a request's. */
  readonly query: string;
  /** The worksheet; for a fused or request module, its dashboard. */
  readonly worksheet: string;
  /** The module's file, relative to the app. */
  readonly file: string;
  /** The file differs from what the assembler writes for the app's input. */
  readonly changedByHand: boolean;
  readonly states: number;
  readonly agree: number;
  readonly differences: readonly StateDifference[];
  /** Why the module could not be run at all. */
  readonly failure?: string;
  /** Why the module is not checked: the app has no sheet for it, or its sheet is a placeholder; either issues no query. */
  readonly notRun?: string;
  /** The planner's states for the worksheet that are not in `conformance.json` (its `excess`), and why (not among `states`). */
  readonly leftOut?: { readonly states: number; readonly reason: string };
}

export interface ConformanceResult {
  /** The states of the modules checked. */
  readonly states: number;
  readonly agree: number;
  /** The states of the modules not checked (`notRun`). */
  readonly notRun: number;
  /** The states left out of every module (`leftOut`). */
  readonly leftOut: number;
  readonly modules: readonly ModuleConformance[];
}

const QUERIES = 'packages/frontend/src/queries';

let hooked = false;

/**
 * Lets Node import the app's TypeScript as the bundler does: a relative import without an
 * extension is the `.ts` file (Node strips the types itself), and `<name>.dax?raw` (a static
 * query's text, which a fused or request module reaches through its members) is the file's text.
 */
function hookResolution(): void {
  if (hooked) return;
  hooked = true;
  registerHooks({
    resolve(specifier, context, next) {
      try {
        return next(specifier, context);
      } catch (error) {
        if (/^\.\.?\//u.test(specifier) && !/\.[cm]?[jt]sx?$/u.test(specifier)) return next(`${specifier}.ts`, context);
        throw error;
      }
    },
    load(url, context, next) {
      const raw = new URL(url);
      if (raw.protocol === 'file:' && raw.search === '?raw') {
        raw.search = '';
        return { format: 'module', source: `export default ${JSON.stringify(readFileSync(raw, 'utf8'))};`, shortCircuit: true };
      }
      return next(url, context);
    },
  });
}

/**
 * Reads `conformance.json` (format 2, written compact: `readConformance` of the kit expands it):
 * integers beyond 2^53 as `bigint`, as the app's inputs hold them.
 */
export function parseConformance(json: string): Conformance {
  const value = readConformance(json);
  if (!Array.isArray(value.cases)) throw new Error('conformance: expected an object with `cases`');
  const list = <T>(key: string): T[] => {
    const v = value[key];
    if (v !== undefined && !Array.isArray(v)) throw new Error(`conformance: \`${key}\` is not a list`);
    return (v ?? []) as T[];
  };
  return {
    cases: value.cases as ConformanceCase[],
    excess: list<ExcessStates>('excess'),
    fused: list<FusedConformanceCase>('fused'),
    requests: list<RequestConformanceCase>('requests'),
    fusedExcess: list<GroupExcess>('fusedExcess'),
    requestExcess: list<GroupExcess>('requestExcess'),
  };
}

function expectedOf(c: ConformanceCase): Answer {
  if (c.rendered !== null) return { kind: 'query', text: c.rendered };
  if (c.renderedEmpty === true) return { kind: 'empty' };
  if (c.unserved !== undefined) return { kind: 'unserved', constructs: c.unserved };
  return { kind: 'error', message: c.problem ?? 'the plan has no answer' };
}

interface Definition {
  readonly name: string;
  render(state?: Readonly<Record<string, StateValue>>):
    | { readonly kind: 'query'; readonly text: string }
    | { readonly kind: 'empty' }
    | { readonly kind: 'unserved'; readonly check: string; readonly constructs: readonly string[] };
}

function isDefinition(value: unknown, name: string): value is Definition {
  if (value === null || typeof value !== 'object') return false;
  const v = value as { name?: unknown; render?: unknown };
  return v.name === name && typeof v.render === 'function';
}

function answer(definition: Definition, state: Readonly<Record<string, StateValue>>): Answer {
  try {
    const got = definition.render(state);
    return got.kind === 'empty'
      ? got
      : got.kind === 'query'
        ? { kind: 'query', text: got.text }
        : { kind: 'unserved', check: got.check, constructs: got.constructs };
  } catch (error) {
    return { kind: 'error', message: error instanceof Error ? error.message : String(error) };
  }
}

/** Whether `got` is the plan's answer; and for two texts, where they first differ. */
function compareAnswers(expected: Answer, got: Answer): { readonly same: boolean; readonly position?: number } {
  if (expected.kind === 'query' && got.kind === 'query') {
    if (expected.text === got.text) return { same: true };
    let i = 0;
    while (i < expected.text.length && i < got.text.length && expected.text[i] === got.text[i]) i += 1;
    return { same: false, position: i };
  }
  if (expected.kind === 'unserved' && got.kind === 'unserved') return { same: JSON.stringify(expected.constructs) === JSON.stringify(got.constructs) };
  return { same: expected.kind === got.kind };
}

/** A fused module of the app, as the kit defines it. */
interface FusedModule {
  readonly kind: 'fused';
  readonly name: string;
  render(state?: Readonly<Record<string, StateValue>>):
    | {
        readonly kind: 'fused';
        readonly text: string;
        readonly members: readonly { readonly query: { readonly name: string }; readonly grain?: number | undefined; readonly columns: readonly (readonly [string, string])[] }[];
      }
    | { readonly kind: 'unfused' };
}

/** A request module of the app, as the kit defines it. */
interface RequestModule {
  readonly name: string;
  statements(state?: Readonly<Record<string, StateValue>>): readonly { readonly name: string; readonly dax: string }[];
  text(state?: Readonly<Record<string, StateValue>>): string | undefined;
}

function isFusedModule(value: unknown, name: string): value is FusedModule {
  if (value === null || typeof value !== 'object') return false;
  const v = value as { kind?: unknown; name?: unknown; render?: unknown };
  return v.kind === 'fused' && v.name === name && typeof v.render === 'function';
}

function isRequestModule(value: unknown, name: string): value is RequestModule {
  if (value === null || typeof value !== 'object') return false;
  const v = value as { name?: unknown; statements?: unknown; text?: unknown };
  return v.name === name && typeof v.statements === 'function' && typeof v.text === 'function';
}

/** A fused module where it is unfused, or a request where it issues nothing. */
const NOTHING: Answer = { kind: 'unserved', constructs: [] };

/** A member as `<query>@<grain>:<member>=<fused>,…`, to compare the plan's and the app's. */
function memberKey(query: string, grain: number | undefined, columns: readonly (readonly [string, string])[]): string {
  return `${query}@${grain ?? ''}:${columns.map(([m, f]) => `${m}=${f}`).join(',')}`;
}

/** Whether `file` differs from what the assembler writes. */
function changed(source: Buffer, tool: string | Uint8Array | undefined): boolean {
  return tool === undefined || Buffer.compare(source, typeof tool === 'string' ? Buffer.from(tool) : Buffer.from(tool)) !== 0;
}

/**
 * A query that reads no input: its one text, `<name>.dax` (written with a final newline), is the
 * answer in every state.
 */
function fixedText(
  root: string,
  base: Omit<ModuleConformance, 'changedByHand' | 'agree' | 'differences'>,
  own: readonly ConformanceCase[],
  generated: ReadonlyMap<string, string | Uint8Array>,
): ModuleConformance {
  const file = base.file.replace(/\.ts$/u, '.dax');
  let source: Buffer;
  try {
    source = readFileSync(join(root, ...file.split('/')));
  } catch {
    return { ...base, file, changedByHand: false, agree: 0, differences: [], failure: `${file} is missing` };
  }
  const text = source.toString('utf8');
  const differences: StateDifference[] = [];
  for (const c of own) {
    const planned = expectedOf(c);
    const expected: Answer = planned.kind === 'query' && !planned.text.endsWith('\n') ? { kind: 'query', text: `${planned.text}\n` } : planned;
    const { same, position } = compareAnswers(expected, { kind: 'query', text });
    if (!same) differences.push({ label: c.label, state: c.state, expected, got: { kind: 'query', text }, ...(position === undefined ? {} : { position }) });
  }
  return { ...base, file, changedByHand: changed(source, generated.get(file)), agree: own.length - differences.length, differences };
}

/** A module file of the app loaded, or why it could not be. */
async function load<T>(
  root: string,
  file: string,
  generated: ReadonlyMap<string, string | Uint8Array>,
  pick: (value: unknown) => value is T,
  missing: string,
): Promise<{ readonly changedByHand: boolean; readonly definition?: T; readonly failure?: string }> {
  const path = join(root, ...file.split('/'));
  let source: Buffer;
  try {
    source = readFileSync(path);
  } catch {
    return { changedByHand: false, failure: `${file} is missing` };
  }
  const changedByHand = changed(source, generated.get(file));
  try {
    const exported = (await import(pathToFileURL(path).href)) as Record<string, unknown>;
    const definition = Object.values(exported).find(pick);
    return definition === undefined ? { changedByHand, failure: `${file} ${missing}` } : { changedByHand, definition };
  } catch (error) {
    return { changedByHand, failure: `cannot load ${file}: ${error instanceof Error ? error.message : String(error)}` };
  }
}

function byName<T>(items: readonly T[], name: (item: T) => string): Map<string, T[]> {
  const out = new Map<string, T[]>();
  for (const item of items) out.set(name(item), [...(out.get(name(item)) ?? []), item]);
  return out;
}

function leftOutOf(excess: readonly GroupExcess[], name: string): { readonly leftOut?: { readonly states: number; readonly reason: string } } {
  const own = excess.filter((e) => e.name === name);
  if (own.length === 0) return {};
  return { leftOut: { states: own.reduce((n, e) => n + e.states, 0), reason: [...new Set(own.map((e) => e.reason))].join('; ') } };
}

/**
 * The fused and request modules of the app checked in their states: each fused module's query and
 * members, each request's text and statements, against the plan's. A sheet the app does not draw
 * (no component shows it) or draws as a placeholder sends nothing: a fused group with such a member
 * is left out and its other members send their own queries in its place, and a request leaves such
 * a sheet's statement out. A group left out so, and a request with nothing left to send, is not
 * run and says why; a request that remains is compared, state by state, with the plan's statements
 * (`parts`) less those the app leaves out, combined as the kit combines them.
 */
async function groupModules(
  root: string,
  input: AppInput,
  conformance: Conformance,
  generated: ReadonlyMap<string, string | Uint8Array>,
): Promise<ModuleConformance[]> {
  const queryOf = new Map(input.sheets.map((s) => [s.id, s.query ?? s.id]));
  const queryName = (worksheet: string): string => queryOf.get(worksheet) ?? worksheet;
  // A total's query module, by its worksheet and kind: the app sends those its sheets draw.
  const totalOf = new Map<string, string>(input.sheets.flatMap((s) => (s.totals ?? []).map((t) => [`${s.id}\u0000${t.kind}`, t.query.name] as const)));
  const totalName = (worksheet: string, total: string): string | undefined => totalOf.get(`${worksheet}\u0000${total}`);
  const modules = [...input.queries.map((q) => q.name), ...totalOf.values()];
  const emitted = new Set(modules.filter((n) => generated.has(`${QUERIES}/${n}.ts`)));
  const sendsTotal = (worksheet: string, total: string): boolean => {
    const name = totalName(worksheet, total);
    return name !== undefined && emitted.has(name);
  };
  const app = requestsOver(input, emitted);
  const appFused = new Set(app.fused.map((f) => f.name));
  const appRequests = new Map(app.requests.map((r) => [r.name, r]));
  const declaredFused = new Map((input.fused ?? []).map((f) => [f.name, f]));
  const declaredRequests = new Map((input.requests ?? []).map((r) => [r.name, r]));
  // Whether a worksheet sends its query: drawn, and not as a placeholder.
  const sends = (worksheet: string): boolean => emitted.has(queryName(worksheet));
  const drawn = new Set(input.sheets.map((s) => s.id));
  const leftOut = (worksheets: readonly string[]): string =>
    [...new Set(worksheets)]
      .map((w) => (drawn.has(w) ? `${queryName(w)} (drawn as a placeholder, which sends no query)` : `${w} (not drawn: the app draws no component for it)`))
      .join(', ');
  // Each fused group's members in the plan's order, as the file gives them, and its dashboard.
  const groupMembers = new Map<string, string[]>();
  const groupDashboard = new Map<string, string>();
  const addMembers = (fused: string, members: readonly { readonly worksheet: string }[] | undefined): void => {
    const known = groupMembers.get(fused) ?? [];
    for (const m of members ?? []) if (!known.includes(m.worksheet)) known.push(m.worksheet);
    groupMembers.set(fused, known);
  };
  for (const c of conformance.requests ?? []) {
    c.statements.forEach((s, i) => {
      if (s.kind !== 'fused') return;
      addMembers(s.fused, c.parts?.[i]?.members ?? s.members);
      if (!groupDashboard.has(s.fused)) groupDashboard.set(s.fused, c.dashboard);
    });
  }
  for (const c of conformance.fused ?? []) {
    addMembers(c.fused, c.members);
    addMembers(c.fused, c.renderedMembers);
  }
  const differs = (expected: Answer, got: Answer, c: { readonly label: string; readonly state: Readonly<Record<string, StateValue>> }): StateDifference | undefined => {
    const { same, position } = compareAnswers(expected, got);
    return same ? undefined : { label: c.label, state: c.state, expected, got, ...(position === undefined ? {} : { position }) };
  };
  const out: ModuleConformance[] = [];

  for (const [name, own] of byName(conformance.fused ?? [], (c) => c.fused)) {
    const declared = declaredFused.get(name);
    const file = `${QUERIES}/${name}.ts`;
    const base = { query: name, worksheet: declared?.dashboard ?? groupDashboard.get(name) ?? '', file, states: own.length, ...leftOutOf(conformance.fusedExcess ?? [], name) };
    const silent = (groupMembers.get(name) ?? []).filter((w) => !sends(w));
    if (declared === undefined && silent.length === 0) {
      out.push({ ...base, changedByHand: false, agree: 0, differences: [], failure: `the app has no fused query ${name}` });
      continue;
    }
    if (declared === undefined || !appFused.has(name)) {
      const placeholders =
        silent.length > 0
          ? leftOut(silent)
          : (declared?.members ?? [])
              .filter((m) => !emitted.has(m))
              .map((m) => `${m} (drawn as a placeholder, which sends no query)`)
              .join(', ');
      const notRun = placeholders.length > 0 ? `its members ${placeholders} send nothing: the app leaves the group out and its other members send their own` : 'no request of the app issues it';
      out.push({ ...base, changedByHand: false, agree: 0, differences: [], notRun });
      continue;
    }
    const loaded = await load(root, file, generated, (v): v is FusedModule => isFusedModule(v, name), `exports no fused query ${name}`);
    const { definition } = loaded;
    if (definition === undefined) {
      out.push({ ...base, changedByHand: loaded.changedByHand, agree: 0, differences: [], failure: loaded.failure ?? `${file} cannot be read` });
      continue;
    }
    const differences: StateDifference[] = [];
    for (const c of own) {
      const expected: Answer = c.rendered !== null ? { kind: 'query', text: c.rendered } : c.problem !== undefined ? { kind: 'error', message: c.problem } : NOTHING;
      let got: Answer;
      let members: string[] = [];
      try {
        const r = definition.render(c.state);
        if (r.kind === 'fused') {
          got = { kind: 'query', text: r.text };
          members = r.members.map((m) => memberKey(m.query.name, m.grain, m.columns));
        } else got = NOTHING;
      } catch (error) {
        got = { kind: 'error', message: error instanceof Error ? error.message : String(error) };
      }
      let difference = differs(expected, got, c);
      if (difference === undefined && expected.kind === 'query') {
        const planned = (c.renderedMembers ?? []).map((m) => memberKey(queryName(m.worksheet), m.grain, m.columns.map((x) => [x.member, x.fused] as const)));
        if (JSON.stringify(planned) !== JSON.stringify(members)) {
          difference = { label: c.label, state: c.state, expected, got: { kind: 'error', message: `the same text for other members: ${members.join('; ')} (the plan's: ${planned.join('; ')})` } };
        }
      }
      if (difference !== undefined) differences.push(difference);
    }
    out.push({ ...base, changedByHand: loaded.changedByHand, agree: own.length - differences.length, differences });
  }

  for (const [name, own] of byName(conformance.requests ?? [], (c) => c.request)) {
    const declared = declaredRequests.get(name);
    const file = `${QUERIES}/${name}.ts`;
    const base = { query: name, worksheet: declared?.dashboard ?? own[0]?.dashboard ?? '', file, states: own.length, ...leftOutOf(conformance.requestExcess ?? [], name) };
    const sheets = [...new Set(own.flatMap((c) => c.statements.flatMap((s) => (s.kind === 'worksheet' ? [s.worksheet] : s.kind === 'total' ? [] : (groupMembers.get(s.fused) ?? [])))))];
    const silent = sheets.filter((w) => !sends(w));
    const totals = [...new Set(own.flatMap((c) => c.statements.flatMap((s) => (s.kind === 'total' ? [`${s.total} total of ${queryName(s.worksheet)}`] : []))))];
    const undrawn = own.flatMap((c) => c.statements.flatMap((s) => (s.kind === 'total' && !sendsTotal(s.worksheet, s.total) ? [`${s.total} total of ${queryName(s.worksheet)}`] : [])));
    const silentTotals = [...new Set(undrawn)];
    const kept = appRequests.get(name);
    if (declared === undefined || kept === undefined) {
      if (sheets.length + totals.length > 0 && silent.length === sheets.length && silentTotals.length === totals.length) {
        const what = [...(silent.length > 0 ? [leftOut(silent)] : []), ...(silentTotals.length > 0 ? [`${silentTotals.join(', ')} (not drawn)`] : [])].join(', ');
        out.push({ ...base, changedByHand: false, agree: 0, differences: [], notRun: `every sheet and total it issues for sends nothing (${what}): the app has no such request` });
      } else {
        out.push({ ...base, changedByHand: false, agree: 0, differences: [], failure: `the app has no request ${name}` });
      }
      continue;
    }
    // A fused statement the app keeps: every member sends its query.
    const keepsGroup = (s: PlannedStatement, part: StatementPart | undefined): boolean => s.kind === 'fused' && (part?.members ?? s.members).every((m) => sends(m.worksheet));
    const leaves = (c: RequestConformanceCase): boolean =>
      c.statements.some((s, i) => (s.kind === 'worksheet' ? !sends(s.worksheet) : s.kind === 'total' ? !sendsTotal(s.worksheet, s.total) : !keepsGroup(s, c.parts?.[i])));
    if (own.some((c) => leaves(c) && c.parts?.length !== c.statements.length)) {
      const what = [...(silent.length > 0 ? [leftOut(silent)] : []), ...(silentTotals.length > 0 ? [`${silentTotals.join(', ')} (not drawn)`] : [])].join(', ');
      const notRun = `the app's request leaves out ${what}, and the conformance file has no statements' own texts to check what it sends in their place (written before it held them)`;
      out.push({ ...base, changedByHand: false, agree: 0, differences: [], notRun });
      continue;
    }
    const loaded = await load(root, file, generated, (v): v is RequestModule => isRequestModule(v, name), `exports no request ${name}`);
    const { definition } = loaded;
    if (definition === undefined) {
      out.push({ ...base, changedByHand: loaded.changedByHand, agree: 0, differences: [], failure: loaded.failure ?? `${file} cannot be read` });
      continue;
    }
    const differences: StateDifference[] = [];
    for (const c of own) {
      let expected: Answer = c.rendered !== null ? { kind: 'query', text: c.rendered } : c.problem !== undefined ? { kind: 'error', message: c.problem } : NOTHING;
      let planned = c.statements.map((s) => (s.kind === 'fused' ? s.fused : s.kind === 'total' ? (totalName(s.worksheet, s.total) ?? s.worksheet) : queryName(s.worksheet)));
      if (c.rendered !== null && leaves(c)) {
        // What the app sends: the plan's statements less those it leaves out, a fused group it
        // leaves out replaced by its members that send, each its own text.
        const texts: string[] = [];
        planned = [];
        c.statements.forEach((s, i) => {
          const part = c.parts?.[i];
          if (part === undefined) return;
          if (s.kind === 'worksheet') {
            if (!sends(s.worksheet)) return;
            texts.push(part.text);
            planned.push(queryName(s.worksheet));
          } else if (s.kind === 'total') {
            const name = totalName(s.worksheet, s.total);
            if (name === undefined || !emitted.has(name)) return;
            texts.push(part.text);
            planned.push(name);
          } else if (keepsGroup(s, part)) {
            texts.push(part.text);
            planned.push(s.fused);
          } else {
            for (const m of part.members ?? []) {
              if (m.text === null || !sends(m.worksheet)) continue;
              texts.push(m.text);
              planned.push(queryName(m.worksheet));
            }
          }
        });
        try {
          expected = texts.length === 0 ? NOTHING : { kind: 'query', text: combine(texts).text };
        } catch (error) {
          expected = { kind: 'error', message: error instanceof Error ? error.message : String(error) };
        }
      }
      let got: Answer;
      let statements: string[] = [];
      try {
        const text = definition.text(c.state);
        statements = definition.statements(c.state).map((s) => s.name);
        got = text === undefined ? NOTHING : { kind: 'query', text };
      } catch (error) {
        got = { kind: 'error', message: error instanceof Error ? error.message : String(error) };
      }
      let difference = differs(expected, got, c);
      if (difference === undefined && expected.kind === 'query') {
        if (JSON.stringify(planned) !== JSON.stringify(statements)) {
          difference = { label: c.label, state: c.state, expected, got: { kind: 'error', message: `the same text from other statements: ${statements.join(', ')} (the plan's: ${planned.join(', ')})` } };
        }
      }
      if (difference !== undefined) differences.push(difference);
    }
    out.push({ ...base, changedByHand: loaded.changedByHand, agree: own.length - differences.length, differences });
  }
  return out;
}

/**
 * Runs each query module of the app at `root` in every state `conformance` gives for its worksheet:
 * a module that reads inputs through its `render`, one that reads none by its fixed text.
 * `generated`: the files the assembler writes for `input` (to tell a module changed by hand).
 */
export async function checkConformance(
  root: string,
  input: AppInput,
  conformance: Conformance,
  generated: ReadonlyMap<string, string | Uint8Array>,
): Promise<ConformanceResult> {
  hookResolution();
  const byWorksheet = new Map<string, ConformanceCase[]>();
  for (const c of conformance.cases) byWorksheet.set(c.worksheet, [...(byWorksheet.get(c.worksheet) ?? []), c]);
  const excess = new Map<string, { states: number; reasons: string[] }>();
  for (const e of conformance.excess) {
    const entry = excess.get(e.worksheet) ?? { states: 0, reasons: [] };
    entry.states += e.states;
    if (!entry.reasons.includes(e.reason)) entry.reasons.push(e.reason);
    excess.set(e.worksheet, entry);
  }
  const modules: ModuleConformance[] = [];
  for (const [worksheet, own] of byWorksheet) {
    const left = excess.get(worksheet);
    const sheet = input.sheets.find((s) => s.id === worksheet);
    const query = sheet === undefined ? undefined : input.queries.find((q) => q.name === sheet.query);
    const name = query?.name ?? sheet?.query ?? worksheet;
    const file = `${QUERIES}/${name}.ts`;
    const base = { query: name, worksheet, file, states: own.length, ...(left === undefined ? {} : { leftOut: { states: left.states, reason: left.reasons.join('; ') } }) };
    const fail = (failure: string, changedByHand = false): ModuleConformance => ({ ...base, changedByHand, agree: 0, differences: [], failure });
    if (sheet === undefined) {
      // A worksheet the planner plans but the app does not show (hidden, e.g. only in a tooltip).
      modules.push({ ...base, changedByHand: false, agree: 0, differences: [], notRun: 'the app has no sheet for the worksheet and issues no query for it' });
      continue;
    }
    if (query === undefined) {
      modules.push(fail(`the app has no query for worksheet ${worksheet}`));
      continue;
    }
    if ((sheet.blockers ?? []).length > 0) {
      const constructs = [...new Set((sheet.blockers ?? []).map((b) => b.construct))].join(', ');
      modules.push({ ...base, changedByHand: false, agree: 0, differences: [], notRun: `the sheet is a placeholder (${constructs}) and issues no query` });
      continue;
    }
    if (query.module === undefined) {
      modules.push(fixedText(root, base, own, generated));
      continue;
    }
    const path = join(root, ...file.split('/'));
    let source: Buffer;
    try {
      source = readFileSync(path);
    } catch {
      modules.push(fail(`${file} is missing`));
      continue;
    }
    const tool = generated.get(file);
    const changedByHand = changed(source, tool);
    let definition: Definition | undefined;
    try {
      const exported = (await import(pathToFileURL(path).href)) as Record<string, unknown>;
      definition = Object.values(exported).find((v): v is Definition => isDefinition(v, name));
    } catch (error) {
      modules.push(fail(`cannot load ${file}: ${error instanceof Error ? error.message : String(error)}`, changedByHand));
      continue;
    }
    if (definition === undefined) {
      modules.push(fail(`${file} exports no query ${name} that reads inputs`, changedByHand));
      continue;
    }
    const differences: StateDifference[] = [];
    for (const c of own) {
      const expected = expectedOf(c);
      const got = answer(definition, c.state);
      const { same, position } = compareAnswers(expected, got);
      if (!same) differences.push({ label: c.label, state: c.state, expected, got, ...(position === undefined ? {} : { position }) });
    }
    modules.push({ ...base, changedByHand, agree: own.length - differences.length, differences });
  }
  modules.push(...(await groupModules(root, input, conformance, generated)));
  modules.sort((a, b) => (a.query < b.query ? -1 : a.query > b.query ? 1 : 0));
  const checked = modules.filter((m) => m.notRun === undefined);
  const states = checked.reduce((n, m) => n + m.states, 0);
  const agree = checked.reduce((n, m) => n + m.agree, 0);
  const notRun = modules.reduce((n, m) => n + (m.notRun === undefined ? 0 : m.states), 0);
  const leftOut = modules.reduce((n, m) => n + (m.leftOut?.states ?? 0), 0);
  return { states, agree, notRun, leftOut, modules };
}
