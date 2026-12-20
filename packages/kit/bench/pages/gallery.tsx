// Gallery page: renders every case of gallery-cases.tsx in a dashboard zone, with the probe on,
// under the page's `script-src 'self'` policy. Exercises mark selection by pointer and keyboard on
// one chart and legend selection on one legend. Checks first that string evaluation is blocked (that
// check is itself reported by the browser as a violation, recorded apart as `policyCheck`). Publishes
// on `window.__bench`:
//   { violations, evalAllowed, policyCheck, charts: [{ name, id, status, error, warnings, expectedWarnings, ok }],
//     components: [{ kind, id, zone }], selection: {...}, failures: string[] }
// `failures` is empty when everything rendered with no violation, error or unexpected warning.

import { cloneElement, type ReactElement } from 'react';
import { createRoot } from 'react-dom/client';
import { flushSync } from 'react-dom';
import { Dashboard, Zone, enableProbe, snapshot, type Selection, type ZoneRect } from '../../src/index.js';
import { DEFAULT_CASE_SIZE, chartCases, componentCases, type GalleryCase } from '../gallery-cases.js';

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

const GAP = 16;
const PAGE_WIDTH = 4 * (420 + GAP) + GAP;
const COMPONENT_SIZE = [300, 160] as const;

/** Places cases left to right, wrapping at the page width; returns the rects and the total height. */
function flow(cases: readonly GalleryCase[], top: number, fallback: readonly [number, number]): { rects: ZoneRect[]; bottom: number } {
  const rects: ZoneRect[] = [];
  let x = GAP;
  let y = top;
  let rowHeight = 0;
  for (const c of cases) {
    const [w, h] = c.size ?? fallback;
    if (x + w + GAP > PAGE_WIDTH && x > GAP) {
      x = GAP;
      y += rowHeight + GAP;
      rowHeight = 0;
    }
    rects.push([x, y, w, h]);
    x += w + GAP;
    rowHeight = Math.max(rowHeight, h);
  }
  return { rects, bottom: y + rowHeight + GAP };
}

const selections: Record<string, Selection[]> = { mark: [], keyboard: [], legend: [] };

function withSelect(c: GalleryCase, key: string): ReactElement {
  return cloneElement(c.element as ReactElement<{ onSelect?: (s: Selection) => void }>, { onSelect: (s: Selection) => selections[key]?.push(s) });
}

function Gallery(): ReactElement {
  const charts = flow(chartCases, GAP, DEFAULT_CASE_SIZE);
  const components = flow(componentCases, charts.bottom, COMPONENT_SIZE);
  return (
    <Dashboard id="gallery" width={PAGE_WIDTH} height={components.bottom} background="#ffffff">
      {chartCases.map((c, i) => (
        <Zone key={c.name} id={`zone-${c.name}`} rect={charts.rects[i] ?? [0, 0, 0, 0]} border={{ width: 1, color: '#e0e0e0' }} padding={4}>
          {c.name === 'bar-horizontal' ? withSelect(c, 'mark') : c.name === 'bar-stacked' ? withSelect(c, 'keyboard') : c.element}
        </Zone>
      ))}
      {componentCases.map((c, i) => (
        <Zone key={c.name} id={`zone-${c.name}`} rect={components.rects[i] ?? [0, 0, 0, 0]} border={{ width: 1, color: '#e0e0e0' }} padding={8}>
          {c.name === 'color-legend' ? withSelect(c, 'legend') : c.element}
        </Zone>
      ))}
    </Dashboard>
  );
}

const sleep = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms));

async function settled(): Promise<void> {
  const deadline = performance.now() + 60000;
  for (;;) {
    const s = snapshot();
    if (s.charts.length === chartCases.length && s.charts.every((c) => c.status !== 'pending')) return;
    if (performance.now() > deadline) throw new Error('charts did not settle');
    await sleep(50);
  }
}

async function exerciseSelection(): Promise<Record<string, unknown>> {
  const out: Record<string, unknown> = {};
  const bar = document.querySelector('[data-rfm-chart="bar-horizontal"] .mark-rect path');
  bar?.dispatchEvent(new MouseEvent('click', { bubbles: true, clientX: 1, clientY: 1 }));
  await sleep(100);
  out['mark'] = selections['mark'];
  const host = document.querySelector<HTMLElement>('[data-rfm-chart="bar-stacked"]');
  host?.focus();
  for (const key of ['ArrowRight', 'ArrowRight', 'Enter']) {
    host?.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true }));
    await sleep(30);
  }
  await sleep(100);
  out['keyboard'] = selections['keyboard'];
  out['keyboardAnnouncement'] = host?.querySelector('[aria-live]')?.textContent ?? null;
  const entry = document.querySelector<HTMLElement>('[data-rfm-legend="legend-fruit"] [role="option"], [data-rfm-legend="legend-fruit"] button');
  entry?.click();
  await sleep(100);
  out['legend'] = selections['legend'];
  return out;
}

async function run(): Promise<unknown> {
  // The policy check itself is blocked and reported as a violation; take it out before rendering.
  const allowed = evalAllowed();
  await sleep(50);
  const policyCheck = violations.splice(0);
  enableProbe();
  const host = document.createElement('div');
  document.body.append(host);
  flushSync(() => createRoot(host).render(<Gallery />));
  await settled();
  await sleep(200);
  const s = snapshot();
  const failures: string[] = [];
  const charts = chartCases.map((c) => {
    const id = (c.element.props as { id: string }).id;
    const chart = s.charts.find((x) => x.id === id);
    const expected = c.expectedWarnings ?? [];
    const warnings = chart?.warnings ?? [];
    const ok = chart?.status === 'rendered' && JSON.stringify(warnings) === JSON.stringify(expected) && (chart.layers.some((l) => l.items.length > 0) || chart.texts.length > 0);
    if (!ok) failures.push(`${c.name}: status=${chart?.status ?? 'missing'} error=${chart?.error ?? ''} warnings=${JSON.stringify(warnings)}`);
    // The drawing must fill its zone without spilling out of it.
    const svg = document.querySelector(`[data-rfm-chart="${id}"] svg`)?.getBoundingClientRect();
    const zone = document.querySelector(`[data-rfm-zone="zone-${c.name}"]`)?.getBoundingClientRect();
    const fit = svg && zone ? { width: Math.round(svg.width), height: Math.round(svg.height), zoneWidth: Math.round(zone.width), zoneHeight: Math.round(zone.height) } : null;
    if (svg && zone && (svg.left < zone.left - 1 || svg.top < zone.top - 1 || svg.right > zone.right + 1 || svg.bottom > zone.bottom + 1)) {
      failures.push(`${c.name}: drawing ${fit?.width}x${fit?.height} overflows its ${fit?.zoneWidth}x${fit?.zoneHeight} zone`);
    }
    return { name: c.name, id, status: chart?.status ?? 'missing', error: chart?.error ?? null, warnings, expectedWarnings: expected, ok, fit, grammarLayers: chart?.grammar?.layers.length ?? 0 };
  });
  // Nothing in the gallery is hidden: the seen read must not report any of its items transparent or covered.
  for (const chart of snapshot({ seen: true }).charts) {
    for (const layer of chart.layers) {
      const hidden = layer.items.filter((i) => i.hidden != null);
      if (hidden.length) failures.push(`${chart.id}: ${hidden.length} of ${layer.items.length} ${layer.markType} item(s) reported hidden (${[...new Set(hidden.map((i) => i.hidden))].join(', ')})`);
    }
  }
  const components = s.components.map((c) => ({ kind: c.kind, id: c.id, zone: c.zone }));
  if (components.length !== componentCases.length) failures.push(`components: ${components.length} registered, ${componentCases.length} expected`);
  const selection = await exerciseSelection();
  if (!Array.isArray(selection['mark']) || selection['mark'].length !== 1) failures.push('mark click did not report a selection');
  if (!Array.isArray(selection['keyboard']) || selection['keyboard'].length !== 1) failures.push('keyboard did not report a selection');
  if (!Array.isArray(selection['legend']) || selection['legend'].length !== 1) failures.push('legend click did not report a selection');
  if (allowed) failures.push('string evaluation is allowed: the page is not under the strict policy');
  await sleep(50);
  if (violations.length) failures.push(`${violations.length} content-security violation(s)`);
  return { violations, evalAllowed: allowed, policyCheck, charts, components, selection, failures };
}

window.__bench = run().catch((e: unknown) => ({ failures: [`gallery crashed: ${e instanceof Error ? (e.stack ?? e.message) : String(e)}`], violations }));
