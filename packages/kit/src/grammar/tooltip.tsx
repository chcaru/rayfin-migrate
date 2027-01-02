/**
 * A chart's tooltip: the layer's tooltip text for the row under the pointer (or the focused mark),
 * in the styles its template sets, drawn as React elements in a box over the page. Styles are set
 * through the DOM's style properties, never as markup, so the app's content security policy holds.
 */

import type { CSSProperties, ReactElement } from 'react';
import { flushSync } from 'react-dom';
import { createRoot } from 'react-dom/client';
import type { View } from 'vega';
import { LAYER_MARK } from '../probe.js';
import { shownBox, surfaceOrigin } from '../surface.js';
import { StyledLines, type StyledLine } from '../text.js';
import { DATASET, ROW_FIELD, type CompiledGrammar } from './compile.js';
import { renderLines } from './template.js';
import { isTotalRow } from './totals.js';

/** A tooltip to show: its lines, and the viewport point it sits beside. */
export interface TooltipState {
  readonly lines: readonly StyledLine[];
  readonly x: number;
  readonly y: number;
}

const LAYER_NAME = new RegExp(`^${LAYER_MARK}(\\d+)_`);
/** Distance from the pointer or the mark, in pixels. */
const OFFSET = 12;

/** The layer a Vega mark draws, from its name; `null` for a mark that is not a layer's. */
export function layerOfMark(name: string | undefined): number | null {
  const m = name === undefined ? null : LAYER_NAME.exec(name);
  return m ? Number(m[1]) : null;
}

/** The lines of layer `layer`'s tooltip for row `row`; `null` when it has none. */
export function tooltipLines(c: CompiledGrammar, layer: number, row: number): StyledLine[] | null {
  const template = c.tooltips[layer];
  const data = c.data[DATASET][row];
  if (!template || !data) return null;
  return renderLines(template, data);
}

/**
 * The hit path's nearest drawn point and points within half a pixel of it (all corners for a polygon);
 * `null` for another mark. Measure along the axis of the one shelf whose innermost field is a
 * dimension if the path moves along it. Vega's hit item is always the path's first.
 */
export function pathRows(c: CompiledGrammar, view: View, event: MouseEvent, item: unknown): number[] | null {
  const path = (item as { mark?: SgMark } | null)?.mark;
  if (path?.marktype !== 'line' && path?.marktype !== 'area') return null;
  const box = view.container()?.querySelector('svg')?.getBoundingClientRect();
  let [x, y] = surfaceOrigin(view);
  for (let g = path.group; g; g = g.mark?.group) [x, y] = [x + (g.x ?? 0), y + (g.y ?? 0)];
  const [alongX, alongY] = [c.structure.columns, c.structure.rows].map((shelf) => shelf.at(-1)?.role === 'dimension');
  const points = (path.items ?? []).flatMap((p) => {
    const row = p.datum?.[ROW_FIELD];
    const dx = Math.floor(event.clientX) - (box?.left ?? 0) - x - (p.x ?? NaN);
    const dy = Math.floor(event.clientY) - (box?.top ?? 0) - y - (p.y ?? NaN);
    const along = alongX ? dx : dy;
    return typeof row === 'number' && p.defined !== false ? [{ row, along, dx, dy }] : [];
  });
  const movesAlong = alongX !== alongY && points.some((p) => p.along !== points[0]?.along);
  const distance = (p: typeof points[number], q = { along: 0, dx: 0, dy: 0 }): number => movesAlong ? Math.abs(p.along - q.along) : Math.hypot(p.dx - q.dx, p.dy - q.dy);
  const nearest = points.reduce<typeof points[number] | undefined>((best, p) => distance(p) < (best ? distance(best) : Infinity) ? p : best, undefined);
  return !nearest ? [] : (c.structure.layers[layerOfMark(path.name) ?? -1]?.mark === 'polygon' ? points : [nearest, ...points.filter((p) => p !== nearest && distance(p, nearest) < 0.5)]).map((p) => p.row);
}

/** The tooltip of the scenegraph item under the pointer, beside the pointer. */
export function pointerTooltip(c: CompiledGrammar, event: MouseEvent, item: unknown, drawn?: number): TooltipState | null {
  const i = item as { mark?: { name?: string }; datum?: Record<string, unknown> } | null;
  const layer = layerOfMark(i?.mark?.name);
  const row = drawn ?? i?.datum?.[ROW_FIELD];
  if (layer === null || typeof row !== 'number') return null;
  const lines = tooltipLines(c, layer, row);
  return lines ? { lines, x: event.clientX + OFFSET, y: event.clientY + OFFSET } : null;
}

interface SgItem {
  mark?: SgMark;
  defined?: boolean;
  x?: number;
  y?: number;
  width?: number;
  height?: number;
  bounds?: { x1: number; y1: number; x2: number; y2: number };
  datum?: Record<string, unknown>;
  items?: SgMark[];
}
interface SgMark {
  group?: SgItem;
  clip?: boolean;
  marktype: string;
  name?: string;
  items?: SgItem[];
}
type Bounds = NonNullable<SgItem['bounds']>;

/**
 * Each row a layer mark draws, with the union of its items' bounds, in drawing order. A label drawn
 * as styled runs draws one item per run, all of one row; any other mark draws one item per row.
 */
function rowsOfMark(mark: SgMark): Map<number, Bounds | undefined> {
  const rows = new Map<number, Bounds | undefined>();
  for (const item of mark.items ?? []) {
    const row = item.datum?.[ROW_FIELD];
    if (typeof row !== 'number') continue;
    const a = rows.get(row);
    const b = item.bounds;
    rows.set(row, a && b ? { x1: Math.min(a.x1, b.x1), y1: Math.min(a.y1, b.y1), x2: Math.max(a.x2, b.x2), y2: Math.max(a.y2, b.y2) } : (a ?? b));
  }
  return rows;
}

/**
 * The tooltip of the first layer mark drawing row `row` that has one, beside the mark: what a
 * keyboard user sees on focusing it. `svg` is the element the view draws into.
 */
export function focusTooltip(c: CompiledGrammar, view: View, svg: Element, row: number): TooltipState | null {
  const [ox, oy] = surfaceOrigin(view);
  const box = svg.getBoundingClientRect();
  let found: TooltipState | null = null;
  const visit = (mark: SgMark, dx: number, dy: number): void => {
    if (found) return;
    const layer = layerOfMark(mark.name);
    if (mark.marktype !== 'group') {
      const b = layer === null ? undefined : rowsOfMark(mark).get(row);
      const lines = layer === null || !b ? null : tooltipLines(c, layer, row);
      if (lines && b) found = { lines, x: box.left + dx + b.x2 + OFFSET, y: box.top + dy + b.y1 };
      return;
    }
    for (const item of mark.items ?? []) {
      if (found) return;
      for (const child of item.items ?? []) visit(child, dx + (item.x ?? 0), dy + (item.y ?? 0));
    }
  };
  visit((view.scenegraph() as unknown as { root: SgMark }).root, ox, oy);
  return found;
}

/**
 * A mark the view drew, for the evidence reader: its layer, its row's values by field (the chart's
 * own fields, not the library's), the index of its tooltip among those drawn (`null` when it has
 * none), and the centre of the part its pane shows ({@link shownBox}) in the view's surface, in CSS
 * pixels from the surface's corner. A map's marks may also state a point's radius in CSS pixels
 * without its stroke (`r`, symbols only) and the latitude and longitude it was placed at (`lat`,
 * `lon`, points only).
 */
export interface DrawnMark {
  readonly layer: number;
  readonly values: Readonly<Record<string, unknown>>;
  readonly tooltip: number | null;
  readonly x: number;
  readonly y: number;
  readonly r?: number;
  readonly lat?: number;
  readonly lon?: number;
}

/** The marks reported per chart at most: beyond, the list says it is incomplete. */
export const DRAWN_MARKS_CAP = 5000;

/**
 * Why a chart that has a tooltip renderer drew no tooltip: `notDrawn` (the chart has not drawn, or
 * failed to), `noMarks` (it drew no mark of a layer), `noTemplate` (no layer it drew has a tooltip
 * template), `blank` (a template renders no text on any mark drawn).
 */
export type DrawnTooltipsEmpty = 'notDrawn' | 'noMarks' | 'noTemplate' | 'blank';

/** The reason for an empty tooltip list, from what the drawing saw; `undefined` when some mark has one. */
export function emptyReason(rows: number, marks: number, templated: boolean): DrawnTooltipsEmpty | undefined {
  if (rows > 0) return undefined;
  if (marks === 0) return 'noMarks';
  return templated ? 'blank' : 'noTemplate';
}

/** A row's values by field, without the library's own fields (`__rfm_…`). */
function ownValues(row: Readonly<Record<string, unknown>> | undefined): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(row ?? {})) if (!k.startsWith('__rfm')) out[k] = v instanceof Date ? v.toISOString() : v;
  return out;
}

/**
 * Draws every distinct tooltip of the marks the view drew into `into`, each in its own
 * {@link TooltipBox}, for the probe's evidence reader. Returns how many marks have a tooltip, each
 * mark drawn with the tooltip a pointer on it shows ({@link DrawnMark}, one per layer and row, at
 * most {@link DRAWN_MARKS_CAP}), why none has one when none does, and the cleanup that unmounts them.
 */
export function drawAllTooltips(
  c: CompiledGrammar,
  view: View,
  into: HTMLElement,
): { rows: number; marks: DrawnMark[]; marksComplete: boolean; empty?: DrawnTooltipsEmpty; dispose: () => void } {
  const distinct = new Map<string, { index: number; lines: StyledLine[] }>();
  const marks: DrawnMark[] = [];
  const drawn = new Set<string>();
  let marksComplete = true;
  let rows = 0;
  let seen = 0;
  let templated = false;
  const visit = (mark: SgMark, dx: number, dy: number): void => {
    const layer = layerOfMark(mark.name);
    if (mark.marktype !== 'group') {
      if (layer === null) return;
      for (const [row, box] of rowsOfMark(mark)) {
        const b = shownBox(mark, box);
        // Tableau's hovers reach total cells too ("Region: All"), so a total's tooltip is drawn; its mark is
        // not listed, its values being the total's sentinel and no mark Tableau records.
        const total = isTotalRow(c.data[DATASET][row] ?? {});
        seen += 1;
        templated ||= !!c.tooltips[layer];
        const lines = tooltipLines(c, layer, row);
        let tooltip: number | null = null;
        if (lines?.some((l) => l.runs.some((r) => r.text !== ''))) {
          rows += 1;
          const key = JSON.stringify(lines);
          const known = distinct.get(key) ?? { index: distinct.size, lines };
          distinct.set(key, known);
          tooltip = known.index;
        }
        if (b && !total && !drawn.has(`${layer}:${row}`)) {
          drawn.add(`${layer}:${row}`);
          if (marks.length < DRAWN_MARKS_CAP) {
            marks.push({ layer, values: ownValues(c.data[DATASET][row]), tooltip, x: dx + (b.x1 + b.x2) / 2, y: dy + (b.y1 + b.y2) / 2 });
          } else marksComplete = false;
        }
      }
      return;
    }
    for (const item of mark.items ?? []) for (const child of item.items ?? []) visit(child, dx + (item.x ?? 0), dy + (item.y ?? 0));
  };
  const [ox, oy] = surfaceOrigin(view);
  visit((view.scenegraph() as unknown as { root: SgMark }).root, ox, oy);
  const root = createRoot(into);
  flushSync(() =>
    root.render(
      <>
        {[...distinct.values()].map(({ lines }, i) => (
          <TooltipBox key={i} id={`rfm-evidence-tooltip-${i}`} tooltip={{ lines, x: 0, y: 0 }} />
        ))}
      </>,
    ),
  );
  const empty = emptyReason(rows, seen, templated);
  return { rows, marks, marksComplete, ...(empty ? { empty } : {}), dispose: () => root.unmount() };
}

/**
 * The box a tooltip is drawn in, above the page: a white panel with a light border. The workbook does
 * not describe Tableau's frame; this one is the library's. `style` replaces parts of its own, such as
 * its place.
 */
export function TooltipBox({ id, tooltip, style }: { id: string; tooltip: TooltipState; style?: CSSProperties | undefined }): ReactElement {
  return (
    <div
      id={id}
      role="tooltip"
      data-rfm-tooltip=""
      style={{
        position: 'fixed',
        left: tooltip.x,
        top: tooltip.y,
        zIndex: 1000,
        pointerEvents: 'none',
        background: '#ffffff',
        border: '1px solid #d4d4d4',
        boxShadow: '0 1px 3px rgba(0, 0, 0, 0.2)',
        padding: '6px 8px',
        whiteSpace: 'pre',
        ...style,
      }}
    >
      <StyledLines lines={tooltip.lines} />
    </div>
  );
}
