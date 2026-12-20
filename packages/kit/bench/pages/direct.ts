// Direct Vega rendering for the bench pages: vega-lite compile + vega View, no wrapper.

import * as vega from 'vega';
import * as vl from 'vega-lite';
import { expressionInterpreter } from 'vega-interpreter';

/** Expression evaluation mode for direct Vega. */
export type ExprMode = 'interpreter' | 'eval';

/** Renders a Vega-Lite spec straight through vega-lite + vega into `el`. */
export async function renderDirect(spec: Record<string, unknown>, el: HTMLElement, mode: ExprMode): Promise<vega.View> {
  const vg = vl.compile(structuredClone(spec) as unknown as vl.TopLevelSpec).spec;
  const runtime = mode === 'interpreter' ? vega.parse(vg, undefined, { ast: true }) : vega.parse(vg);
  const options: vega.ViewOptions = { renderer: 'svg', container: el };
  if (mode === 'interpreter') (options as Record<string, unknown>)['expr'] = expressionInterpreter;
  const view = new vega.View(runtime, options);
  await view.runAsync();
  return view;
}

/** Size the kit would give the container: the view's width/height signals, else the SVG size. */
export function intendedSize(view: vega.View, el: HTMLElement): { width: number; height: number } {
  const svg = el.querySelector('svg');
  const svgW = Number(svg?.getAttribute('width') ?? 0);
  const svgH = Number(svg?.getAttribute('height') ?? 0);
  const w = view.width();
  const h = view.height();
  return { width: w > 0 ? w : svgW, height: h > 0 ? h : svgH };
}

declare global {
  interface Window {
    __bench?: Promise<unknown>;
  }
}
