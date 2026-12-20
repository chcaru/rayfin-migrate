// The generated source of every fixture workbook's query modules and inputs (the kit's artifact,
// which crates/plan/tests/modules.rs generates from every synthetic fixture workbook) is source the
// app builds: it typechecks under the app template's compiler options and lints under the app's
// rules, as gate G6 holds a generated app to. module.test.ts runs the same code; this test holds
// what it says (an input it names and never reads fails both here and in the app). Each workbook's
// fused and request modules are among them, over its query modules and static queries.

import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import js from '@eslint/js';
import * as kit from '@rayfin-migrate/kit';
import { readConformanceStates } from '@rayfin-migrate/kit/conformance';
import { ESLint } from 'eslint';
import { defineConfig } from 'eslint/config';
import ts from 'typescript';
import tseslint from 'typescript-eslint';
import { describe, expect, it } from 'vitest';

import type { AppParameter, AppQueryModule, AppVariant, PlanInput, QueryModule } from '../input.js';
import { clockModule, clockZone, filtersModule, parameterInputs, parametersModule } from '../module.js';
import { queryModule } from '../query.js';
import { fusedModule, requestModule, requestsIndex } from '../request.js';
import { appFused, appRequest, type FusedUnit, queryNames, type RequestUnit } from './groups.js';

const repo = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', '..');

interface Artifact {
  readonly workbooks: readonly {
    readonly fixture: string;
    readonly inputs: readonly PlanInput[];
    readonly modules: readonly { readonly worksheet: string; readonly module: kit.QueryModule }[];
    readonly fused?: readonly FusedUnit[];
    readonly requests?: readonly RequestUnit[];
  }[];
}

const artifact = readConformanceStates(kit.parseContract(readFileSync(join(repo, 'packages', 'kit', 'src', 'dax', '__fixtures__', 'conformance.json'), 'utf8'))) as Artifact;

/** The plan's module as the app input carries it (as module.test.ts builds it). */
function appModule(module: kit.QueryModule): AppQueryModule {
  const variants: AppVariant[] = module.variants.flatMap((v): AppVariant[] => {
    if (v.status === 'served') return [{ status: 'served', ...(v.when === undefined ? {} : { when: v.when }), template: v.template }];
    if (v.status === 'empty') return [v];
    if (v.when === undefined) return [{ status: 'unserved', check: kit.checkName(undefined), constructs: v.constructs }];
    return v.when.map((c) => ({ status: 'unserved', when: c, check: kit.checkName(c.tests), constructs: v.constructs }));
  });
  return { status: module.status, inputs: module.inputs, variants };
}

/** Keys for the inputs; with `taken`, the first is `values`, a name the module may not destructure. */
function parametersOf(inputs: readonly PlanInput[], taken: boolean): AppParameter[] {
  return inputs.map((input, i) => {
    if (input.kind === 'clock') return { key: input.valueType === 'date' ? 'today' : 'now', input };
    return { key: taken && i === 0 ? 'values' : `input${i}`, input };
  });
}

/** Each workbook as the files of an app's `src/`, in a directory of its own (never written to disk), twice: its inputs destructured, and read as `values.<key>`; with its fused and request modules over them. */
function sources(root: string): Map<string, string> {
  const files = new Map<string, string>();
  // Vite's declaration of a `?raw` import, which a static query's text is.
  files.set(`${root}/raw.d.ts`, "declare module '*?raw' {\n  const text: string;\n  export default text;\n}\n");
  for (const [w, workbook] of artifact.workbooks.entries()) {
    for (const taken of [false, true]) {
      const src = `${root}/w${w}${taken ? 'v' : ''}/src`;
      const parameters = parametersOf(workbook.inputs, taken);
      if (parameterInputs(parameters).length > 0) files.set(`${src}/state/parameters.ts`, parametersModule(parameters));
      if (parameters.some((p) => p.input.kind === 'filter')) files.set(`${src}/state/filters.ts`, filtersModule(parameters));
      const zone = clockZone(parameters);
      if (zone !== undefined) files.set(`${src}/state/clock.ts`, clockModule(zone));
      const queries = new Map<string, QueryModule>();
      for (const [m, { worksheet, module }] of workbook.modules.entries()) {
        // A module that reads no input is a static query in the app (its `.dax`), as below.
        if (module.inputs.length === 0) continue;
        const name = `q${m}`;
        const query = { name, export: name, sheet: worksheet, fields: [], module: appModule(module) };
        queries.set(name, query);
        files.set(`${src}/queries/${name}.ts`, queryModule(query, worksheet, parameters));
      }
      const name = queryNames(workbook.modules);
      // A worksheet a group or request names: its module's, or a static query's.
      const query = (worksheet: string): string => {
        const own = name(worksheet);
        if (!queries.has(own)) {
          const q = { name: own, export: own, sheet: worksheet, fields: [] };
          queries.set(own, q);
          files.set(`${src}/queries/${own}.ts`, queryModule(q, worksheet, parameters));
        }
        return own;
      };
      const fused = new Map((workbook.fused ?? []).map((unit) => [unit.fused, appFused(unit, 'db:Board', query)]));
      for (const group of fused.values()) files.set(`${src}/queries/${group.name}.ts`, fusedModule(group, queries, parameters));
      const requests = (workbook.requests ?? []).flatMap((unit) => appRequest(unit, query) ?? []);
      for (const request of requests) files.set(`${src}/queries/${request.name}.ts`, requestModule(request, queries, fused));
      if (requests.length > 0) files.set(`${src}/queries/requests.ts`, requestsIndex(requests));
    }
  }
  return files;
}

/** The app's compiler options: the template frontend's (`types` aside: these modules use no Vite type). */
function appOptions(): ts.CompilerOptions {
  const config = join(repo, 'examples', 'skeleton-app', 'packages', 'frontend', 'tsconfig.json');
  const parsed = ts.getParsedCommandLineOfConfigFile(config, {}, { ...ts.sys, onUnRecoverableConfigFileDiagnostic: () => undefined });
  if (parsed === undefined) throw new Error(`cannot read ${config}`);
  return { ...parsed.options, types: [], noEmit: true };
}

describe("every fixture workbook's generated query modules", () => {
  const root = join(repo, 'packages', 'assembler', 'app-check').replaceAll('\\', '/');
  const files = sources(root);
  const fixtureOf = (path: string): string => {
    const w = Number(/\/w(\d+)v?\//.exec(path)?.[1]);
    return `${artifact.workbooks[w]?.fixture ?? '?'} ${path.slice(root.length + 1)}`;
  };

  it('are many, from every fixture workbook with inputs', () => {
    expect([...files.keys()].filter((p) => p.includes('/queries/')).length).toBeGreaterThan(50);
    expect([...files.keys()].filter((p) => /\/queries\/fused-\d+\.ts$/u.test(p)).length).toBeGreaterThan(10);
    expect([...files.keys()].filter((p) => /\/queries\/request-\d+\.ts$/u.test(p)).length).toBeGreaterThan(10);
  });

  it("typecheck under the app's compiler options", () => {
    const options = appOptions();
    const base = ts.createCompilerHost(options);
    const own = (f: string): string | undefined => files.get(f.replaceAll('\\', '/'));
    const host: ts.CompilerHost = {
      ...base,
      fileExists: (f) => own(f) !== undefined || base.fileExists(f),
      directoryExists: (d) => {
        const dir = `${d.replaceAll('\\', '/')}/`;
        return [...files.keys()].some((p) => p.startsWith(dir)) || (base.directoryExists?.(d) ?? false);
      },
      readFile: (f) => own(f) ?? base.readFile(f),
      getSourceFile: (f, language, onError, create) => {
        const text = own(f);
        return text === undefined ? base.getSourceFile(f, language, onError, create) : ts.createSourceFile(f, text, language);
      },
    };
    const program = ts.createProgram([...files.keys()], options, host);
    const problems = ts.getPreEmitDiagnostics(program).map((d) => {
      const message = ts.flattenDiagnosticMessageText(d.messageText, '\n');
      if (d.file === undefined) return `TS${d.code}: ${message}`;
      const { line } = d.file.getLineAndCharacterOfPosition(d.start ?? 0);
      return `${fixtureOf(d.file.fileName)}:${line + 1}: TS${d.code}: ${message}`;
    });
    expect(problems).toEqual([]);
  }, 120_000);

  it("lint under the app's rules", async () => {
    // The template frontend's rules for TypeScript; its React plugins' rules read components and
    // hooks, which these modules do not hold.
    const eslint = new ESLint({
      cwd: root,
      overrideConfigFile: true,
      overrideConfig: defineConfig({ files: ['**/*.ts'], extends: [js.configs.recommended, ...tseslint.configs.recommended] }),
    });
    const problems: string[] = [];
    for (const [path, text] of files) {
      for (const result of await eslint.lintText(text, { filePath: path })) {
        for (const m of result.messages) problems.push(`${fixtureOf(path)}:${m.line}: ${m.ruleId ?? 'parse'}: ${m.message}`);
      }
    }
    expect(problems).toEqual([]);
  }, 120_000);
});
