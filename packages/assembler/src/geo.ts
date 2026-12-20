// The outline files a filled map loads on demand (experimental maps, `docs/spikes/maps.md`): the
// region outlines of every country an area id can name, each a chunk of its own that the app
// fetches from its own origin only when the query's area ids need it.

import { doc, Imports, key, str } from './code.js';
import type { AppInput, MapCredit, MapSpec, MarkTextPart } from './input.js';

const KIT = '@rayfin-migrate/kit';

/** Where the loader goes, under the frontend's `src/`. */
export const REGIONS_MODULE = 'geo/regions';

/** The name the loader is exported under. */
export const REGIONS_EXPORT = 'loadRegions';

/** The library's credit constant of each bundled data source a map's credits name. */
export const MAP_CREDITS: Readonly<Record<MapCredit, string>> = { geonames: 'GEONAMES_CREDIT' };

/** Whether the map draws filled areas: as its one kind, or in one of its layers. */
export function drawsFilled(map: MapSpec): boolean {
  return map.layers === undefined ? map.kind === 'filled' : map.layers.some((l) => l.kind === 'filled');
}

/** The outline files the map's filled areas are drawn from, over its layers when it has several. */
export function filledAreas(map: MapSpec): string[] {
  if (map.layers === undefined) return map.kind === 'filled' ? [...(map.areas ?? [])] : [];
  return [...new Set(map.layers.filter((l) => l.kind === 'filled').flatMap((l) => l.areas ?? []))];
}

/**
 * One layer's tooltip on a map of several layers. Every pane of such a worksheet holds the same
 * tooltip text, and Tableau shows each line only on the layers that carry one of the line's fields:
 * the state layer of a state and city map shows its state line alone. Lines of text and parameters
 * only stay, since a parameter has the same value on every layer. Returns the parts unchanged when
 * every line stays.
 */
export function layerTooltipText(parts: readonly MarkTextPart[], onLayer: (field: string) => boolean): readonly MarkTextPart[] {
  const lines: MarkTextPart[][] = [[]];
  const breaks: MarkTextPart[] = [];
  for (const part of parts) {
    if (part.kind === 'field' || part.kind === 'parameter') {
      lines[lines.length - 1]?.push(part);
      continue;
    }
    part.text.split('\n').forEach((piece, i) => {
      if (i > 0) {
        breaks.push({ ...part, text: '\n' });
        lines.push([]);
      }
      if (piece !== '') lines[lines.length - 1]?.push({ ...part, text: piece });
    });
  }
  const shown = (line: readonly MarkTextPart[]): boolean => {
    const fields = line.filter((p) => p.kind === 'field');
    return fields.length === 0 || fields.some((p) => onLayer(p.field));
  };
  if (lines.every(shown)) return parts;
  const out: MarkTextPart[] = [];
  let last: number | undefined;
  lines.forEach((line, i) => {
    if (!shown(line)) return;
    const brk = last === undefined ? undefined : breaks[last];
    if (brk !== undefined) out.push(brk);
    out.push(...line);
    last = i;
  });
  return out;
}

/** The region files by area-id prefix, over every drawn filled map of the app; empty when none loads regions. */
export function regionIndex(input: AppInput, drawn: (sheet: string) => boolean): Map<string, string[]> {
  const index = new Map<string, Set<string>>();
  for (const sheet of input.sheets) {
    const map = sheet.chart?.map;
    if (map === undefined || !drawsFilled(map) || !drawn(sheet.id)) continue;
    for (const [prefix, files] of Object.entries(map.regions ?? {})) {
      const known = index.get(prefix) ?? new Set<string>();
      for (const file of files) known.add(file);
      index.set(prefix, known);
    }
  }
  return new Map([...index.entries()].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([k, v]) => [k, [...v].sort()]));
}

/** The loader module: one dynamic import per file, so that the bundler splits each into a chunk of its own. */
export function regionsModule(index: ReadonlyMap<string, readonly string[]>): string {
  const files = [...new Set([...index.values()].flat())].sort();
  const imports = new Imports().value(KIT, 'areaLoader');
  const loaders = files.map((f) => `  ${str(f)}: () => import(${str(`./${f}?raw`)}).then((m: { default: string }) => m.default),`);
  const prefixes = [...index.entries()].map(([p, fs]) => `  ${key(p)}: [${fs.map(str).join(', ')}],`);
  return `${imports.toString()}

${doc('Region outlines (Natural Earth, public domain: see `LICENSE-natural-earth.md`), loaded on demand by the country prefix of the area ids a filled map\'s query returns.')}
export const ${REGIONS_EXPORT} = areaLoader(
  {
${loaders.join('\n')}
  },
  {
${prefixes.join('\n')}
  },
);
`;
}
