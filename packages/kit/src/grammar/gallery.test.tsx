import { isValidElement } from 'react';
import { describe, expect, it } from 'vitest';
import { DEFAULT_CASE_SIZE, chartCases, f, firstMonth, orchard, t, tasks } from '../../bench/gallery-cases.js';
import { dualAxis, field } from '../fields.js';
import { CollectingLogger, createChartView, type Row } from '../render.js';
import { compileScrollTail, compileToFit, describeChart, type ChartProps } from './Chart.js';
import { compileGrammar, type CompiledGrammar } from './compile.js';
import { average } from './reference.js';
import { colorScale } from './scales.js';
import type { ChartDescription } from './types.js';

describe('gallery cases compile and render headless', () => {
  for (const c of chartCases) {
    it(c.name, async () => {
      expect(isValidElement(c.element)).toBe(true);
      const props = c.element.props as ChartProps;
      const desc = describeChart(props);
      const [width, height] = c.size ?? DEFAULT_CASE_SIZE;
      const compiled = await compileToFit(desc, props.data, width, height);
      expect(compiled.warnings).toEqual(c.expectedWarnings ?? []);
      const log = new CollectingLogger();
      const { view } = await createChartView({ spec: compiled.spec, data: compiled.data }, { logger: log });
      try {
        expect(log.errors).toEqual([]);
        expect(log.warnings).toEqual([]);
      } finally {
        view.finalize();
      }
    });
  }
});

describe('Gantt tick extent in a facet cell', () => {
  const section = field('section', 'string');
  const slot = field('slot', 'string');
  const amount = field('amount', 'number');
  const rows = [{ section: 'P', slot: 'A', amount: 1 }, { section: 'Q', slot: 'B', amount: 2 }];
  type Scene = { marktype?: string; name?: string; items?: Scene[]; x?: number; y?: number; width?: number; height?: number };

  // With neither an axis nor grid lines a cell declares no size of its own: Vega-Lite's default length is then 0.
  async function extents(orientation: 'horizontal' | 'vertical', span: number, mark: 'gantt' | 'bar', band: number | undefined) {
    const horizontal = orientation === 'horizontal';
    const across = [section.discrete, slot.discrete];
    const value = [amount.continuous];
    const compiled = compileGrammar({
      id: 'synthetic-extent', columns: horizontal ? across : value, rows: horizontal ? value : across,
      layers: [{ mark, band }], axes: [{ field: amount, visible: false, grid: false }],
    }, rows, { width: 120, height: 120, cell: { width: horizontal ? span : 40, height: horizontal ? 40 : span, compact: span < 20 } });
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data });
    try {
      const of = (item: Scene): number | undefined => horizontal ? item.width : item.height;
      const pos = (item: Scene): number | undefined => horizontal ? item.x : item.y;
      const shapes: { length: number; thickness: number; centre: number; cell: number }[] = [];
      const visit = (node: Scene, cell = 0): void => {
        for (const item of node.items ?? []) {
          if (node.marktype === 'group') {
            const size = /(?:^|_)cell$/.test(node.name ?? '') ? of(item)! : cell;
            for (const child of item.items ?? []) visit(child, size);
          } else if (node.marktype === 'rect' && node.name?.startsWith('rfm_layer_')) {
            shapes.push({ length: of(item)!, thickness: (horizontal ? item.height : item.width)!,
              centre: pos(item)! + of(item)! / 2, cell });
          }
        }
      };
      visit((view.scenegraph() as unknown as { root: Scene }).root);
      return shapes;
    } finally {
      view.finalize();
    }
  }

  it.each([
    ['horizontal', 20, 0.625, 12.5],
    ['horizontal', 3, 0.625, 1.875],
    ['vertical', 20, 0.3, 6],
    ['vertical', 3, 0.3, 0.9],
    ['horizontal', 3, undefined, 2.25],
  ] as const)('draws a %s tick in a %i px cell at share %s', async (axis, span, band, length) => {
    const marks = await extents(axis, span, 'gantt', band);
    expect(marks).toHaveLength(rows.length);
    for (const mark of marks) {
      expect(mark.cell).toBe(span);
      expect(mark.length).toBeCloseTo(length);
      expect(mark.thickness).toBe(2);
      expect(mark.centre).toBeCloseTo(span / 2);
    }
  });

  it('gives a faceted bar with nothing across a share of its cell', async () => {
    const marks = await extents('horizontal', 20, 'bar', 0.4);
    expect(marks).toHaveLength(rows.length);
    expect(marks.map(mark => [mark.length, mark.centre])).toEqual([[8, 10], [8, 10]]);
  });
});

describe('fitting repeated columns', () => {
  const column = field('column', 'string');
  const section = field('section', 'string');
  const band = field('band', 'string');
  const amount = field('amount', 'number');
  const goal = field('goal', 'number');
  const chart: ChartDescription = {
    id: 'repeated',
    columns: [column.discrete, band.discrete],
    rows: [dualAxis(amount.continuous, goal.continuous, { synchronized: true })],
    layers: [{ mark: 'bar', measure: amount }, { mark: 'gantt', measure: goal }],
    headers: [{ field: column, title: null }, { field: band, visible: false }],
  };
  const data = (n: number, long = false): Row[] => Array.from({ length: n }, (_, i) => ({
    column: long ? `Oversized column header ${i}` : String.fromCharCode(65 + i % 25),
    section: String.fromCharCode(65 + i % 4), band: 'current', amount: i % 4 + 2, goal: i % 4 + 1,
  }));
  type Bounds = { x1: number; x2: number };
  type Item = { x?: number; width?: number; bounds: Bounds; items?: Mark[]; datum?: { start?: number; end?: number } };
  type Mark = { name?: string; marktype?: string; bounds: Bounds; items?: Item[] };

  async function drawing(compiled: CompiledGrammar) {
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data });
    try {
      const { root } = view.scenegraph() as unknown as { root: Mark };
      const padding = view.padding() as { left?: number; right?: number };
      const width = Math.ceil(root.bounds.x2 - root.bounds.x1) + (padding.left ?? 0) + (padding.right ?? 0);
      const cells: { x: number; width: number; marks: Bounds[] }[] = [];
      const headers: { name: string; x: number; width: number; start: number; end: number }[] = [];
      const visit = (mark: Mark, x: number, marks?: (typeof cells)[number]['marks']): void => {
        for (const item of mark.items ?? []) {
          if (mark.marktype === 'group') {
            const at = x + (item.x ?? 0);
            let children = marks;
            if (/(?:^|_)cell$/.test(mark.name ?? '')) {
              children = [];
              cells.push({ x: at, width: item.width!, marks: children });
            }
            for (const child of item.items ?? []) visit(child, at, children);
          } else if (marks && mark.name?.startsWith('rfm_layer_')) {
            marks.push(item.bounds);
          } else if (mark.name?.startsWith('rfm_header_columns_') && item.datum?.start !== undefined) {
            headers.push({ name: mark.name, x: x + (item.x ?? 0), width: item.width ?? 0,
              start: item.datum.start, end: item.datum.end! });
          }
        }
      };
      visit(root, (padding.left ?? 0) - Math.floor(Math.min(0, root.bounds.x1)));
      return { width, cells: cells.sort((a, b) => a.x - b.x), headers, svg: await view.toSVG() };
    } finally {
      view.finalize();
    }
  }

  it.each([[12, 211], [4, 61]])('fits %i columns in %i px and keeps their bars and ticks inside the cells', async (n, width) => {
    const desc = n === 12 ? chart : { ...chart, axes: [{ field: amount, visible: false }, { field: goal, visible: false }] };
    const fit = await compileToFit(desc, data(n), width, 180);
    const shown = await drawing(fit);
    expect(shown.width).toBeLessThanOrEqual(width);
    expect(shown.cells).toHaveLength(n);
    for (const cell of shown.cells) {
      expect(cell.marks).toHaveLength(2);
      expect(cell.x).toBeGreaterThanOrEqual(0);
      expect(cell.x + cell.width).toBeLessThanOrEqual(width);
      for (const bounds of cell.marks) {
        expect(bounds.x1).toBeGreaterThanOrEqual(-0.5);
        expect(bounds.x2).toBeLessThanOrEqual(cell.width + 0.5);
      }
    }
    expect(fit.spec).toMatchObject({ spacing: { column: 0 }, facet: { column: { header: { labelLimit: fit.layout.cell!.width } } } });
    const roomy = await compileToFit(desc, data(n), 2000, 180);
    expect(fit.layout.cell!.height).toBe(roomy.layout.cell!.height);
  });

  it('keeps the gaps between rows', async () => {
    const rows = data(12).flatMap((r) => ['A', 'B'].map((s) => ({ ...r, section: s })));
    const faceted = { ...chart, rows: [section.discrete, amount.continuous], layers: [{ mark: 'bar', measure: amount }] } satisfies ChartDescription;
    expect((await compileToFit(faceted, rows, 211, 180)).spec).toMatchObject({ spacing: { row: 8, column: 0 } });
    const panes = { ...chart, rows: [amount.continuous, goal.continuous], layers: [amount, goal].map((measure) => ({ mark: 'bar' as const, measure })) } satisfies ChartDescription;
    const stacked = await compileToFit(panes, data(12), 211, 180);
    expect(stacked.layout.cell).toHaveProperty('compact', true);
    expect(stacked.spec).toMatchObject({ spacing: 8 });
  });

  it('keeps the row headers beside their rows under a top axis', async () => {
    const row = field('row', 'string');
    const rows = data(7, true).flatMap((r) => [0, 1, 2].map((i) => ({ ...r, section: i < 2 ? 'A' : 'B', row: String(i), amount: i })));
    const desc: ChartDescription = {
      ...chart, rows: [section.discrete, row.discrete], layers: [{ mark: 'text', label: amount.continuous }],
      headers: [column, band, row, section].map((f) => ({ field: f, title: null })),
    };
    const fit = await compileToFit(desc, rows, 330, 120);
    expect(fit.layout.cell).toHaveProperty('compact', true);
    const aligned = compileGrammar(desc, rows, { width: 330, height: 120, cell: fit.layout.cell!, rowBandAscent: 15 });
    expect(JSON.stringify(fit.spec)).toBe(JSON.stringify(aligned.spec));
  });

  it.each([0, 1])('keeps the old spec and gaps at the 20 px floor, %i px over', async (over) => {
    const rows = data(12);
    const options = { width: 211, height: 180, cell: { width: 20, height: 160 } };
    const floor = await drawing(compileGrammar(chart, rows, options));
    const width = floor.width - over;
    const fit = await compileToFit(chart, rows, width, options.height);
    expect(fit.spec).toMatchObject({ spacing: 8 });
    const old = compileGrammar(chart, rows, { ...options, width, cell: fit.layout.cell! });
    expect(JSON.stringify(fit.spec)).toBe(JSON.stringify(old.spec));
    const shown = await drawing(fit);
    expect(shown.svg).toBe((await drawing(old)).svg);
    expect(shown.cells[1]!.x - shown.cells[0]!.x - shown.cells[0]!.width).toBeGreaterThan(0);
  });

  it('keeps the wide drawing instead of packing columns that already fit', async () => {
    const width = 720;
    const rows = data(12);
    const fit = await compileToFit(chart, rows, width, 180);
    const old = compileGrammar(chart, rows, { width, height: 180, cell: fit.layout.cell! });
    expect(fit.spec).not.toHaveProperty('facet.column.header.labelLimit');
    expect(JSON.stringify(fit.spec)).toBe(JSON.stringify(old.spec));
    const shown = await drawing(fit);
    expect(shown.width).toBeLessThanOrEqual(width + 1);
    expect(fit.spec).toMatchObject({ spacing: 8 });
    expect(shown.svg).toBe((await drawing(old)).svg);
  });

  it('keeps the old drawing when even 1 px per column would not fit', async () => {
    const rows = data(12).map((row) => ({ ...row, label: 'a label wider than the entire drawing' }));
    const label = field('label', 'string');
    const labelled = { ...chart, layers: [{ ...chart.layers[0]!, label: label.discrete }, chart.layers[1]!] };
    const width = 25;
    const fit = await compileToFit(labelled, rows, width, 180);
    const floor = compileGrammar(labelled, rows, { width, height: 180, cell: { ...fit.layout.cell!, width: 20 } });
    expect(JSON.stringify(fit.spec)).toBe(JSON.stringify(floor.spec));
    expect((await drawing(fit)).svg).toBe((await drawing(floor)).svg);
  });

  it('leaves one column alone, and columns that end wider than 20 px', async () => {
    const label = field('label', 'string');
    const one = { id: 'one', columns: [amount.continuous], rows: [section.discrete, column.discrete], layers: [{ mark: 'bar', measure: amount }] } satisfies ChartDescription;
    const measures = [amount, goal];
    const wide: ChartDescription = {
      id: 'wide', columns: measures.map((f) => f.continuous), layers: measures.map((f) => ({ mark: 'square', measure: f, label: label.discrete })),
      axes: measures.map((f) => ({ field: f, visible: false, grid: false })),
    };
    for (const [desc, value, width, cell] of [[one, 1, 106, 20], [wide, 0, 205, 27]] as const) {
      const rows = [{ section: 'A', column: 'B', amount: value, goal: value, label: 'MMMMMMMMM' }];
      const fit = await compileToFit(desc, rows, width, 180);
      expect((await drawing(fit)).width).toBeGreaterThan(width + 1);
      expect(fit.layout.cell!.width).toBe(cell);
      expect(fit.layout.cell).not.toHaveProperty('compact');
    }
  });

  it('paints an ellipsis when a facet header is too long for its cell', async () => {
    const fit = await compileToFit(chart, data(12, true), 211, 180);
    const { svg } = await drawing(fit);
    expect([...svg.matchAll(/<text[^>]*>([^<]*)<\/text>/g)].map((m) => m[1])).toContain('…');
  });

  it.each([[12, 205], [75, 276], [75, 835], [40, 500], [12, 198]])('centres both header bands over %i columns in %i px', async (n, width) => {
    const nested = { ...chart, columns: [section.discrete, column.discrete], layers: [{ mark: 'bar' }] } satisfies ChartDescription;
    const rows = data(n, true);
    const fit = await compileToFit({ ...nested, rows: [amount.continuous] }, rows, width, 180);
    const shown = await drawing(fit);
    expect(shown.width).toBeGreaterThan(width - n);
    expect(shown.width).toBeLessThanOrEqual(width + 1);
    expect(shown.cells).toHaveLength(n);
    const outer = shown.headers.filter(({ name }) => name === 'rfm_header_columns_section_box_marks');
    const inner = shown.headers.filter(({ name }) => name === 'rfm_header_columns_column_marks');
    expect(outer).toHaveLength(4);
    expect(inner).toHaveLength(n);
    for (const { x, start } of inner) {
      const cell = shown.cells[start]!;
      expect(Math.abs(x - cell.x - cell.width / 2)).toBeLessThanOrEqual(0.5);
    }
    for (const { x, width: span, start, end } of outer) {
      const first = shown.cells[start]!, last = shown.cells[end]!;
      expect(Math.abs(x - first.x)).toBeLessThanOrEqual(0.5);
      expect(Math.abs(x + span - last.x - last.width)).toBeLessThanOrEqual(0.5);
    }
    if (width === 198) expect([fit.layout.cell?.width, shown.width]).toEqual([14, 199]);
    expect(shown.svg).not.toMatch(/>Oversized column header \d+<\/text>/);
  });

  it('cuts an outer header to its span, not to one cell', async () => {
    const desc = { ...chart, columns: [section.discrete, column.discrete], rows: [amount.continuous], layers: [{ mark: 'bar' }] } satisfies ChartDescription;
    const rows = data(12, true).map((r) => ({ ...r, section: `No. ${String(r.section)}` }));
    const fit = await compileToFit(desc, rows, 230, 180);
    expect(fit.layout.cell).toHaveProperty('compact', true);
    expect((await drawing(fit)).svg).toContain('>No. A</text>');
  });

  it('keeps the divider when two panes need to be narrower', async () => {
    const label = field('label', 'string');
    const measures = [amount, goal];
    const desc: ChartDescription = {
      id: 'divided-panes', columns: measures.map((f) => f.continuous),
      layers: measures.map((f) => ({ mark: 'square', measure: f, label: label.discrete })),
      axes: measures.map((f) => ({ field: f, visible: false, grid: false })),
      dividers: [{ shelf: 'columns', level: 1 }],
    };
    const fit = await compileToFit(desc, [{ amount: 0, goal: 0, label: 'MMMMM' }], 120, 70);
    expect(fit.spec).toMatchObject({ spacing: 1 });
    expect(fit.spec).toHaveProperty('hconcat');
    const shown = await drawing(fit);
    expect(shown.width).toBeLessThanOrEqual(121);
    expect(shown.svg).toContain('divider');
  });

  it('fits labels wider than their cells even when the first four trials do not fit', async () => {
    const grain = field('grain', 'number');
    const label = field('label', 'string');
    const measures = Array.from({ length: 4 }, (_, i) => field(`measure${i}`, 'number'));
    const desc: ChartDescription = {
      id: 'labelled-panes', columns: measures.map((f) => f.continuous), grain,
      layers: measures.map((f, i) => ({ mark: 'square', measure: f, label: label.discrete, grain: i })),
      axes: measures.map((f) => ({ field: f, visible: false, grid: false })),
    };
    const rows = measures.map((_, i) => ({
      grain: i, label: 'M'.repeat([5, 6, 6, 9][i]!),
      ...Object.fromEntries(measures.map((f, j) => [f.name, i === j ? 0 : null])),
    }));
    const fit = await compileToFit(desc, rows, 281, 70);
    expect((await drawing(fit)).width).toBeLessThanOrEqual(282);
  });

  it('fits when only the last trial reaches the 20 px floor', async () => {
    const label = field('label', 'string');
    const desc = { ...chart, columns: [column.discrete, amount.continuous], rows: [], layers: [{ mark: 'square', measure: amount, label: label.discrete }], headers: [] } satisfies ChartDescription;
    const rows = data(2).map((r, i) => ({ ...r, amount: i + 1, label: i ? 'MMMMMMMM' : 'M' }));
    const fit = await compileToFit(desc, rows, 215, 180);
    expect((await drawing(fit)).width).toBeLessThanOrEqual(216);
  });

  it.each([[245, 0], [310, 20], [330, 23]])('keeps compact columns when tightening the %i px terminal row window', async (width, cellWidth) => {
    const row = field('row', 'string');
    const rows = data(7, true).flatMap((r) => [0, 1, 2].map((i) => ({
      ...r, section: i < 2 ? 'A' : 'B', row: String(i), amount: i,
    })));
    const desc: ChartDescription = {
      ...chart, rows: [section.discrete, row.discrete],
      layers: [{ mark: 'text', label: amount.continuous }],
      headers: [...chart.headers!, { field: row, title: null }, { field: section, title: null }],
    };
    const ordinary = await compileToFit(desc, rows, width, 78);
    const tail = await compileScrollTail(desc, rows, width, 78, false, rows, [], 70);
    if (cellWidth > 0) expect(ordinary.layout.cell?.width).toBe(cellWidth);
    expect(tail.layout.cell?.width).toBe(ordinary.layout.cell?.width);
    expect(tail.layout.cell?.height).toBeLessThan(ordinary.layout.cell!.height);
    expect(tail.spec).toHaveProperty('hconcat');
    const shown = await drawing(tail);
    expect(shown.width).toBe((await drawing(ordinary)).width);
    expect(shown.width).toBeLessThanOrEqual(width + 1);
    expect(shown.svg).not.toMatch(/>Oversized column header \d+<\/text>/);
  });
});

describe('reference values as drawn', () => {
  type Scene = { marktype?: string; name?: string; items?: Scene[]; datum?: Record<string, unknown> };
  function drawn(node: Scene, prefix: string, out: Record<string, unknown>[] = []): Record<string, unknown>[] {
    if (node.marktype && node.marktype !== 'group' && node.name?.startsWith(prefix) && node.name.endsWith('_marks')) for (const item of node.items ?? []) out.push(item.datum ?? {});
    for (const child of node.items ?? []) drawn(child, prefix, out);
    return out;
  }

  it('draws one average per pane and one band over the whole table', async () => {
    const c = chartCases.find((x) => x.name === 'reference-lines-computed');
    if (!c) throw new Error('missing case');
    const props = c.element.props as ChartProps;
    const compiled = compileGrammar(describeChart(props), props.data, { width: 600, height: 300 });
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data });
    try {
      const root = (view.scenegraph() as unknown as { root: Scene }).root;
      const units = (r: Row): number => r['units'] as number;
      const regions = [...new Set(props.data.map((r) => r['region'] as string))];
      const averages = drawn(root, 'rfm_ref_line_0_').map((d) => [d['region'], d['__rfm_ref_line_0_0']] as const);
      expect(new Map(averages)).toEqual(
        new Map(
          regions.map((g) => {
            const xs = props.data.filter((r) => r['region'] === g).map(units);
            return [g, xs.reduce((s, x) => s + x, 0) / xs.length];
          }),
        ),
      );
      const all = props.data.map(units);
      const bands = drawn(root, 'rfm_ref_band_0_');
      expect(new Set(bands.map((d) => JSON.stringify([d['__rfm_ref_band_0_0'], d['__rfm_ref_band_0_1']])))).toEqual(new Set([JSON.stringify([Math.min(...all), Math.max(...all)])]));
    } finally {
      view.finalize();
    }
  });
});

describe('dividers as drawn', () => {
  type Scene = { marktype?: string; name?: string; items?: Scene[] };
  function rules(node: Scene, prefix: string): number {
    const own = node.marktype === 'rule' && node.name?.startsWith(prefix) ? (node.items?.length ?? 0) : 0;
    return own + (node.items ?? []).reduce((n, child) => n + rules(child, prefix), 0);
  }

  it('draws one line per divided group in a facet, not one per row', async () => {
    const desc: ChartDescription = { id: 'divided', rows: [f.half.discrete, f.region.discrete], columns: [f.units.continuous], layers: [{ mark: 'bar' }], dividers: [{ shelf: 'rows', level: 1 }] };
    const compiled = compileGrammar(desc, orchard, { width: 400, height: 240 });
    const log = new CollectingLogger();
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data }, { logger: log });
    try {
      expect(log.errors).toEqual([]);
      expect(log.warnings).toEqual([]);
      const root = (view.scenegraph() as unknown as { root: Scene }).root;
      expect(rules(root, 'rfm_divider_rows_start_')).toBe(2);
      expect(rules(root, 'rfm_divider_rows_end_')).toBe(1);
    } finally {
      view.finalize();
    }
  });
});
describe('pies as drawn', () => {
  type Scene = { marktype?: string; items?: (Scene & { outerRadius?: number })[] };
  function radii(node: Scene): number[] {
    const own = node.marktype === 'arc' ? (node.items ?? []).map((item) => item.outerRadius ?? 0) : [];
    return [...own, ...(node.items ?? []).flatMap(radii)];
  }

  it("draws a donut's hole inside its ring, each at its share of the pane", async () => {
    const desc: ChartDescription = {
      id: 'donut',
      layers: [
        { mark: 'pie', angle: f.units.continuous, color: f.region.discrete, size: 0.8 },
        { mark: 'pie', color: '#ffffff', size: 0.4 },
      ],
    };
    const compiled = compileGrammar(desc, orchard, { width: 400, height: 240 });
    const log = new CollectingLogger();
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data }, { logger: log });
    try {
      expect(log.errors).toEqual([]);
      const found = [...new Set(radii((view.scenegraph() as unknown as { root: Scene }).root))].sort((a, b) => a - b);
      expect(found).toHaveLength(2);
      expect(found[0]! / found[1]!).toBeCloseTo(0.5);
      expect(found[1]).toBeCloseTo((0.8 * Math.min(view.width(), view.height())) / 2);
    } finally {
      view.finalize();
    }
  });

  it('divides a pie without an angle equally among its marks', async () => {
    type Wedge = { startAngle?: number; endAngle?: number };
    function wedges(node: Scene & { items?: (Scene & Wedge)[] }): Wedge[] {
      const own = node.marktype === 'arc' ? (node.items ?? []) : [];
      return [...own, ...(node.items ?? []).flatMap(wedges)];
    }
    const compiled = compileGrammar({ id: 'even', layers: [{ mark: 'pie', color: f.region.discrete }] }, orchard, { width: 400, height: 240 });
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data });
    try {
      const spans = wedges((view.scenegraph() as unknown as { root: Scene }).root).map((w) => Math.abs((w.endAngle ?? 0) - (w.startAngle ?? 0)));
      expect(spans).toHaveLength(orchard.length);
      for (const span of spans) expect(span).toBeCloseTo((2 * Math.PI) / orchard.length);
    } finally {
      view.finalize();
    }
  });
});
describe('circles of one size, sized by their band', () => {
  type Scene = { marktype?: string; items?: (Scene & { size?: number; x?: number; y?: number })[] };
  function points(node: Scene): { size: number; x: number; y: number }[] {
    const own = node.marktype === 'symbol' ? (node.items ?? []).map((i) => ({ size: i.size ?? 0, x: i.x ?? 0, y: i.y ?? 0 })) : [];
    return [...own, ...(node.items ?? []).flatMap(points)];
  }
  /** The distance from one member to the next along a channel: the smallest gap between the marks' distinct positions. */
  function step(found: { x: number; y: number }[], channel: 'x' | 'y'): number {
    const at = [...new Set(found.map((p) => Math.round(p[channel] * 1000) / 1000))].sort((a, b) => a - b);
    return Math.min(...at.slice(1).map((v, i) => v - at[i]!));
  }
  async function drawn(desc: ChartDescription, data: Row[] = orchard): Promise<{ size: number; x: number; y: number }[]> {
    const compiled = compileGrammar(desc, data, { width: 400, height: 300 });
    const log = new CollectingLogger();
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data }, { logger: log });
    try {
      expect(log.errors).toEqual([]);
      return points((view.scenegraph() as unknown as { root: Scene }).root);
    } finally {
      view.finalize();
    }
  }

  it('draws a circle across its share of the band of the discrete axis, in one pane and in faceted cells', async () => {
    for (const rows of [[f.region.discrete], [f.region.discrete, f.fruit.discrete]]) {
      const found = await drawn({ id: 'dots', rows, columns: [f.units.continuous], layers: [{ mark: 'circle', band: 0.45 }] });
      const sizes = [...new Set(found.map((p) => p.size))];
      expect(sizes).toHaveLength(1);
      expect(Math.sqrt(sizes[0]!)).toBeCloseTo(0.45 * step(found, 'y'));
    }
  });

  it('takes the band of the one member a faceted cell holds, not a share of every member', async () => {
    const one: Record<string, string> = { North: 'apple', South: 'pear', East: 'plum', West: 'apple' };
    const data = firstMonth.filter((r) => one[r['region'] as string] === r['fruit']);
    const desc: ChartDescription = {
      id: 'one-per-cell',
      rows: [f.region.discrete, f.fruit.discrete],
      columns: [f.units.continuous],
      layers: [{ mark: 'circle', band: 0.45 }],
      referenceLines: [{ axis: f.units, value: average(f.units.continuous) }],
    };
    const cell = compileGrammar(desc, data, { width: 400, height: 300 }).layout.cell;
    const found = await drawn(desc, data);
    expect(found).toHaveLength(data.length);
    expect(Math.sqrt(found[0]!.size)).toBeCloseTo(0.45 * cell!.height);
  });

  it('keeps the size of a circle with no discrete axis', async () => {
    const found = await drawn({ id: 'scatter', rows: [f.units.continuous], columns: [f.revenue.continuous], layers: [{ mark: 'circle', band: 0.45, size: 40 }] });
    expect([...new Set(found.map((p) => p.size))]).toEqual([40]);
  });
});
describe('an axis of a stored size', () => {
  type Scene = { role?: string; orient?: string; bounds?: { x1: number; x2: number; y1: number; y2: number }; items?: Scene[] };
  /** The thickness across its length of each axis drawn with labels: height of a bottom axis, width of a left one. */
  async function thickness(desc: ChartDescription): Promise<{ x: number; y: number }> {
    const compiled = compileGrammar(desc, orchard, { width: 500, height: 300 });
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data });
    try {
      const out = new Map<string, number>();
      (function walk(node: Scene): void {
        for (const item of node.items ?? []) {
          if (item.role === 'axis') {
            for (const a of item.items ?? []) {
              const b = a.bounds;
              if (b && JSON.stringify(a, ['role', 'items']).includes('axis-label')) out.set(a.orient ?? '', Math.round(a.orient === 'bottom' ? b.y2 - b.y1 : b.x2 - b.x1));
            }
          }
          walk(item);
        }
      })((view.scenegraph() as unknown as { root: Scene }).root);
      return { x: out.get('bottom') ?? 0, y: out.get('left') ?? 0 };
    } finally {
      view.finalize();
    }
  }
  const desc = (axes: ChartDescription['axes']): ChartDescription => ({ id: 'sized', rows: [f.units.continuous], columns: [f.month.continuous], layers: [{ mark: 'line' }], axes });

  it('is drawn that thick, its title included, whatever its labels need', async () => {
    expect(await thickness(desc([{ field: f.month, title: null, size: 24 }, { field: f.units, title: null, size: 36 }]))).toEqual({ x: 24, y: 36 });
    expect(await thickness(desc([{ field: f.month, size: 45 }, { field: f.units, size: 64 }]))).toEqual({ x: 45, y: 64 });
  });
});
describe('a column header band', () => {
  type Mark = { marktype?: string; role?: string; name?: string; items?: Item[] };
  type Item = { y?: number; bounds?: { y1: number; y2: number }; items?: Mark[] };
  /** From the top of the chart: where the column header labels' boxes start and end, and where the panes start. */
  async function band(title: null | undefined, height?: number): Promise<{ label: [number, number]; panes: number }> {
    const c = chartCases.find((x) => x.name === 'facet-columns')!;
    const props = c.element.props as ChartProps;
    const described = describeChart(props);
    const desc: ChartDescription = { ...described, headers: (described.headers ?? []).map((h) => ({ ...h, title, height })) };
    const compiled = await compileToFit(desc, props.data, 630, 280);
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data });
    try {
      // Measured from the top of the panes' side padding, which is the chart's own and not the header's.
      const padding = view.padding() as { top: number; left: number };
      let label: [number, number] = [Infinity, -Infinity];
      let panes = Infinity;
      (function walk(mark: Mark, y: number, header: boolean): void {
        for (const item of mark.items ?? []) {
          const b = item.bounds;
          if (b && header && mark.role === 'title-text') label = [Math.min(label[0], y + b.y1), Math.max(label[1], y + b.y2)];
          if (mark.name === 'cell') panes = Math.min(panes, y + (item.y ?? 0));
          if (mark.marktype === 'group') for (const m of item.items ?? []) walk(m, y + (item.y ?? 0), header || mark.role === 'column-header');
        }
      })((view.scenegraph() as unknown as { root: Mark }).root, padding.top - padding.left + view.origin()[1], false);
      return { label, panes };
    } finally {
      view.finalize();
    }
  }

  it('is 20 px from the top of the view to the panes, its labels centred in it, when the field label is hidden', async () => {
    // A label's ink fills the top 8 px of its 10 px box: 6 px above it and 6 below, as Tableau draws it.
    expect(await band(null)).toEqual({ label: [6, 16], panes: 20 });
  });

  it('takes the height the worksheet stores, its labels still centred', async () => {
    expect(await band(null, 32)).toEqual({ label: [12, 22], panes: 32 });
  });

  it('keeps its labels just above the panes under a field label', async () => {
    const { label, panes } = await band(undefined);
    expect(panes - label[1]).toBe(1);
  });
});

describe('a column header drawn above a text table', () => {
  type Mark = { marktype?: string; role?: string; items?: Item[] };
  type Item = { y?: number; bounds?: { y1: number; y2: number }; items?: Mark[] };
  /** From the top of the chart: where the column labels' boxes above the panes start and end, and where the panes start. */
  async function band(height?: number): Promise<{ label: [number, number]; panes: number }> {
    const c = chartCases.find((x) => x.name === 'text-table')!;
    const props = c.element.props as ChartProps;
    const described = describeChart(props);
    const desc: ChartDescription = { ...described, headers: [{ field: f.fruit.discrete, title: null, height }] };
    const compiled = await compileToFit(desc, props.data, 630, 280);
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data });
    try {
      const panes = (view.padding() as { top: number }).top + view.origin()[1];
      let label: [number, number] = [Infinity, -Infinity];
      (function walk(mark: Mark, y: number): void {
        for (const item of mark.items ?? []) {
          const b = item.bounds;
          if (b && mark.role === 'axis-label' && y + b.y2 <= panes) label = [Math.min(label[0], y + b.y1), Math.max(label[1], y + b.y2)];
          if (mark.marktype === 'group') for (const m of item.items ?? []) walk(m, y + (item.y ?? 0));
        }
        // The scene is drawn from the view's origin, inside its padding.
      })((view.scenegraph() as unknown as { root: Mark }).root, panes);
      return { label, panes };
    } finally {
      view.finalize();
    }
  }

  it('is the 20 px band of a facet header, its labels centred in it', async () => {
    // Half a pixel lower than a facet header's: Vega draws an axis half a pixel in, for crisp lines.
    expect(await band()).toEqual({ label: [6.5, 16.5], panes: 20 });
  });

  it('takes the height the worksheet stores', async () => {
    expect(await band(24)).toEqual({ label: [8.5, 18.5], panes: 24 });
  });
});

describe('shapes outside the gallery render without warnings', () => {
  async function warningsOf(desc: ChartDescription, rows: readonly Row[]): Promise<{ compiled: readonly string[]; errors: string[]; warnings: string[] }> {
    const compiled = compileGrammar(desc, rows, { width: 400, height: 240 });
    const log = new CollectingLogger();
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data }, { logger: log });
    view.finalize();
    return { compiled: compiled.warnings, errors: log.errors, warnings: log.warnings };
  }
  const clean = { compiled: [], errors: [], warnings: [] };

  it('a chart with no rows: fixed domains instead of extents of nothing, and no axes', async () => {
    const empty: Row[] = [];
    expect(await warningsOf({ id: 'bars', rows: [f.region.discrete], columns: [f.units.continuous], layers: [{ mark: 'bar', color: f.fruit.discrete }] }, empty)).toEqual(clean);
    expect(await warningsOf({ id: 'line', rows: [f.units.continuous], columns: [f.month.continuous], layers: [{ mark: 'line' }] }, empty)).toEqual(clean);
    expect(await warningsOf({ id: 'gantt', rows: [t.task.discrete], columns: [t.start.continuous], layers: [{ mark: 'gantt', size: t.days.continuous }] }, empty)).toEqual(clean);
    expect(await warningsOf({ id: 'pie', layers: [{ mark: 'pie', color: f.region.discrete }] }, empty)).toEqual(clean);
    expect(await warningsOf({ id: 'nested', rows: [f.half.discrete, f.region.discrete, f.units.continuous], columns: [f.month.continuous], layers: [{ mark: 'line' }] }, empty)).toEqual(clean);
    expect(await warningsOf({ id: 'crossed', rows: [f.half.discrete, f.region.discrete, f.fruit.discrete], columns: [f.revenue.discrete, f.units.continuous], layers: [{ mark: 'bar' }] }, empty)).toEqual(clean);
    expect(
      await warningsOf({ id: 'ordered', rows: [f.region.discrete, f.fruit.discrete], columns: [f.half.discrete, f.units.continuous], layers: [{ mark: 'bar' }], headers: [{ field: f.region, order: ['West', 'East'] }] }, empty),
    ).toEqual(clean);
  });

  it("a date axis spaced by the author's calendar interval", async () => {
    // Its tick count is an interval object, not a signal: drawing it threw.
    const desc: ChartDescription = {
      id: 'date-interval',
      rows: [t.task.discrete],
      columns: [t.start.continuous],
      layers: [{ mark: 'gantt', size: t.days.continuous }],
      axes: [{ field: t.start, majorTicks: { step: 2, unit: 'month' } }],
    };
    expect(await warningsOf(desc, tasks)).toEqual(clean);
  });

  it('nested headers on both shelves, with a dual axis inside the cells', async () => {
    const desc: ChartDescription = {
      id: 'nested-dual',
      rows: [f.fruit.discrete, dualAxis(f.units.continuous, f.revenue.continuous)],
      columns: [f.half.discrete, f.region.discrete, f.month.continuous],
      layers: [{ mark: 'line', measure: f.units }, { mark: 'circle', measure: f.revenue }],
    };
    expect(await warningsOf(desc, orchard)).toEqual(clean);
    const synced: ChartDescription = {
      ...desc,
      rows: [f.fruit.discrete, dualAxis(f.units.continuous, f.revenue.continuous, { synchronized: true })],
      axes: [{ field: f.units, min: -10, max: 400 }],
    };
    expect(await warningsOf(synced, orchard)).toEqual(clean);
  });

  it('a synchronized dual axis inside a facet is labelled once per facet row or column; an independent one per cell', async () => {
    type AxisScene = { role?: string; text?: string; items?: AxisScene[] };
    async function labelledAxes(desc: ChartDescription): Promise<string[]> {
      const compiled = compileGrammar(desc, orchard, { width: 600, height: 300 });
      const log = new CollectingLogger();
      const { view } = await createChartView({ spec: compiled.spec, data: compiled.data }, { logger: log });
      try {
        expect(log.errors).toEqual([]);
        const out: string[] = [];
        (function walk(node: AxisScene): void {
          for (const item of node.items ?? []) {
            if (item.role === 'axis') {
              const labels: string[] = [];
              (function texts(n: AxisScene): void {
                if (n.role === 'axis-label') for (const t of n.items ?? []) labels.push(String(t.text));
                for (const c of n.items ?? []) texts(c);
              })(item);
              // Facet cells keep gridline-only axes; only an axis with labels is one the reader sees.
              if (labels.length > 0) out.push(labels.some((l) => l.startsWith('$')) ? 'revenue' : labels.some((l) => l.includes('2024')) ? 'month' : 'units');
            }
            walk(item);
          }
        })((view.scenegraph() as unknown as { root: AxisScene }).root);
        return out.filter((a) => a !== 'month').sort();
      } finally {
        view.finalize();
      }
    }
    const byColumn = (synchronized: boolean): ChartDescription => ({
      id: 'faceted-dual',
      rows: [dualAxis(f.units.continuous, f.revenue.continuous, { synchronized })],
      columns: [f.region.discrete, f.month.continuous],
      layers: [{ mark: 'line', measure: f.units }, { mark: 'circle', measure: f.revenue }],
    });
    const regions = new Set(orchard.map((r) => r['region'])).size;
    const each = (n: number, ...names: string[]): string[] => names.flatMap((name) => Array.from({ length: n }, () => name));
    // Synchronized: one primary axis left of the row of cells and one secondary to its right.
    expect(await labelledAxes(byColumn(true))).toEqual(['revenue', 'units']);
    expect(await labelledAxes({ ...byColumn(true), axes: [{ field: f.revenue, visible: false }] })).toEqual(['units']);
    // Independent: unchanged, each cell keeps its own pair of axes.
    expect(await labelledAxes(byColumn(false))).toEqual(each(regions, 'revenue', 'units'));
    // Facet rows: still one vertical axis per row, which is where Tableau draws them.
    const byRow: ChartDescription = { ...byColumn(true), rows: [f.region.discrete, dualAxis(f.units.continuous, f.revenue.continuous, { synchronized: true })], columns: [f.month.continuous] };
    expect(await labelledAxes({ ...byRow, axes: [{ field: f.revenue, visible: false }] })).toEqual(each(regions, 'units'));
  });

  it('layers of a dual axis colored by different fields, each in its own colors', async () => {
    // A null member in both scales made Vega fail on the shared scale's union of domains.
    const rows: Row[] = [
      { region: 'North', fruit: 'apple', units: 10, revenue: 5 },
      { region: 'South', fruit: null, units: 20, revenue: 7 },
      { region: null, fruit: 'pear', units: 30, revenue: 9 },
    ];
    const desc: ChartDescription = {
      id: 'two-legends',
      columns: [f.half.discrete],
      rows: [dualAxis(f.units.continuous, f.revenue.continuous)],
      layers: [
        { mark: 'bar', measure: f.units, color: colorScale.categorical(f.fruit.discrete, { assign: { apple: '#111111', pear: '#222222' } }) },
        { mark: 'circle', measure: f.revenue, color: colorScale.categorical(f.region.discrete, { assign: { North: '#aaaaaa', South: '#bbbbbb' } }) },
      ],
    };
    const compiled = compileGrammar(desc, rows, { width: 400, height: 240 });
    const log = new CollectingLogger();
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data }, { logger: log });
    try {
      expect(log.errors).toEqual([]);
      type Scene = { marktype?: string; name?: string; items?: (Scene & { fill?: string; datum?: Row })[] };
      const fills: string[] = [];
      (function walk(node: Scene): void {
        for (const item of node.items ?? []) {
          if (node.marktype !== 'group' && node.name?.startsWith('rfm_layer_')) fills.push(`${node.name.split('_')[2]} ${String(item.datum?.[node.name.startsWith('rfm_layer_0') ? 'fruit' : 'region'])} ${item.fill}`);
          walk(item);
        }
      })((view.scenegraph() as unknown as { root: Scene }).root);
      // Each scale's null member takes its own palette's first unassigned color.
      expect(fills.sort()).toEqual(['0 apple #111111', '0 null #4e79a7', '0 pear #222222', '1 North #aaaaaa', '1 South #bbbbbb', '1 null #4e79a7']);
    } finally {
      view.finalize();
    }
  });

  it('a Gantt chart on a date axis with a fixed range', async () => {
    const desc: ChartDescription = {
      id: 'plan',
      rows: [t.task.discrete],
      columns: [t.start.continuous],
      layers: [{ mark: 'gantt', size: t.days.continuous }],
      axes: [{ field: t.start, min: Date.UTC(2023, 11, 1), max: Date.UTC(2024, 3, 1) }],
    };
    expect(await warningsOf(desc, tasks)).toEqual(clean);
  });

  it('bars on a band nested in a header whose members differ: one cell per combination, each bar its share of the cell', async () => {
    const data: Row[] = [
      { group: 'A', item: '', value: 5 },
      { group: 'B', item: 'b1', value: 3 },
      { group: 'B', item: 'b2', value: 4 },
      { group: 'B', item: 'b3', value: 2 },
      { group: 'C', item: '', value: 6 },
    ];
    const group = field('group', 'string');
    const item = field('item', 'string');
    const value = field('value', 'number');
    const desc: ChartDescription = { id: 'nested-band', rows: [group.discrete, item.discrete], columns: [value.continuous], layers: [{ mark: 'bar', band: 0.75 }] };
    expect(await warningsOf(desc, data)).toEqual(clean);
    const compiled = compileGrammar(desc, data, { width: 400, height: 240 });
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data });
    try {
      type Item = { marktype?: string; name?: string; items?: Item[]; height?: number };
      const heights: number[] = [];
      const walk = (n: Item): void => {
        if (n.marktype === 'rect' && n.name?.startsWith('rfm_layer_0_') && n.name.endsWith('_marks')) for (const i of n.items ?? []) heights.push(i.height ?? 0);
        for (const c of n.items ?? []) walk(c);
      };
      walk((view.scenegraph() as unknown as { root: Item }).root);
      expect(heights).toHaveLength(5);
      for (const h of heights) expect(h).toBeCloseTo(0.75 * (compiled.layout.cell?.height ?? 0), 5);
    } finally {
      view.finalize();
    }
  });

  it("Standard fit: one discrete column field over a continuous axis takes Tableau's fixed column width, widest that fits", async () => {
    const value = field('value', 'number');
    const name = field('name', 'string');
    const hour = field('hour', 'number');
    const drawnBars = async (columns: ChartDescription['columns'], data: Row[], width: number, standard: boolean): Promise<{ widths: number[]; plot: number }> => {
      const desc: ChartDescription = { id: 'standard', rows: [value.continuous], columns, layers: [{ mark: 'bar', band: 0.75 }] };
      const compiled = compileGrammar(desc, data, { width, height: 300, standard });
      const log = new CollectingLogger();
      const { view } = await createChartView({ spec: compiled.spec, data: compiled.data }, { logger: log });
      try {
        expect(log.warnings).toEqual([]);
        type Item = { marktype?: string; name?: string; items?: Item[]; width?: number };
        const widths: number[] = [];
        const walk = (n: Item): void => {
          if (n.marktype === 'rect' && n.name?.startsWith('rfm_layer_0_') && n.name.endsWith('_marks')) for (const i of n.items ?? []) widths.push(i.width ?? 0);
          for (const c of n.items ?? []) walk(c);
        };
        walk((view.scenegraph() as unknown as { root: Item }).root);
        return { widths, plot: view.width() };
      } finally {
        view.finalize();
      }
    };
    const named = (n: number): Row[] => Array.from({ length: n }, (_, i) => ({ name: `m${String(i).padStart(2, '0')}`, value: i + 1 }));
    const five = await drawnBars([name.discrete], named(5), 1380, true);
    expect(five.plot).toBeCloseTo(300, 5);
    for (const w of five.widths) expect(w).toBeCloseTo(45, 5);
    expect((await drawnBars([name.discrete], named(27), 1380, true)).plot).toBeCloseTo(27 * 40, 5);
    expect((await drawnBars([name.discrete], named(36), 1380, true)).plot).toBeCloseTo(36 * 20, 5);
    // A date part's columns stay at 60 px in Tableau and overflow; past the zone the chart fills it.
    const hours = Array.from({ length: 24 }, (_, i) => ({ hour: i, value: i + 1 }));
    expect((await drawnBars([hour.discrete], hours, 1380, true)).plot).toBeGreaterThan(24 * 50);
    expect((await drawnBars([hour.discrete], hours.slice(0, 5), 1380, true)).plot).toBeCloseTo(300, 5);
    // Not placed with Standard fit: the chart fills its zone.
    expect((await drawnBars([name.discrete], named(5), 1380, false)).plot).toBeGreaterThan(1000);
  });
});
describe('a heat map cell border', () => {
  type Mark = { marktype?: string; name?: string; items?: Item[] };
  type Item = { x?: number; y?: number; width?: number; height?: number; items?: Mark[] };
  it('lies in the row of pixels where its band starts, not across two', async () => {
    const c = chartCases.find((x) => x.name === 'square-heatmap')!;
    const props = c.element.props as ChartProps;
    const described = describeChart(props);
    const desc: ChartDescription = { ...described, layers: described.layers.map((l) => ({ ...l, size: undefined, border: '#ffffff' })) };
    const compiled = compileGrammar(desc, props.data, { width: 600, height: 300 });
    const { view } = await createChartView({ spec: compiled.spec, data: compiled.data });
    try {
      const cells: Item[] = [];
      (function walk(mark: Mark): void {
        for (const item of mark.items ?? []) {
          if (mark.marktype === 'rect' && mark.name?.endsWith('_marks')) cells.push(item);
          for (const m of item.items ?? []) walk(m);
        }
      })((view.scenegraph() as unknown as { root: Mark }).root);
      const rows = [...new Set(props.data.map((r) => r['region']))].length;
      const band = view.height() / rows;
      expect(cells.length).toBeGreaterThan(0);
      for (const cell of cells) {
        expect(((cell.y ?? 0) - 0.5) % band).toBeCloseTo(0, 6);
        expect(cell.height).toBeCloseTo(band, 6);
      }
    } finally {
      view.finalize();
    }
  });
});