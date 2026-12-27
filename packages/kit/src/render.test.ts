import { compile, type TopLevelSpec } from 'vega-lite';
import type { Signal } from 'vega';
import { describe, expect, it, vi } from 'vitest';
import { dualAxis, field } from './fields.js';
import { compileGrammar } from './grammar/compile.js';
import { CollectingLogger, compileChart, createChartView } from './render.js';

vi.mock('vega-lite', { spy: true });

const group = field('group', 'string');
const member = field('member', 'string');
const first = field('first', 'number');
const second = field('second', 'number');
const third = field('third', 'number');
const fourth = field('fourth', 'number');
const ragged = [
  { group: 'A', member: 'Red', first: 4, second: 8, third: 2, fourth: 3 },
  { group: 'B', member: 'Blue', first: 6, second: 3, third: 5, fourth: 1 },
];
const full = [...ragged, { ...ragged[0]!, member: 'Blue' }, { ...ragged[1]!, member: 'Red' }];

function chart(shape: 'vertical' | 'horizontal' | 'row facet', grid = true, rows = ragged, axes: 1 | 2 | 4 = 2) {
  const dual = axes === 1 ? first.continuous : dualAxis(first.continuous, second.continuous);
  const shelf = axes === 4 ? [dual, dualAxis(third.continuous, fourth.continuous)] : [dual];
  const measures = [first, second, third, fourth].slice(0, axes);
  return compileGrammar(
    {
      id: 'size-alias',
      columns: shape === 'vertical' ? [group.discrete, member.discrete] : shape === 'horizontal' ? shelf : [],
      rows: shape === 'vertical' ? shelf : shape === 'horizontal' ? [group.discrete, member.discrete] : [group.discrete, dual],
      layers: measures.map((measure, i) => ({ mark: i % 2 === 0 ? 'bar' as const : 'circle' as const, measure })),
      axes: measures.map((field) => ({ field, visible: !grid, grid, tickCount: 4 })),
    },
    rows,
    { width: 360, height: 260 },
  );
}

type Extent = Partial<Record<'x' | 'y' | 'x2' | 'y2' | 'width' | 'height', number>>;
type Scene = { role?: string; name?: string; items?: Scene[] } & Extent;

function drawn(scene: Scene, match: (node: Scene) => boolean): number {
  return (match(scene) ? scene.items?.length ?? 0 : 0) + (scene.items ?? []).reduce((sum, child) => sum + drawn(child, match), 0);
}

/** For each axis grid of a scene, whether every line of it crosses its whole cell. */
function gridsCrossTheirCell(scene: Scene, across: 'width' | 'height', cell?: Scene): boolean[] {
  if (scene.role === 'axis-grid') {
    const [from, to] = across === 'width' ? (['x', 'x2'] as const) : (['y', 'y2'] as const);
    const lines = scene.items ?? [];
    return [lines.length > 0 && lines.every((line) => Math.abs((line[to] ?? 0) - (line[from] ?? 0)) === cell?.[across])];
  }
  const cells = scene.name?.endsWith('cell') ?? false;
  return (scene.items ?? []).flatMap((child) => gridsCrossTheirCell(child, across, cells ? child : cell));
}

type Scope = { signals?: Signal[]; marks?: Scope[] };

function repeatedWidth(scope: Scope): Signal[] | undefined {
  const widths = scope.signals?.filter((signal) => signal.name === 'width');
  if (widths?.length === 2) return widths;
  for (const child of scope.marks ?? []) {
    const pair = repeatedWidth(child);
    if (pair) return pair;
  }
  return undefined;
}

describe('scoped size aliases', () => {
  it.each([
    { shape: 'vertical', grid: true },
    { shape: 'vertical', grid: false },
    { shape: 'horizontal', grid: true },
    { shape: 'row facet', grid: true },
  ] as const)('draws both cards in each cell ($shape; grid $grid)', async ({ shape, grid }) => {
    const c = chart(shape, grid);
    const { view, log } = await createChartView({ spec: c.spec, data: c.data });
    try {
      const { root } = view.scenegraph() as unknown as { root: Scene };
      expect(log.errors).toEqual([]);
      expect(drawn(root, (n) => n.name === 'rfm_layer_0_0_marks')).toBe(2);
      expect(drawn(root, (n) => n.name === 'rfm_layer_1_0_marks' || n.name === 'rfm_layer_1_1_marks')).toBe(2);
      const across = shape === 'horizontal' ? 'height' : 'width';
      expect(gridsCrossTheirCell(root, across)).toEqual(grid ? [true, true, true, true] : []);
      const svg = await view.toSVG();
      expect(svg.match(/role-axis-label/g) ?? []).toHaveLength(grid ? 0 : 4);
      expect(svg).not.toMatch(/ x2="0" y2="0"/);
    } finally {
      view.finalize();
    }
  });

  it('draws a chart that repeats the alias in two groups', async () => {
    const c = chart('vertical', true, ragged, 4);
    const { view, log } = await createChartView({ spec: c.spec, data: c.data });
    try {
      expect(log.errors).toEqual([]);
      expect(gridsCrossTheirCell((view.scenegraph() as unknown as { root: Scene }).root, 'width')).toEqual(Array(8).fill(true));
    } finally {
      view.finalize();
    }
  });

  it.each([
    { change: 'a different expression', edit: (alias: Signal) => Object.assign(alias, { update: '1' }), name: 'width' },
    { change: 'a third key', edit: (alias: Signal) => Object.assign(alias, { value: 1 }), name: 'width' },
    { change: 'an unrelated name', edit: (alias: Signal) => Object.assign(alias, { name: 'rfm_x' }), name: 'rfm_x' },
  ])('still refuses a repeated signal with $change', async ({ edit, name }) => {
    const real = await vi.importActual<typeof import('vega-lite')>('vega-lite');
    vi.mocked(compile).mockImplementationOnce((spec: TopLevelSpec, options) => {
      const compiled = real.compile(spec, options);
      const aliases = repeatedWidth(compiled.spec as Scope);
      if (!aliases) throw new Error('expected the two generated width aliases');
      edit(aliases[1]!);
      if (name === 'rfm_x') edit(aliases[0]!);
      return compiled;
    });
    const c = chart('vertical');
    await expect(createChartView({ spec: c.spec, data: c.data })).rejects.toThrow(`Duplicate signal name: "${name}"`);
  });

  it('still refuses a repeated alias whose expression does not parse', async () => {
    const real = await vi.importActual<typeof import('vega-lite')>('vega-lite');
    vi.mocked(compile).mockImplementationOnce((spec: TopLevelSpec, options) => {
      const compiled = real.compile(spec, options);
      for (const alias of repeatedWidth(compiled.spec as Scope) ?? []) Object.assign(alias, { update: 'rfm_missing' });
      return compiled;
    });
    const c = chart('vertical');
    await expect(createChartView({ spec: c.spec, data: c.data })).rejects.toThrow('Unrecognized signal name: "rfm_missing"');
  });

  it.each([
    { shape: 'vertical', rows: full, axes: 2, aliases: 0 },
    { shape: 'vertical', rows: ragged, axes: 1, aliases: 1 },
    { shape: 'horizontal', rows: ragged, axes: 1, aliases: 1 },
  ] as const)('leaves a chart without a repeat as compiled ($shape; size aliases: $aliases)', ({ shape, rows, axes, aliases }) => {
    const { spec } = chart(shape, true, [...rows], axes);
    const { vega } = compileChart({ spec });
    expect(JSON.stringify(vega).match(/"name":"(?:width|height)","update"/g) ?? []).toHaveLength(aliases);
    expect(JSON.stringify(compileChart({ spec }).vega)).toBe(JSON.stringify(compile(spec, { logger: new CollectingLogger() }).spec));
  });
});
