// Node headless timings and an SVG-level fidelity check: the 35 speed charts through
// renderVisualToSvg (fabric-visuals/headless, faithful profile) versus vega-lite + vega View.toSVG()
// with the interpreter and with the default evaluator. Prints JSON to stdout.

import * as vega from 'vega';
import * as vl from 'vega-lite';
import { expressionInterpreter } from 'vega-interpreter';
import { renderVisualToSvg } from '@microsoft/fabric-visuals/headless';
import { fidelitySpecs, speedSpecs } from './specs.js';
import { FAITHFUL_CAPABILITIES, FAITHFUL_CONFIG } from './faithful.js';

type Mode = 'interpreter' | 'eval';

async function directSvg(spec: Record<string, unknown>, mode: Mode): Promise<string> {
  const vg = vl.compile(structuredClone(spec) as unknown as vl.TopLevelSpec).spec;
  const runtime = mode === 'interpreter' ? vega.parse(vg, undefined, { ast: true }) : vega.parse(vg);
  const options: vega.ViewOptions = { renderer: 'none' };
  if (mode === 'interpreter') (options as Record<string, unknown>)['expr'] = expressionInterpreter;
  const view = new vega.View(runtime, options);
  try {
    return await view.toSVG();
  } finally {
    view.finalize();
  }
}

async function wrapperSvg(spec: Record<string, unknown>): Promise<string> {
  const r = await renderVisualToSvg(structuredClone(spec) as never, {
    configVegaLite: FAITHFUL_CONFIG,
    capabilities: FAITHFUL_CAPABILITIES,
  });
  return r.svg;
}

function median(xs: number[]): number {
  const s = [...xs].sort((a, b) => a - b);
  const m = s.length >> 1;
  return s.length % 2 ? (s[m] ?? 0) : ((s[m - 1] ?? 0) + (s[m] ?? 0)) / 2;
}

async function time(fn: () => Promise<unknown>, runs: number): Promise<{ median: number; worst: number; samples: number[] }> {
  await fn();
  const samples: number[] = [];
  for (let i = 0; i < runs; i++) {
    const t0 = performance.now();
    await fn();
    samples.push(Math.round(performance.now() - t0));
  }
  return { median: Math.round(median(samples)), worst: Math.max(...samples), samples };
}

const runs = Number(process.argv[2] ?? 10);
const specs = speedSpecs();
const all = (f: (s: Record<string, unknown>) => Promise<string>) => async () => {
  for (const s of specs) await f(s.spec);
};

const svgCompare: Record<string, string> = {};
for (const { id, spec } of fidelitySpecs()) {
  try {
    const [a, b] = await Promise.all([directSvg(spec, 'interpreter'), wrapperSvg(spec)]);
    // Vega numbers clip paths with a process-wide counter, so ids depend on render order.
    const norm = (svg: string): string => svg.replace(/clip\d+/g, 'clip');
    svgCompare[id] = norm(a) === norm(b) ? 'identical' : `differs (direct ${a.length} chars, wrapper ${b.length} chars)`;
  } catch (e) {
    svgCompare[id] = `error: ${String(e)}`;
  }
}

const result = {
  runs,
  charts: specs.length,
  'renderVisualToSvg (faithful; always the default evaluator)': await time(all(wrapperSvg), runs),
  'vega toSVG (interpreter)': await time(all((s) => directSvg(s, 'interpreter')), runs),
  'vega toSVG (eval)': await time(all((s) => directSvg(s, 'eval')), runs),
  svgCompare,
};
process.stdout.write(JSON.stringify(result));
