// Speed page for the wrapper: 35 charts through EmbeddableVegaVisual with the faithful profile, all
// mounted at once in one React root, as a generated report page would.

import { createElement, useRef, type ReactElement } from 'react';
import { createRoot } from 'react-dom/client';
import { EmbeddableVegaVisual } from '@microsoft/fabric-visuals/embeddable';
import { speedSpecs } from '../specs.js';
import { FAITHFUL_CAPABILITIES, FAITHFUL_CONFIG, NEUTRAL_THEME } from '../faithful.js';

const specs = speedSpecs();
const done = new Set<string>();
const errors: string[] = [];
let resolveAll: (v: unknown) => void = () => undefined;
window.__bench = new Promise((r) => (resolveAll = r));

function settle(id: string, error?: string): void {
  if (done.has(id)) return;
  done.add(id);
  if (error) errors.push(`${id}: ${error}`);
  if (done.size === specs.length) {
    requestAnimationFrame(() => resolveAll({ ms: performance.now(), charts: done.size, errors, marks: document.querySelectorAll('svg path').length }));
  }
}

function Chart({ id, spec }: { id: string; spec: Record<string, unknown> }): ReactElement {
  const ref = useRef(null);
  const width = spec['width'] as number;
  const height = spec['height'] as number;
  return createElement(
    'div',
    { style: { width, height } },
    createElement(EmbeddableVegaVisual as never, {
      ref,
      spec,
      data: null,
      theme: NEUTRAL_THEME,
      capabilities: FAITHFUL_CAPABILITIES,
      configVegaLite: FAITHFUL_CONFIG,
      chromeless: true,
      style: { height },
      onEvent: (e: CustomEvent<{ type: string; message: string }>) => {
        if (e.detail.type === 'render') settle(id);
        else if (e.detail.type === 'error') settle(id, e.detail.message);
      },
    }),
  );
}

const el = document.createElement('div');
el.style.display = 'flex';
el.style.flexWrap = 'wrap';
el.style.gap = '8px';
document.body.append(el);
createRoot(el).render(createElement('div', { style: { display: 'contents' } }, ...specs.map((s) => createElement(Chart, { key: s.id, id: s.id, spec: s.spec }))));
