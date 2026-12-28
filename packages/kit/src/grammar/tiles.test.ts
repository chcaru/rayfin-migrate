import { describe, expect, it } from 'vitest';
import { tilesOf } from './tiles.js';

describe('tile layout', () => {
  it('puts the largest tile at the top left and cuts across the longer side, independent of row order', () => {
    const expected = [[0, 0.5, 0, 1], [0.5, 1, 0, 0.6], [0.5, 1, 0.6, 1]];
    expect(tilesOf([5, 3, 2], 400, 300)).toEqual(expected);
    expect(tilesOf([2, 5, 3], 400, 300)).toEqual([expected[2], expected[0], expected[1]]);
    expect(tilesOf([3, 3, 2, 2], 400, 300)[0]).toEqual([0, 0.6, 0, 0.5]);
    expect(tilesOf([3, 2, 2, 1], 400, 300)[0]).toEqual([0, 0.375, 0, 1]);
  });

  it('makes disjoint areas proportional to their sizes and fills the pane', () => {
    const lists = [
      [5, 3, 2], [1, 20, 100, 2, 9], [0.125, 0.25, 0.5, 1],
      [Number.MAX_VALUE, Number.MAX_VALUE / 2, Number.MAX_VALUE / 4],
      Array.from({ length: 40 }, (_, i) => 1 + ((17 * i) % 67)),
    ];
    for (const [width, height] of [[400, 300], [50, 200]] as const) {
      for (const sizes of lists) {
        const max = Math.max(...sizes);
        const sum = sizes.reduce((s, n) => s + n / max, 0);
        const tiles = tilesOf(sizes, width, height);
        let covered = 0;
        tiles.forEach((tile, i) => {
          if (!tile) throw new Error(`no tile for row ${i}`);
          const [left, right, top, bottom] = tile;
          expect(Math.min(left, top)).toBeGreaterThanOrEqual(0);
          expect(Math.max(right, bottom)).toBeLessThanOrEqual(1);
          expect(right).toBeGreaterThan(left);
          expect(bottom).toBeGreaterThan(top);
          const area = (right - left) * (bottom - top);
          expect(area).toBeCloseTo((sizes[i]! / max) / sum, 12);
          covered += area;
          for (const other of tiles.slice(0, i)) {
            if (!other) throw new Error('missing tile');
            const [l, r, t, b] = other;
            expect(left < r && l < right && top < b && t < bottom).toBe(false);
          }
        });
        expect(covered).toBeCloseTo(1, 12);
      }
    }
  });

  it('omits invalid sizes, handles zero or one tile, and preserves the order of ties', () => {
    expect(tilesOf([null, 0, -2, NaN, Infinity, undefined, '4'], 400, 300)).toEqual(Array(7).fill(null));
    expect(tilesOf([], 400, 300)).toEqual([]);
    expect(tilesOf([1], 400, 300)).toEqual([[0, 1, 0, 1]]);
    const equal = tilesOf([1, 1, 1, 1], 400, 300);
    const positions = equal.map((tile) => {
      if (!tile) throw new Error('missing tile for tied size');
      return [tile[0], tile[2]] as const;
    });
    expect(positions[0]).toEqual([0, 0]);
    expect(positions).toEqual([...positions].sort(([x, y], [u, v]) => x - u || y - v));
  });
});
