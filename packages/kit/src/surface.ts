import type { View } from 'vega';

/**
 * Where a view's scenegraph coordinates start on its surface (the SVG it draws into): Vega's
 * renderer translates the scene by the view's padding as well as by `view.origin()`, which leaves
 * the padding out.
 */
export function surfaceOrigin(view: View): [number, number] {
  const [x, y] = view.origin();
  const padding = view.padding();
  return typeof padding === 'number' ? [x + padding, y + padding] : [x + (padding.left ?? 0), y + (padding.top ?? 0)];
}

type Box = { x1: number; y1: number; x2: number; y2: number };

/**
 * A mark's box as its pane shows it: cut to the frame of the mark's group when that frame clips the
 * mark. A box outside the frame, or one that only touches it, stays whole: no part of it is shown.
 */
export function shownBox(mark: { clip?: unknown; group?: { width?: number; height?: number } }, box: Box | undefined): Box | undefined {
  const { width, height } = mark.group ?? {};
  if (!box || mark.clip !== true || width === undefined || height === undefined) return box;
  const shown = { x1: Math.max(box.x1, 0), y1: Math.max(box.y1, 0), x2: Math.min(box.x2, width), y2: Math.min(box.y2, height) };
  return shown.x1 < shown.x2 && shown.y1 < shown.y2 ? shown : box;
}
