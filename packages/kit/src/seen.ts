// Whether a viewer can see a drawn item, for the probe's `snapshot({ seen: true })`.
//
// The gates count what a chart draws. A count is only worth something if what is counted is what a
// viewer sees, so an item that paints nothing (`transparent`), or that lies wholly under something
// the page draws that is not the kit's (`covered`), is reported as such and not counted as drawn.
// Something the kit draws over a chart (a floating zone, another component) is the dashboard's own
// layout, as in Tableau, and does not make an item covered.
//
// Transparent: the item's element (or the product of opacities up to the document) has opacity 0,
// display none on it or an ancestor, visibility other than visible, a text of font size 0, or a
// fill and a stroke that each are none, of alpha 0, of opacity 0 (a stroke also: of width 0). A
// text counts its tspans too. Read from computed style, so a style sheet counts as an attribute does.
//
// Covered: the item's box, cut to the frame its mark is clipped to, is hit-tested on a 3 × 3 grid
// with pointer events forced on everywhere (hit-testing skips `pointer-events: none`, which Vega
// sets on non-interactive marks). An item wholly outside that frame is not tested. A point is
// tested only where the item itself is hit: a point outside the viewport, clipped away, or outside
// a non-rectangular shape says nothing. At a tested point the item is covered when the topmost
// element above it that paints there is not attributed to the kit (inside a registered chart or
// component, or a dashboard, zone or zone box itself). An item is covered when at least one point
// was tested and every tested point is covered; with none tested its covering is not stated.

/**
 * Why a drawn item cannot be seen. "clipped" is said only of a map's mark judged by its label (see
 * `probe.ts`, `judgeByLabels`): the label lies wholly outside the chart.
 */
export type ProbeHidden = 'transparent' | 'covered' | 'clipped';

/** Fractions of an item's box where it is hit-tested, along each axis. */
const GRID = [1 / 6, 1 / 2, 5 / 6] as const;

/** Items hit-tested per read: past these an item's covering is not stated. */
const COVER_ITEMS = 20000;

/** The kit's layout elements: not attributed to any component, but the kit's own. */
const LAYOUT = '[data-rfm-dashboard], [data-rfm-zone], [data-rfm-zone-box]';

/** HTML elements that paint their whole box (their content is not text the page can be asked about). */
const REPLACED = new Set(['img', 'canvas', 'video', 'iframe', 'embed', 'object', 'input', 'textarea', 'select', 'button']);

/** SVG elements that paint by fill and stroke. */
const SHAPES = new Set(['path', 'rect', 'circle', 'ellipse', 'line', 'polyline', 'polygon', 'text', 'tspan', 'textpath', 'use']);

const TEXTS = new Set(['text', 'tspan', 'textpath']);

const FORCE_POINTER = '* { pointer-events: auto !important; }';

/** Says of drawn items whether they can be seen; `dispose` undoes what it changed on the page. */
export interface Seer {
  /** Why the element drawing an item cannot be seen; null when it can, or when that is not known. */
  hidden(node: unknown): ProbeHidden | null;
  dispose(): void;
}

/** A seer for the page, the kit's charts and components being the elements `roots`. */
export function openSeer(roots: readonly (Element | null)[]): Seer {
  return new PageSeer(roots.filter((r): r is Element => r !== null && r.isConnected));
}

class PageSeer implements Seer {
  private readonly opacities = new Map<Element, number>();
  private readonly style: HTMLStyleElement | null = null;
  private tried = 0;

  constructor(private readonly roots: readonly Element[]) {
    if (typeof document.elementsFromPoint === 'function') {
      this.style = document.createElement('style');
      this.style.textContent = FORCE_POINTER;
      (document.head ?? document.documentElement).append(this.style);
    }
  }

  dispose(): void {
    this.style?.remove();
  }

  hidden(node: unknown): ProbeHidden | null {
    if (!(node instanceof Element) || !node.isConnected) return null;
    if (!this.visible(node) || !this.inks(node)) return 'transparent';
    if (this.style === null || this.tried >= COVER_ITEMS) return null;
    this.tried++;
    return this.covered(node) ? 'covered' : null;
  }

  /** Product of opacities from the element up to the document; 0 under display none. */
  private opacity(el: Element): number {
    const known = this.opacities.get(el);
    if (known !== undefined) return known;
    const s = getComputedStyle(el);
    let o = s.display === 'none' ? 0 : number(s.opacity, 1);
    if (o > 0 && el.parentElement) o *= this.opacity(el.parentElement);
    this.opacities.set(el, o);
    return o;
  }

  private visible(el: Element): boolean {
    const v = getComputedStyle(el).visibility;
    return this.opacity(el) > 0 && (v === '' || v === 'visible');
  }

  /** Whether an SVG element (or a text's tspans) puts ink on the page by its fill or stroke. */
  private inks(el: Element): boolean {
    const tag = el.localName.toLowerCase();
    if (!(el instanceof SVGElement) || !SHAPES.has(tag)) return true;
    if (shapeInks(el)) return true;
    return TEXTS.has(tag) && [...el.querySelectorAll('tspan, textPath')].some((t) => this.visible(t) && shapeInks(t));
  }

  private covered(node: Element): boolean {
    const r = shownRect(node);
    if (!(r.width > 0) || !(r.height > 0)) return false;
    const at = (fx: number, fy: number): Point => this.point(node, r.left + fx * r.width, r.top + fy * r.height);
    // Most items are seen at their centre: one hit test.
    const centre = at(0.5, 0.5);
    if (centre === 'seen') return false;
    let tested = centre === 'covered' ? 1 : 0;
    for (const fy of GRID) {
      for (const fx of GRID) {
        if (fx === 0.5 && fy === 0.5) continue;
        const p = at(fx, fy);
        if (p === 'seen') return false;
        if (p === 'covered') tested++;
      }
    }
    return tested > 0;
  }

  /** At one point: the item is seen, covered by an element not the kit's, or the point says nothing. */
  private point(node: Element, x: number, y: number): Point {
    if (x < 0 || y < 0 || x >= window.innerWidth || y >= window.innerHeight) return 'untested';
    const stack = document.elementsFromPoint(x, y);
    const at = stack.findIndex((e) => e === node || node.contains(e));
    if (at < 0) return 'untested';
    for (const above of stack.slice(0, at)) {
      if (!this.paintsAt(above, x, y)) continue;
      return this.attributed(above) ? 'seen' : 'covered';
    }
    return 'seen';
  }

  private attributed(el: Element): boolean {
    return el.matches(LAYOUT) || this.roots.some((root) => root.contains(el));
  }

  /** Whether an element hit at (x, y) paints there. */
  private paintsAt(el: Element, x: number, y: number): boolean {
    if (!this.visible(el)) return false;
    const tag = el.localName.toLowerCase();
    if (el instanceof SVGElement && tag !== 'svg') return tag === 'image' || (SHAPES.has(tag) && shapeInks(el));
    if (REPLACED.has(tag)) return true;
    const s = getComputedStyle(el);
    if (alpha(s.backgroundColor, 0) > 0 || (s.backgroundImage !== '' && s.backgroundImage !== 'none')) return true;
    if (alpha(s.color, 1) === 0 || number(s.fontSize, 1) <= 0) return false;
    // Its own text, where a glyph box of it holds the point.
    for (const child of el.childNodes) {
      if (child.nodeType !== Node.TEXT_NODE || (child.textContent ?? '').trim() === '') continue;
      const range = document.createRange();
      range.selectNodeContents(child);
      for (const box of range.getClientRects()) {
        if (x >= box.left && x <= box.right && y >= box.top && y <= box.bottom) return true;
      }
    }
    return false;
  }
}

type Point = 'seen' | 'covered' | 'untested';

/**
 * An element's box on the page, cut to the rectangle that clips its mark (Vega's: from the origin of
 * the clipped element). Wholly outside it, the width or the height is negative.
 */
function shownRect(node: Element): { left: number; top: number; width: number; height: number } {
  const r = node.getBoundingClientRect();
  const clipped = node.closest('[clip-path]');
  const id = /#([^")]+)/.exec(clipped?.getAttribute('clip-path') ?? '')?.[1];
  const frame = id === undefined ? null : document.getElementById(id)?.querySelector('rect');
  const at = frame && clipped instanceof SVGGraphicsElement ? clipped.getScreenCTM() : null;
  if (!frame || !at) return r;
  const [left, top] = [Math.max(r.left, at.e), Math.max(r.top, at.f)];
  const right = Math.min(r.right, at.e + at.a * Number(frame.getAttribute('width')));
  const bottom = Math.min(r.bottom, at.f + at.d * Number(frame.getAttribute('height')));
  return { left, top, width: right - left, height: bottom - top };
}

/** Whether a shape's own fill or stroke shows (opacity and visibility aside). */
function shapeInks(el: Element): boolean {
  const s = getComputedStyle(el);
  if (TEXTS.has(el.localName.toLowerCase()) && number(s.fontSize, 1) <= 0) return false;
  const fill = alpha(s.fill, 1) * number(s.fillOpacity, 1);
  const stroke = alpha(s.stroke, 0) * number(s.strokeOpacity, 1) * (number(s.strokeWidth, 1) > 0 ? 1 : 0);
  return fill > 0 || stroke > 0;
}

/** The alpha of a computed paint or colour; `unset` when the style does not say (an environment without it). */
function alpha(paint: string | undefined, unset: number): number {
  const p = (paint ?? '').trim().toLowerCase();
  if (p === '') return unset;
  if (p === 'none' || p === 'transparent') return 0;
  const m = /^rgba?\((.*)\)$/.exec(p);
  if (!m) return 1;
  const parts = (m[1] ?? '').split(/[\s,/]+/).filter((x) => x !== '');
  const a = parts[3];
  if (a === undefined) return 1;
  return a.endsWith('%') ? number(a.slice(0, -1), 100) / 100 : number(a, 1);
}

function number(value: string | undefined, unset: number): number {
  if (value === undefined || value.trim() === '') return unset;
  const n = Number.parseFloat(value);
  return Number.isFinite(n) ? n : unset;
}
