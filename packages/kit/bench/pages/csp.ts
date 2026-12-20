// CSP page: served with `script-src 'self'` (no 'unsafe-eval'). Renders the same chart through
// EmbeddableVegaVisual, plain VegaVisual, direct Vega with the interpreter and direct Vega with the
// default evaluator, and records CSP violations.

import { fidelitySpecs } from '../specs.js';
import { FAITHFUL_CAPABILITIES, FAITHFUL_CONFIG, NEUTRAL_THEME } from '../faithful.js';
import { renderDirect } from './direct.js';
import { renderWrapper } from './wrapper.js';
import { createElement } from 'react';
import { createRoot } from 'react-dom/client';
import type { TopLevelSpec } from 'vega-lite';
import { VegaChart, enableProbe } from '../../src/index.js';

const violations: string[] = [];
document.addEventListener('securitypolicyviolation', (e) => {
  violations.push(`${e.violatedDirective} blocked=${e.blockedURI} sample=${e.sample}`);
});

function evalAllowed(): boolean {
  try {
    // Deliberate: this probes whether the page's CSP allows string evaluation.
    // eslint-disable-next-line @typescript-eslint/no-implied-eval, @typescript-eslint/no-unsafe-call
    return new Function('return 1')() === 1;
  } catch {
    return false;
  }
}

async function run(): Promise<unknown> {
  const spec = fidelitySpecs().find((s) => s.id === 'line-multi')?.spec ?? {};
  const profile = { theme: NEUTRAL_THEME, capabilities: FAITHFUL_CAPABILITIES, configVegaLite: FAITHFUL_CONFIG };
  const out: Record<string, unknown> = { evalAllowed: evalAllowed() };
  for (const plain of [false, true]) {
    const el = document.createElement('div');
    document.body.append(el);
    const r = await renderWrapper(spec, el, 420, 220, profile, { plain, timeoutMs: 8000 });
    out[plain ? 'VegaVisual' : 'EmbeddableVegaVisual'] = {
      rendered: r.error === null,
      error: r.error,
      svgPaths: el.querySelectorAll('svg path').length,
      text: el.textContent.slice(0, 200),
      events: r.events,
    };
  }
  for (const mode of ['interpreter', 'eval'] as const) {
    const el = document.createElement('div');
    document.body.append(el);
    try {
      const view = await renderDirect(spec, el, mode);
      out[`direct-${mode}`] = { rendered: true, svgPaths: el.querySelectorAll('svg path').length };
      view.finalize();
    } catch (e) {
      out[`direct-${mode}`] = { rendered: false, error: String(e) };
    }
  }
  {
    // The kit's own chart, with the probe on.
    enableProbe();
    const el = document.createElement('div');
    document.body.append(el);
    createRoot(el).render(createElement(VegaChart, { id: 'csp-kit', spec: spec as unknown as TopLevelSpec }));
    const t0 = performance.now();
    let chart = globalThis.__rfmProbe?.snapshot().charts[0];
    while ((!chart || chart.status === 'pending') && performance.now() - t0 < 8000) {
      await new Promise((r) => setTimeout(r, 20));
      chart = globalThis.__rfmProbe?.snapshot().charts[0];
    }
    out['kit-VegaChart'] = {
      rendered: chart?.status === 'rendered',
      error: chart ? chart.error : 'timeout',
      svgPaths: el.querySelectorAll('svg path').length,
      probe: chart && {
        rect: chart.rect,
        layers: chart.layers.map((l) => `${l.markType}:${l.name ?? ''}x${l.items.length}`),
        scales: chart.scales.map((s) => `${s.name}:${s.type}[${s.domain.length}]`),
        axes: chart.axes.map((a) => `${a.scale}:${a.labels.length} labels`),
        legends: chart.legends.map((l) => l.labels.join('|')),
        texts: chart.texts.length,
        warnings: chart.warnings,
      },
    };
  }
  await new Promise((r) => setTimeout(r, 200));
  out['violations'] = violations;
  return out;
}

window.__bench = run();
