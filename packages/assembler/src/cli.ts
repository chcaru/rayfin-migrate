#!/usr/bin/env node
// rfm-assembler: writes a Rayfin app from an assembly input, checks an app against one, checks the
// formatting of an app's generated files, runs an app's query modules in the planner's
// conformance states, or checks an app's formats against Tableau's summary data and the hovered
// values of its rendered view (gate G2). Prints a JSON summary on stdout; exits 1 on a
// difference, 2 on a usage or input error.

import { readFileSync } from 'node:fs';

import { assemble } from './assemble.js';
import { assembleDataApp } from './assembleDataApp.js';
import { checkConformance, parseConformance } from './conformance.js';
import { checkApp, checkFormat, writeApp } from './files.js';
import { checkFormats } from './formatcheck.js';
import { parseAppInput } from './input.js';
import { parseDataAppInput } from './dataInput.js';
import { defaultTemplate } from './template.js';

const USAGE = `usage:
  rfm-assembler <app-input.json> --out <dir> [--check]
  rfm-assembler forms <data-app-input.json> --out <dir> [--engine <engine.json>]
  rfm-assembler check-format <dir>
  rfm-assembler conformance <app-input.json> --app <dir> --cases <conformance.json>
  rfm-assembler formats <app-input.json> --app <dir> --capture <capture.json> [--evidence <evidence.json>]`;

async function main(args: readonly string[]): Promise<number> {
  if (args[0] === 'forms') {
    let inputPath: string | undefined;
    let out: string | undefined;
    let enginePath: string | undefined;
    for (let i = 1; i < args.length; i += 1) {
      const arg = args[i];
      const next = args[i + 1];
      if (arg === '--out' && out === undefined && next !== undefined && !next.startsWith('-')) {
        out = next;
        i += 1;
      } else if (arg === '--engine' && enginePath === undefined && next !== undefined && !next.startsWith('-')) {
        enginePath = next;
        i += 1;
      } else if (arg !== undefined && !arg.startsWith('-') && inputPath === undefined) {
        inputPath = arg;
      } else return usage();
    }
    if (inputPath === undefined || out === undefined) return usage();
    const input = parseDataAppInput(readFileSync(inputPath, 'utf8'));
    const app = await assembleDataApp(input, out, enginePath === undefined ? {} : { engine: readFileSync(enginePath, 'utf8') });
    print({ files: app.files.size, forms: input.forms?.length ?? 0 });
    return 0;
  }

  if (args[0] === 'check-format') {
    const [, root, ...rest] = args;
    if (root === undefined || rest.length > 0) return usage();
    const unformatted = await checkFormat(root);
    print({ unformatted });
    return unformatted.length === 0 ? 0 : 1;
  }

  if (args[0] === 'conformance') {
    let inputPath: string | undefined;
    let root: string | undefined;
    let casesPath: string | undefined;
    for (let i = 1; i < args.length; i += 1) {
      const arg = args[i];
      if (arg === '--app') root = args[(i += 1)];
      else if (arg === '--cases') casesPath = args[(i += 1)];
      else if (arg !== undefined && !arg.startsWith('-') && inputPath === undefined) inputPath = arg;
      else return usage();
    }
    if (inputPath === undefined || root === undefined || casesPath === undefined) return usage();
    const input = parseAppInput(readFileSync(inputPath, 'utf8'));
    const app = await assemble(input, defaultTemplate());
    const result = await checkConformance(root, input, parseConformance(readFileSync(casesPath, 'utf8')), app.files);
    print(result);
    return result.agree === result.states && result.modules.every((m) => m.failure === undefined) ? 0 : 1;
  }

  if (args[0] === 'formats') {
    let inputPath: string | undefined;
    let root: string | undefined;
    let capturePath: string | undefined;
    let evidencePath: string | undefined;
    for (let i = 1; i < args.length; i += 1) {
      const arg = args[i];
      if (arg === '--app') root = args[(i += 1)];
      else if (arg === '--capture') capturePath = args[(i += 1)];
      else if (arg === '--evidence') evidencePath = args[(i += 1)];
      else if (arg !== undefined && !arg.startsWith('-') && inputPath === undefined) inputPath = arg;
      else return usage();
    }
    if (inputPath === undefined || root === undefined || capturePath === undefined) return usage();
    const input = parseAppInput(readFileSync(inputPath, 'utf8'));
    const app = await assemble(input, defaultTemplate());
    const evidence = evidencePath === undefined ? undefined : readFileSync(evidencePath, 'utf8');
    const result = await checkFormats(root, input, readFileSync(capturePath, 'utf8'), app.files, evidence);
    print(result);
    const unread = result.worksheets.some((w) => w.failure !== undefined && w.query !== undefined);
    return result.agree === result.cells && result.markAgree === result.markValues && !unread ? 0 : 1;
  }

  let inputPath: string | undefined;
  let out: string | undefined;
  let check = false;
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === '--out') out = args[(i += 1)];
    else if (arg === '--check') check = true;
    else if (arg !== undefined && !arg.startsWith('-') && inputPath === undefined) inputPath = arg;
    else return usage();
  }
  if (inputPath === undefined || out === undefined) return usage();

  const input = parseAppInput(readFileSync(inputPath, 'utf8'));
  const app = await assemble(input, defaultTemplate());
  const summary = { files: app.files.size, layers: app.sourceMap.layers, sheets: app.sourceMap.sheets };
  if (check) {
    const result = checkApp(out, app.files);
    print({ ...summary, ...result });
    return result.missing.length + result.changed.length + result.extra.length === 0 ? 0 : 1;
  }
  writeApp(out, app.files);
  print(summary);
  return 0;
}

function usage(): number {
  process.stderr.write(`${USAGE}\n`);
  return 2;
}

/** Writes JSON; an integer beyond 2^53 (a `bigint` in a state) as its digits. */
function print(value: unknown): void {
  const json = JSON as unknown as { rawJSON(text: string): unknown };
  const replacer = (_key: string, v: unknown): unknown => (typeof v === 'bigint' ? json.rawJSON(v.toString()) : v);
  process.stdout.write(`${JSON.stringify(value, replacer, 2)}\n`);
}

main(process.argv.slice(2)).then(
  (code) => {
    process.exitCode = code;
  },
  (error: unknown) => {
    process.stderr.write(`rfm-assembler: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exitCode = 2;
  },
);
