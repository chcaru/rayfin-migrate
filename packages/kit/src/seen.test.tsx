import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import type { TopLevelSpec } from 'vega-lite';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { VegaChart } from './VegaChart.js';
import { disableProbe, enableProbe, type ProbeChart, type ProbeSnapshot } from './probe.js';
import { openSeer } from './seen.js';

declare global {
  var IS_REACT_ACT_ENVIRONMENT: boolean | undefined;
}
globalThis.IS_REACT_ACT_ENVIRONMENT = true;

const rows = [
  { fruit: 'kiwi', amount: 12 },
  { fruit: 'plum', amount: 30 },
  { fruit: 'fig', amount: 7 },
];

const barSpec: TopLevelSpec = {
  data: { name: 'table' },
  mark: 'bar',
  encoding: {
    x: { field: 'fruit', type: 'nominal', sort: null },
    y: { field: 'amount', type: 'quantitative', scale: { domain: [0, 40] } },
  },
};

let host: HTMLDivElement;
let root: Root;
let sheet: HTMLStyleElement;

beforeEach(() => {
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  sheet = document.createElement('style');
  document.head.append(sheet);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  sheet.remove();
  disableProbe();
  vi.restoreAllMocks();
  Reflect.deleteProperty(document, 'elementsFromPoint');
});

async function renderBars(): Promise<void> {
  enableProbe();
  await act(async () => {
    root.render(<VegaChart id="fruit" spec={barSpec} data={{ table: rows }} width={240} height={160} />);
    await Promise.resolve();
  });
  await vi.waitFor(() => expect(globalThis.__rfmProbe?.snapshot().charts[0]?.status).toBe('rendered'));
}

function read(seen: boolean): ProbeSnapshot {
  const probe = globalThis.__rfmProbe;
  if (!probe) throw new Error('probe not enabled');
  return probe.snapshot({ seen });
}

function bars(chart: ProbeChart | undefined): (string | null | undefined)[] {
  return chart?.layers[0]?.items.map((i) => i.hidden) ?? [];
}

function barNodes(): Element[] {
  return [...host.querySelectorAll('.mark-rect path')];
}

describe('snapshot({ seen })', () => {
  it('leaves a plain snapshot as it was and states every item in a seen one', async () => {
    await renderBars();
    const plain = read(false);
    expect(plain).not.toHaveProperty('seen');
    expect(plain.charts[0]?.layers[0]?.items[0]).not.toHaveProperty('hidden');

    const seen = read(true);
    expect(seen.seen).toBe(true);
    expect(bars(seen.charts[0])).toEqual([null, null, null]);
  });

  it('reports an item a style sheet makes transparent, and an item under a hidden ancestor', async () => {
    await renderBars();
    expect(barNodes()).toHaveLength(3);
    sheet.textContent = '.mark-rect path:nth-child(2) { opacity: 0; }';
    expect(bars(read(true).charts[0])).toEqual([null, 'transparent', null]);

    sheet.textContent = '.mark-rect { visibility: hidden; }';
    expect(bars(read(true).charts[0])).toEqual(['transparent', 'transparent', 'transparent']);
    // A plain snapshot still counts them: the guard is read only when asked for.
    expect(read(false).charts[0]?.layers[0]?.items).toHaveLength(3);
  });

  it('reports an item wholly under an element that is not the kit, but not under the kit itself', async () => {
    await renderBars();
    const [first, second, third] = barNodes();
    if (!first || !second || !third) throw new Error('bars not drawn');
    for (const [i, node] of [first, second, third].entries()) {
      vi.spyOn(node, 'getBoundingClientRect').mockReturnValue(new DOMRect(10 + 50 * i, 10, 40, 40));
    }
    // The app's own card over the first bar; a kit zone over the second; nothing over the third.
    const card = document.createElement('div');
    card.style.backgroundColor = 'rgb(255, 255, 255)';
    const zone = document.createElement('div');
    zone.setAttribute('data-rfm-zone', 'z');
    zone.style.backgroundColor = 'rgb(255, 255, 255)';
    // An app element that paints nothing (no background, no text) covers nothing.
    const frame = document.createElement('div');
    document.body.append(card, zone, frame);
    const stacks = new Map<Element, Element[]>([
      [first, [card, first]],
      [second, [zone, second]],
      [third, [frame, third]],
    ]);
    const hit = vi.fn((x: number) => {
      const node = [first, second, third][Math.floor((x - 10) / 50)];
      return [...(node ? (stacks.get(node) ?? []) : []), host, document.body];
    });
    Object.defineProperty(document, 'elementsFromPoint', { value: hit, configurable: true });

    expect(bars(read(true).charts[0])).toEqual(['covered', null, null]);
    // Hit-testing sees through `pointer-events: none` while the read lasts, and only then.
    expect(document.head.textContent).not.toContain('pointer-events');
    for (const el of [card, zone, frame]) el.remove();
  });

  it('says nothing of covering where the item itself is never hit', async () => {
    await renderBars();
    const [first] = barNodes();
    if (!first) throw new Error('bars not drawn');
    vi.spyOn(first, 'getBoundingClientRect').mockReturnValue(new DOMRect(10, 10, 40, 40));
    const card = document.createElement('div');
    card.style.backgroundColor = 'rgb(0, 0, 0)';
    document.body.append(card);
    // Clipped away: the card is hit, the bar is not.
    Object.defineProperty(document, 'elementsFromPoint', { value: () => [card, document.body], configurable: true });
    expect(bars(read(true).charts[0])[0]).toBeNull();
    card.remove();
  });
});

describe('openSeer', () => {
  function svg(tag: string, parent?: Element): SVGElement {
    const el = document.createElementNS('http://www.w3.org/2000/svg', tag);
    (parent ?? document.body).append(el);
    return el;
  }

  /** Computed paint, as a browser reports it (jsdom reads no SVG presentation attributes). */
  function paint(styles: Map<Element, Partial<CSSStyleDeclaration>>): void {
    const real = window.getComputedStyle.bind(window);
    vi.spyOn(window, 'getComputedStyle').mockImplementation((el: Element) => {
      const base = real(el);
      const extra = styles.get(el);
      if (!extra) return base;
      const merged: Partial<CSSStyleDeclaration> = { display: base.display, opacity: base.opacity, visibility: base.visibility, ...extra };
      return merged as CSSStyleDeclaration;
    });
  }

  it('reads fill and stroke: none, alpha 0, opacity 0 and a stroke of width 0 paint nothing', () => {
    const shapes = {
      filled: svg('path'),
      noFill: svg('path'),
      clearFill: svg('path'),
      fadedFill: svg('path'),
      stroked: svg('path'),
      thinStroke: svg('path'),
      label: svg('text'),
      zeroFont: svg('text'),
      runs: svg('text'),
    };
    const run = svg('tspan', shapes.runs);
    paint(
      new Map<Element, Partial<CSSStyleDeclaration>>([
        [shapes.filled, { fill: 'rgb(78, 121, 167)', stroke: 'none' }],
        [shapes.noFill, { fill: 'none', stroke: 'none' }],
        [shapes.clearFill, { fill: 'rgba(0, 0, 0, 0)', stroke: 'none' }],
        [shapes.fadedFill, { fill: 'rgb(0, 0, 0)', fillOpacity: '0', stroke: 'none' }],
        [shapes.stroked, { fill: 'none', stroke: 'rgb(0, 0, 0)', strokeWidth: '1px' }],
        [shapes.thinStroke, { fill: 'none', stroke: 'rgb(0, 0, 0)', strokeWidth: '0px' }],
        [shapes.label, { fill: 'rgb(0, 0, 0)', stroke: 'none', fontSize: '11px' }],
        [shapes.zeroFont, { fill: 'rgb(0, 0, 0)', stroke: 'none', fontSize: '0px' }],
        [shapes.runs, { fill: 'rgba(0, 0, 0, 0)', stroke: 'none', fontSize: '11px' }],
        [run, { fill: 'rgb(0, 0, 0)', stroke: 'none', fontSize: '11px' }],
      ]),
    );
    const seer = openSeer([]);
    const said = Object.fromEntries(Object.entries(shapes).map(([k, el]) => [k, seer.hidden(el)]));
    seer.dispose();
    expect(said).toEqual({
      filled: null,
      noFill: 'transparent',
      clearFill: 'transparent',
      fadedFill: 'transparent',
      stroked: null,
      thinStroke: 'transparent',
      label: null,
      zeroFont: 'transparent',
      // A text whose own fill is clear but whose run paints is seen.
      runs: null,
    });
    for (const el of Object.values(shapes)) el.remove();
  });

  it('tests a clipped item where its pane shows it', () => {
    const root = svg('svg');
    const pane = svg('clipPath', root);
    pane.id = 'pane';
    const frame = svg('rect', pane);
    frame.setAttribute('width', '50');
    frame.setAttribute('height', '30');
    const outline = svg('clipPath', root);
    outline.id = 'outline';
    const shape = svg('path', outline);
    shape.setAttribute('width', '100');
    shape.setAttribute('height', '100');
    const item = (clip: string | null, x: number, y: number, width: number, height: number): Element => {
      const mark = svg('g', root);
      if (clip !== null) mark.setAttribute('clip-path', `url(#${clip})`);
      // The pane stands at (200, 50) on the page, drawn at twice its size: 100 by 60.
      Object.assign(mark, { getScreenCTM: () => ({ a: 2, d: 2, e: 200, f: 50 }) });
      const node = svg('path', mark);
      vi.spyOn(node, 'getBoundingClientRect').mockReturnValue(new DOMRect(x, y, width, height));
      return node;
    };
    const items = {
      cutLeft: item('pane', -400, 60, 610, 20),
      cutTop: item('pane', 210, -400, 20, 460),
      cutRight: item('pane', 290, 60, 610, 20),
      cutBottom: item('pane', 210, 100, 20, 460),
      outside: item('pane', 0, 60, 150, 20),
      unclipped: item(null, -400, 60, 610, 20),
      byOutline: item('outline', -400, 60, 610, 20),
    };
    const card = document.createElement('div');
    card.style.backgroundColor = 'rgb(255, 255, 255)';
    document.body.append(card);
    paint(new Map(Object.values(items).map((el) => [el, { fill: 'rgb(0, 0, 0)', stroke: 'none' }])));
    const said = Object.fromEntries(
      Object.entries(items).map(([name, node]) => {
        // The card lies over the pane, and an item is hit in the pane only.
        const hit = (x: number, y: number): Element[] => (x >= 200 && x < 300 && y >= 50 && y < 110 ? [card, node] : [document.body]);
        Object.defineProperty(document, 'elementsFromPoint', { value: hit, configurable: true });
        const seer = openSeer([]);
        const hidden = seer.hidden(node);
        seer.dispose();
        return [name, hidden];
      }),
    );
    expect(said).toEqual({ cutLeft: 'covered', cutTop: 'covered', cutRight: 'covered', cutBottom: 'covered', outside: null, unclipped: null, byOutline: null });
    root.remove();
    card.remove();
  });

  it('states nothing of what is not an element on the page', () => {
    const seer = openSeer([]);
    expect(seer.hidden(undefined)).toBeNull();
    expect(seer.hidden(document.createElementNS('http://www.w3.org/2000/svg', 'path'))).toBeNull();
    seer.dispose();
  });
});
