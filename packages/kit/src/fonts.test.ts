import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { DEFAULT_FAMILY, fontStack } from './fonts.js';
import { TEXT_DEFAULTS } from './text.js';

const FONTS = join(import.meta.dirname, '..', 'fonts');

interface Faces {
  typefaces: Record<string, { name: string; licence: string; licenceFile: string; source: string }>;
  subsets: Record<string, string>;
  faces: { family: string; typeface: string; fileWeight: number; always: boolean; evidence: string }[];
}

const faces = JSON.parse(readFileSync(join(FONTS, 'faces.json'), 'utf8')) as Faces;

describe('the font table', () => {
  it('names a bundlable licence and a source for every typeface, with the licence text beside it', () => {
    for (const typeface of Object.values(faces.typefaces)) {
      expect(['OFL-1.1', 'Apache-2.0']).toContain(typeface.licence);
      expect(typeface.source).toMatch(/^https:\/\//);
      expect(readFileSync(join(FONTS, typeface.licenceFile), 'utf8')).toContain('SIL Open Font License, Version 1.1');
    }
  });

  it('has the files of every face in every subset, and says what each substitute rests on', () => {
    for (const face of faces.faces) {
      expect(faces.typefaces[face.typeface]).toBeDefined();
      expect(face.evidence).not.toBe('');
      for (const subset of Object.keys(faces.subsets)) {
        expect(existsSync(join(FONTS, `${face.typeface}-${subset}-${face.fileWeight}-normal.woff2`)), `${face.family} ${subset}`).toBe(true);
      }
    }
  });

  it("draws Tableau's families with weights that rise as their names do", () => {
    const order = ['Tableau Light', 'Tableau Book', 'Tableau Medium', 'Tableau Semibold', 'Tableau Bold'];
    const weights = order.map((family) => faces.faces.find((f) => f.family === family)?.fileWeight ?? NaN);
    expect(weights).toEqual([...weights].sort((a, b) => a - b));
    expect(new Set(weights).size).toBe(order.length);
  });

  it('always declares the families the library falls back to', () => {
    const always = new Set(faces.faces.filter((f) => f.always).map((f) => f.family));
    for (const family of [DEFAULT_FAMILY, ...Object.values(TEXT_DEFAULTS).map((s) => s.fontFamily)]) expect(always).toContain(family);
  });
});

describe('fontStack', () => {
  it("ends every stack in a generic family, never the browser's default", () => {
    expect(fontStack(null)).toBe('"Tableau Book", sans-serif');
    expect(fontStack('Arial')).toBe('Arial, sans-serif');
    expect(fontStack('Trebuchet MS')).toBe('"Trebuchet MS", sans-serif');
    expect(fontStack('Georgia')).toBe('Georgia, serif');
    expect(fontStack('Courier New')).toBe('"Courier New", monospace');
  });
});
