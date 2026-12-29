/** A tile's edges, each as a share of the pane from its top left: left, right, top, bottom. */
export type Tile = readonly [number, number, number, number];

/** Whether a row of this size has a tile. */
export const hasTile = (size: unknown): size is number => typeof size === 'number' && size > 0 && size < Infinity;

/**
 * The tile of each size, the largest at the top left: its area is the size's share of their sum. A group of
 * tiles is cut where its two sides come nearest to equal, across the longer side of its room. A size that is
 * not a finite number above zero has no tile.
 */
export function tilesOf(sizes: readonly unknown[], width: number, height: number): (Tile | null)[] {
  const tiles: (Tile | null)[] = sizes.map(() => null);
  const drawn = sizes
    .flatMap((size, row) => (hasTile(size) ? [{ size, row }] : []))
    .sort((a, b) => b.size - a.size || a.row - b.row);
  const place = (group: typeof drawn, [left, right, top, bottom]: Tile): void => {
    const [first, ...rest] = group;
    if (!first) return;
    if (rest.length === 0) {
      tiles[first.row] = [left, right, top, bottom];
      return;
    }
    const scale = first.size <= Number.MAX_VALUE / 2 / group.length ? 1 : first.size;
    const total = group.reduce((sum, t) => sum + t.size / scale, 0);
    let cut = 1;
    let side = first.size / scale;
    for (const { size } of rest.slice(0, -1)) {
      const next = side + size / scale;
      if (Math.abs(total - 2 * next) >= Math.abs(total - 2 * side)) break;
      side = next;
      cut += 1;
    }
    const share = side / total;
    const across = (right - left) * width >= (bottom - top) * height;
    const edge = across ? left + (right - left) * share : top + (bottom - top) * share;
    place(group.slice(0, cut), across ? [left, edge, top, bottom] : [left, right, top, edge]);
    place(group.slice(cut), across ? [edge, right, top, bottom] : [left, right, edge, bottom]);
  };
  place(drawn, [0, 1, 0, 1]);
  return tiles;
}
