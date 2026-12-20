import { parseGeography, type MapGeography } from './compile.js';

/** The text of one outline file, as an app imports it on demand (`import('./regions/840.json?raw')`). */
export type GeographyFile = () => Promise<string>;

/** The outlines the given area ids join to, loaded on demand. */
export type AreaLoader = (ids: readonly string[]) => Promise<readonly MapGeography[]>;

/**
 * Loads only the outline files a query's area ids need: an area id's country prefix (the part
 * before its first `-`, `US` in `US-TX`) names its files in `index`, and `files` loads each once.
 * The files are the app's own, served from its origin: nothing is fetched from another host.
 */
export function areaLoader(files: Readonly<Record<string, GeographyFile>>, index: Readonly<Record<string, readonly string[]>>): AreaLoader {
  const loaded = new Map<string, Promise<MapGeography>>();
  return async (ids) => {
    const wanted = new Set<string>();
    for (const id of ids) {
      const cut = id.indexOf('-');
      if (cut <= 0) continue;
      for (const file of index[id.slice(0, cut)] ?? []) if (files[file]) wanted.add(file);
    }
    return Promise.all(
      [...wanted].sort().map((file) => {
        let geography = loaded.get(file);
        if (geography === undefined) {
          geography = (files[file] as GeographyFile)().then(parseGeography);
          loaded.set(file, geography);
          geography.catch(() => loaded.delete(file));
        }
        return geography;
      }),
    );
  };
}
