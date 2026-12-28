import { describe, expect, it } from 'vitest';
import { f } from '../../bench/gallery-cases.js';
import { createChartView, type Row } from '../render.js';
import { DATASET, compileGrammar, type CompiledGrammar } from './compile.js';
import type { ChartDescription } from './types.js';

type J = Record<string, unknown>;
const compile = (desc: Omit<ChartDescription, 'id'>, rows: readonly Row[], size = { width: 400, height: 300 }): CompiledGrammar =>
  compileGrammar({ id: 'test', ...desc }, rows, size);
const tile = { mark: 'tile', size: f.units.continuous, label: f.fruit.discrete, tooltip: [f.fruit.discrete, f.units.continuous] } as const;

type Box = { x1: number; x2: number; y1: number; y2: number };
type Drawn = { tiles: Box[]; labels: { text: string; limit: number; bounds: Box; x: number; y: number }[] };
/** What a compiled tile chart draws: each rectangle and each label, with their bounds in the pane. */
async function drawnBy(c: CompiledGrammar): Promise<Drawn> {
  const { view } = await createChartView({ spec: c.spec, data: c.data });
  try {
    const out: Drawn = { tiles: [], labels: [] };
    const visit = (node: J): void => {
      for (const item of (node['items'] as J[] | undefined) ?? []) {
        const name = typeof node['name'] === 'string' ? node['name'] : '';
        if (node['marktype'] === 'group') for (const child of (item['items'] as J[] | undefined) ?? []) visit(child);
        else if (node['marktype'] === 'rect' && /^rfm_layer_0_0/.test(name)) {
          const [x, y, w, h] = ['x', 'y', 'width', 'height'].map((k) => Number(item[k])) as [number, number, number, number];
          out.tiles.push({ x1: x, x2: x + w, y1: y, y2: y + h });
        } else if (node['marktype'] === 'text' && /_label/.test(name)) {
          const b = item['bounds'] as Box;
          out.labels.push({ text: String(item['text']), limit: Number(item['limit']), x: Number(item['x']), y: Number(item['y']), bounds: { x1: b.x1, x2: b.x2, y1: b.y1, y2: b.y2 } });
        }
      }
    };
    visit((view.scenegraph() as unknown as { root: J }).root);
    return out;
  } finally {
    view.finalize();
  }
}
const within = (inner: Box, outer: Box): boolean => inner.x1 >= outer.x1 && inner.x2 <= outer.x2 && inner.y1 >= outer.y1 && inner.y2 <= outer.y2;

describe('tile mark, as drawn', () => {
  it('cuts across the longer side of the chart', () => {
    const edges = (size: { width: number; height: number }): unknown[] =>
      compile({ layers: [tile] }, [{ units: 5 }, { units: 3 }, { units: 2 }], size).data[DATASET].map((r) => ['x', 'x2', 'y', 'y2'].map((e) => (r as J)[`__rfm_tile_${e}_0`]));
    expect(edges({ width: 400, height: 300 })[0]).toEqual([0, 0.5, 0, 1]);
    expect(edges({ width: 300, height: 400 })[0]).toEqual([0, 1, 0, 0.5]);
  });

  it('draws no rectangle for a row without a tile', async () => {
    const drawn = await drawnBy(compile({ layers: [tile] }, [{ fruit: 'Apple', units: 4 }, { fruit: 'Pear', units: 0 }, { fruit: 'Plum', units: null }]));
    expect(drawn.tiles).toEqual([{ x1: 0, x2: 400, y1: 0, y2: 300 }]);
    expect(drawn.labels.map((l) => l.text)).toEqual(['Apple']);
  });

  it('writes each name inside its tile, cut to the room it has', async () => {
    const name = 'A name far longer than the widest tile of the chart, whatever the font it is measured in, and then as much again';
    const lines = 'Plum\n'.repeat(12);
    const drawn = await drawnBy(compile({ layers: [tile] }, [{ fruit: name, units: 5 }, { fruit: 'Pear', units: 3 }, { fruit: lines, units: 2 }]));
    expect(drawn.labels.map((l) => [l.text, l.limit])).toEqual([[name, 192], ['Pear', 192], [lines, 192]]);
    drawn.labels.forEach((label, i) => expect(within(label.bounds, drawn.tiles[i]!)).toBe(true));
  });

  it('leaves a tile lower than a letter unnamed, however wide it is', async () => {
    const labels = async (height: number): Promise<string[]> =>
      (await drawnBy(compile({ layers: [tile] }, [{ fruit: 'Apple', units: 1 }], { width: 400, height }))).labels.map((l) => l.text);
    expect(await labels(19)).toEqual(['Apple']);
    expect(await labels(18)).toEqual([]);
  });

  it('starts a name four pixels inside its tile', async () => {
    const { labels } = await drawnBy(compile({ layers: [tile] }, [{ fruit: 'Apple', units: 1 }]));
    expect(labels.map((l) => [l.bounds.x1, l.bounds.y1])).toEqual([[4, 4]]);
  });

  it('measures the room for a name against its font in pixels, not in points', async () => {
    const styled = { ...tile, labelStyle: { fontSize: 12 } };
    const labels = async (height: number): Promise<string[]> =>
      (await drawnBy(compile({ layers: [styled] }, [{ fruit: 'Apple', units: 1 }], { width: 400, height }))).labels.map((l) => l.text);
    expect(await labels(24)).toEqual(['Apple']);
    expect(await labels(23)).toEqual([]);
  });

  it('warns of a single row without a tile', () => {
    const c = compile({ layers: [tile] }, [{ fruit: 'Apple', units: 4 }, { fruit: 'Pear', units: 0 }]);
    expect(c.warnings).toEqual(['layer 0 (tile): 1 rows have no positive finite size and no tile']);
  });

  it('rings the focused tile', () => {
    expect(JSON.stringify(compile({ layers: [tile] }, [{ units: 1 }]).spec)).toContain('"strokeWidth":{"condition":{"test":"datum.__rfm_row === rfm_focus","value":2},"value":0}');
  });
});
