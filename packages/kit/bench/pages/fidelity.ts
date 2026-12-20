// Fidelity page: renders every fidelity spec directly (vega-lite + vega with the interpreter) and
// through EmbeddableVegaVisual under several profiles, and diffs the scenegraphs.

import { fidelitySpecs } from '../specs.js';
import { FAITHFUL_CAPABILITIES, FAITHFUL_CONFIG, NEUTRAL_THEME } from '../faithful.js';
import { compareScenes, summarizeScene, type SceneDiff } from '../scene.js';
import { intendedSize, renderDirect } from './direct.js';
import { renderWrapper, type WrapperProfile } from './wrapper.js';

const PROFILES: Record<string, WrapperProfile> = {
  defaults: { theme: NEUTRAL_THEME },
  'capabilities-off': { theme: NEUTRAL_THEME, capabilities: FAITHFUL_CAPABILITIES },
  faithful: { theme: NEUTRAL_THEME, capabilities: FAITHFUL_CAPABILITIES, configVegaLite: FAITHFUL_CONFIG },
};

interface Result {
  id: string;
  profile: string;
  size: { width: number; height: number };
  error: string | null;
  events: string[];
  marks: number;
  /** Outer SVG size: direct, then wrapper. */
  svg: [string, string];
  diffs: SceneDiff[];
}

async function run(): Promise<Result[]> {
  const only = new URLSearchParams(location.search).get('profile');
  const results: Result[] = [];
  for (const { id, spec } of fidelitySpecs()) {
    const host = document.createElement('div');
    document.body.append(host);
    const view = await renderDirect(spec, host, 'interpreter');
    const expected = summarizeScene((view.scenegraph() as unknown as { root: unknown }).root);
    const size = intendedSize(view, host);
    const svgSize = (el: HTMLElement): string => {
      const svg = el.querySelector('svg');
      return svg ? `${svg.getAttribute('width')}x${svg.getAttribute('height')}` : 'none';
    };
    const directSvg = svgSize(host);
    // Composite views have no top-level width/height signal value (0). The wrapper always pushes the
    // container size into those signals; a 1px container is the closest it can get to 'unset'.
    const unsetTo1 = new URLSearchParams(location.search).get('composite') === '1';
    const wrapperSize = {
      width: unsetTo1 && view.width() <= 0 ? 1 : size.width,
      height: unsetTo1 && view.height() <= 0 ? 1 : size.height,
    };
    view.finalize();
    host.remove();
    for (const [name, profile] of Object.entries(PROFILES)) {
      if (only && only !== name) continue;
      const el = document.createElement('div');
      document.body.append(el);
      const r = await renderWrapper(spec, el, wrapperSize.width, wrapperSize.height, profile);
      const actual = r.view ? summarizeScene((r.view.scenegraph() as unknown as { root: unknown }).root) : [];
      results.push({
        id,
        profile: name,
        size,
        error: r.error,
        events: r.events.filter((e) => !e.startsWith('render/')),
        marks: expected.length,
        svg: [directSvg, svgSize(el)],
        diffs: r.view ? compareScenes(expected, actual) : [],
      });
      r.unmount();
      el.remove();
    }
  }
  return results;
}

window.__bench = run();
