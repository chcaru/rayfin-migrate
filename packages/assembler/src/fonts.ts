// The app's fonts: `theme/fonts.css` and the files it names, from the component library's font
// table (`packages/kit/fonts/faces.json`). Each family Tableau names is declared once, under its own
// name and at normal weight, as Tableau serves it; see the table for what stands in for each.

import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

/** Reads a file of the library's font folder by name. */
export type FontReader = (file: string) => Buffer;

interface Typeface {
  readonly name: string;
  readonly licence: string;
  readonly licenceFile: string;
}

interface Face {
  readonly family: string;
  readonly typeface: string;
  readonly fileWeight: number;
  /** Declared in every app, because the library's defaults name it. */
  readonly always: boolean;
}

interface FaceTable {
  readonly typefaces: Readonly<Record<string, Typeface>>;
  readonly subsets: Readonly<Record<string, string>>;
  readonly faces: readonly Face[];
}

/** The library's font folder, beside the assembler in this repository (the same from `src/` and `dist/`). */
export function libraryFonts(): FontReader {
  const root = new URL('../../kit/fonts/', import.meta.url);
  return (file) => readFileSync(fileURLToPath(new URL(file, root)));
}

/** The library's outline folder (`packages/kit/geo`), beside the assembler as the fonts are. */
export function libraryGeography(): FontReader {
  const root = new URL('../../kit/geo/', import.meta.url);
  return (file) => readFileSync(fileURLToPath(new URL(file, root)));
}

/** The licence of the outlines, copied beside them into the app. */
export const GEOGRAPHY_LICENCE = 'LICENSE-natural-earth.md';
/** The licence of the US Census Bureau's outlines (counties, metro areas), copied beside them into an app that loads one. */
export const US_CENSUS_LICENCE = 'LICENSE-us-census.md';
/** Whether an outline file is the US Census Bureau's ({@link US_CENSUS_LICENCE}). */
export function isUsCensusOutline(file: string): boolean {
  return file.startsWith('counties/') || file.startsWith('metros/');
}
/** Where the stylesheet and its files go, under the frontend's `src/`. */
export const THEME = 'theme';

/**
 * The stylesheet and the files it names, by path under `src/theme/`. A face is declared when the
 * library's defaults use it or the app names its family (`families`).
 */
export function themeFonts(read: FontReader, families: ReadonlySet<string>): Map<string, string | Buffer> {
  const table = JSON.parse(read('faces.json').toString('utf8')) as FaceTable;
  const faces = table.faces.filter((face) => face.always || families.has(face.family.toLowerCase()));
  const files = new Map<string, string | Buffer>();
  const rules: string[] = [];
  for (const face of faces) {
    for (const [subset, range] of Object.entries(table.subsets)) {
      const file = `fonts/${face.typeface}-${subset}-${face.fileWeight}-normal.woff2`;
      if (!files.has(file)) files.set(file, read(file.slice('fonts/'.length)));
      rules.push(`@font-face {
  font-family: '${face.family}';
  font-weight: normal;
  font-display: swap;
  src: url('./${file}') format('woff2');
  unicode-range: ${range};
}`);
    }
  }
  const notices: string[] = [];
  for (const id of [...new Set(faces.map((face) => face.typeface))]) {
    const typeface = table.typefaces[id];
    if (typeface === undefined) throw new Error(`the font table has no typeface ${id}`);
    files.set(`fonts/${typeface.licenceFile}`, read(typeface.licenceFile));
    notices.push(` * ${typeface.name}: ${typeface.licence}, see fonts/${typeface.licenceFile}.`);
  }
  const header = `/*!
 * The fonts Tableau names, each declared under its own name. Faces standing in for them:
${notices.join('\n')}
 */`;
  files.set('fonts.css', `${header}\n\n${rules.join('\n\n')}\n`);
  return files;
}

/** Every font family the input names, lowercased. */
export function namedFamilies(input: unknown): Set<string> {
  const out = new Set<string>();
  const visit = (value: unknown): void => {
    if (Array.isArray(value)) {
      for (const item of value) visit(item);
    } else if (value !== null && typeof value === 'object') {
      for (const [key, item] of Object.entries(value)) {
        if (key === 'fontFamily' && typeof item === 'string') out.add(item.toLowerCase());
        else visit(item);
      }
    }
  };
  visit(input);
  return out;
}
