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
