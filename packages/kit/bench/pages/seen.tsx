// Seen page: planted cases for the probe's `snapshot({ seen: true })` in a real browser (jsdom has no
// layout, no hit-testing and no SVG presentation attributes). Each case has its own zone:
//   control       nothing: every item seen
//   vega-clear    the labels drawn at opacity 0 by the spec (an SVG attribute): labels transparent
//   css-clear     the app's style sheet makes the bars' fill transparent: bars transparent
//   app-div       the app's own div, with a background, over the whole chart: every item covered
//   app-svg       the app's own SVG card drawn over the chart inside the zone (the finishing agent's
//                 card over a kit label): every item covered
//   half-div      the app's div over the left half: the left bars and labels covered, the right seen
//   kit-zone      a floating kit zone with a background over the chart: dashboard layout, all seen
//   clear-div     the app's div with no background and no text over the chart: paints nothing, all seen
//   styled-card   a text card with two styled runs: both seen
// Publishes on `window.__bench`: { cases: [{ name, items: [{ mark, hidden: [...] }] }], failures }.

import type { CSSProperties, ReactElement } from 'react';
import { createRoot } from 'react-dom/client';
import { flushSync } from 'react-dom';
import type { TopLevelSpec } from 'vega-lite';
import { Dashboard, ValueCard, VegaChart, Zone, enableProbe, snapshot, text, textStyle, type ProbeChart, type ProbeHidden, type ZoneRect } from '../../src/index.js';

const rows = [
  { fruit: 'kiwi', amount: 12 },
  { fruit: 'plum', amount: 30 },
  { fruit: 'fig', amount: 7 },
  { fruit: 'pear', amount: 21 },
];

const W = 320;
const H = 200;
const GAP = 20;

function spec(labelOpacity: number): TopLevelSpec {
  return {
    data: { name: 'table' },
    encoding: {
      x: { field: 'fruit', type: 'nominal', sort: null, axis: null },
      y: { field: 'amount', type: 'quantitative', axis: null, scale: { domain: [0, 34] } },
    },
    layer: [{ mark: 'bar' }, { mark: { type: 'text', dy: -8, fontSize: 14, opacity: labelOpacity }, encoding: { text: { field: 'amount' } } }],
  };
}

type Hidden = ProbeHidden | null;

interface Case {
  name: string;
  labelOpacity?: number;
  /** What each item must report, by mark type, in drawing order (left to right). */
  expect: { rect: Hidden[]; text: Hidden[] };
}

const all = (h: Hidden): Hidden[] => [h, h, h, h];
const cases: Case[] = [
  { name: 'control', expect: { rect: all(null), text: all(null) } },
  { name: 'vega-clear', labelOpacity: 0, expect: { rect: all(null), text: all('transparent') } },
  { name: 'css-clear', expect: { rect: all('transparent'), text: all(null) } },
  { name: 'app-div', expect: { rect: all('covered'), text: all('covered') } },
  { name: 'app-svg', expect: { rect: all('covered'), text: all('covered') } },
  { name: 'half-div', expect: { rect: ['covered', 'covered', null, null], text: ['covered', 'covered', null, null] } },
  { name: 'kit-zone', expect: { rect: all(null), text: all(null) } },
  { name: 'clear-div', expect: { rect: all(null), text: all(null) } },
  { name: 'styled-card', expect: { rect: [], text: [null, null] } },
];

const rect = (i: number): ZoneRect => [GAP + (i % 4) * (W + GAP), GAP + Math.floor(i / 4) * (H + GAP), W, H];
const over = (r: ZoneRect, fraction = 1): CSSProperties => ({ position: 'absolute', left: r[0], top: r[1], width: r[2] * fraction, height: r[3] });
const value = textStyle({ fontSize: 22, bold: true });
const caption = textStyle({ fontSize: 8, color: '#757575' });
const card = text`${value}42\n${caption}Crates packed`;

function Page(): ReactElement {
  return (
    <Dashboard id="seen" width={4 * (W + GAP) + GAP} height={Math.ceil(cases.length / 4) * (H + GAP) + GAP} background="#ffffff">
      <style>{'[data-rfm-zone="zone-css-clear"] .mark-rect path { fill: transparent; }'}</style>
      {cases.map((c, i) => (
        <Zone key={c.name} id={`zone-${c.name}`} rect={rect(i)} margin={2}>
          {c.name === 'styled-card' ? (
            <ValueCard id={c.name} data={[{}]} label={card} width={W - 4} height={H - 4} />
          ) : (
            <VegaChart id={c.name} spec={spec(c.labelOpacity ?? 1)} data={{ table: rows }} width={W - 4} height={H - 4} />
          )}
          {c.name === 'app-svg' && (
            <svg style={{ position: 'absolute', inset: 0 }} width={W - 4} height={H - 4}>
              <rect width={W - 4} height={H - 4} fill="#fafafa" />
              <text x={12} y={30}>
                the app&apos;s own card
              </text>
            </svg>
          )}
        </Zone>
      ))}
      <div style={{ ...over(rect(3)), background: '#f0f0f0' }} />
      <div style={{ ...over(rect(5), 0.5), background: '#f0f0f0' }} />
      <Zone id="zone-floating" rect={rect(6)} background="#e8e8e8">
        <span>a floating zone</span>
      </Zone>
      <div style={over(rect(7))} />
    </Dashboard>
  );
}

const sleep = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms));

/** Items of a mark type in drawing order (left to right: the bars are sorted by `fruit`). */
function hiddenOf(chart: ProbeChart | undefined, mark: string): Hidden[] {
  const items = (chart?.layers ?? []).filter((l) => l.markType === mark).flatMap((l) => l.items);
  return [...items].sort((a, b) => a.bounds.x - b.bounds.x).map((i) => i.hidden ?? null);
}

async function run(): Promise<unknown> {
  enableProbe();
  const host = document.createElement('div');
  document.body.append(host);
  flushSync(() => createRoot(host).render(<Page />));
  const deadline = performance.now() + 30000;
  while (snapshot().charts.length < cases.length || snapshot().charts.some((c) => c.status === 'pending')) {
    if (performance.now() > deadline) throw new Error('charts did not settle');
    await sleep(50);
  }
  await sleep(200);
  const started = performance.now();
  const s = snapshot({ seen: true });
  const ms = performance.now() - started;
  const failures: string[] = [];
  if (s.seen !== true) failures.push('the snapshot read with seen does not say so');
  // Pointer events are forced on only while the read lasts.
  if ([...document.querySelectorAll('style')].some((e) => e.textContent.includes('pointer-events'))) failures.push('the seen read left its style on the page');
  const out = cases.map((c) => {
    const chart = s.charts.find((x) => x.id === c.name);
    const got = { rect: hiddenOf(chart, 'rect'), text: hiddenOf(chart, 'text') };
    for (const mark of ['rect', 'text'] as const) {
      if (JSON.stringify(got[mark]) !== JSON.stringify(c.expect[mark])) {
        failures.push(`${c.name}: ${mark} items ${JSON.stringify(got[mark])}, expected ${JSON.stringify(c.expect[mark])}`);
      }
    }
    return { name: c.name, ...got };
  });
  const plain = snapshot();
  if ('seen' in plain || plain.charts.some((c) => c.layers.some((l) => l.items.some((i) => 'hidden' in i)))) failures.push('a plain snapshot carries seen or hidden');
  return { cases: out, ms: Math.round(ms), items: s.charts.reduce((n, c) => n + c.layers.reduce((m, l) => m + l.items.length, 0), 0), failures };
}

window.__bench = run().catch((e: unknown) => ({ failures: [`seen crashed: ${e instanceof Error ? (e.stack ?? e.message) : String(e)}`] }));
