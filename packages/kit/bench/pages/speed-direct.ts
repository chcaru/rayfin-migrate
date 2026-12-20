// Speed page for direct Vega: the same 35 charts through vega-lite + vega under React, with the
// expression interpreter (`?expr=interpreter`, CSP-safe) or the default evaluator (`?expr=eval`).

import { createElement, useEffect, useRef, type ReactElement } from 'react';
import { createRoot } from 'react-dom/client';
import { speedSpecs } from '../specs.js';
import { renderDirect, type ExprMode } from './direct.js';

const mode: ExprMode = new URLSearchParams(location.search).get('expr') === 'eval' ? 'eval' : 'interpreter';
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
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    let view: { finalize: () => void } | null = null;
    renderDirect(spec, el, mode).then(
      (v) => {
        view = v;
        settle(id);
      },
      (e: unknown) => settle(id, String(e)),
    );
    return () => view?.finalize();
  }, [id, spec]);
  return createElement('div', { ref, style: { width: spec['width'] as number, height: spec['height'] as number } });
}

const el = document.createElement('div');
el.style.display = 'flex';
el.style.flexWrap = 'wrap';
el.style.gap = '8px';
document.body.append(el);
createRoot(el).render(createElement('div', { style: { display: 'contents' } }, ...specs.map((s) => createElement(Chart, { key: s.id, id: s.id, spec: s.spec }))));
