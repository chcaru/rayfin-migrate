// The library's version contract (scripts/surface.mjs): what generated code may rely on, and a
// check that fails when a change to it is not matched by the version it needs.
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import {
  KIT_ROOT,
  bumpOf,
  classify,
  compareVersions,
  kitImports,
  memberName,
  packageVersion,
  readSurfaceFile,
  requiredVersion,
  surface,
  type Surface,
} from '../scripts/surface.mjs';

const REPO = join(KIT_ROOT, '..', '..');

function sources(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name !== 'node_modules' && entry.name !== 'dist' && entry.name !== '__tests__') out.push(...sources(path));
    } else if (/\.tsx?$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name)) {
      out.push(path);
    }
  }
  return out.sort();
}

/** Every library name the assembler can write into an app, and every one the golden app imports. */
function namesGeneratedCodeUses(): Map<string, string> {
  const used = new Map<string, string>();
  const note = (name: string, file: string): void => {
    if (!used.has(name)) used.set(name, file.slice(REPO.length + 1).replaceAll('\\', '/'));
  };
  const registered = /\.(?:value|type)\(\s*(?:KIT|'@rayfin-migrate\/kit')\s*,([^)]*)\)/g;
  for (const file of sources(join(REPO, 'packages', 'assembler', 'src'))) {
    const text = readFileSync(file, 'utf8');
    for (const match of text.matchAll(registered)) {
      for (const name of (match[1] ?? '').matchAll(/'([A-Za-z_$][\w$]*)'/g)) {
        if (name[1] !== undefined) note(name[1], file);
      }
    }
    for (const name of kitImports(text)) note(name, file);
  }
  for (const file of sources(join(REPO, 'examples', 'generated-app', 'packages', 'frontend', 'src'))) {
    for (const name of kitImports(readFileSync(file, 'utf8'))) note(name, file);
  }
  return used;
}

const card = (members: Record<string, { type: string; optional?: boolean }>): Surface => ({
  '.': {
    ValueCard: { kind: 'function', signatures: ['(props: ValueCardProps) => ReactElement'] },
    ValueCardProps: { kind: 'interface', members },
  },
});
const before = card({ label: { type: 'Field' }, title: { type: 'string', optional: true } });

describe('the library surface', () => {
  const stored = readSurfaceFile();
  const current = surface();

  it('surface.json records every change since the last release (npm run surface to update)', () => {
    expect(classify(stored.entries, current)).toEqual(stored.pending);
  });

  it('the version in package.json is enough for the changes since the last release', () => {
    const version = packageVersion();
    const needed = requiredVersion(stored.version, bumpOf(stored.pending));
    if (version !== stored.version) expect(compareVersions(version, needed), `${version} < ${needed}`).toBeGreaterThanOrEqual(0);
  });

  it('exports every name generated code imports', () => {
    const exported = new Set(Object.keys(current['.'] ?? {}));
    const used = namesGeneratedCodeUses();
    expect(used.size).toBeGreaterThan(20);
    const missing = [...used].filter(([name]) => !exported.has(name)).map(([name, file]) => `${name} (${file})`);
    expect(missing).toEqual([]);
  });

  it('includes the probe version, so a probe change is a change of the contract', () => {
    expect(current['.']?.['PROBE_VERSION']?.type).toMatch(/^\d+$/);
  });

  it('names a member keyed by a symbol as source code does, not by the compilation-dependent id', () => {
    expect(memberName('__@literalBrand@2197')).toBe('[literalBrand]');
    expect(memberName('__@iterator@350')).toBe('[iterator]');
    expect(memberName('label')).toBe('label');
    const unstable = Object.values(current).flatMap((exports) =>
      Object.entries(exports).flatMap(([name, d]) => Object.keys(d.members ?? {}).filter((m) => m.startsWith('__@')).map((m) => `${name}.${m}`)),
    );
    expect(unstable).toEqual([]);
  });
});

describe('a change and the version it needs', () => {
  it('a new export or optional prop is minor: a promoted component', () => {
    const after = card({ label: { type: 'Field' }, title: { type: 'string', optional: true }, note: { type: 'string', optional: true } });
    const added: Surface = { '.': { ...after['.'], Sparkline: { kind: 'function', signatures: ['() => ReactElement'] } } };
    const changes = classify(before, added);
    expect(changes).toEqual([
      { bump: 'minor', what: 'Sparkline: added' },
      { bump: 'minor', what: 'ValueCardProps.note: added' },
    ]);
    expect(requiredVersion('1.2.3', bumpOf(changes))).toBe('1.3.0');
  });

  it('a removed or renamed prop, a new required prop or a required optional prop is major', () => {
    const after = card({ value: { type: 'Field' }, title: { type: 'string' }, size: { type: 'number' } });
    expect(classify(before, after)).toEqual([
      { bump: 'major', what: 'ValueCardProps.label: removed' },
      { bump: 'major', what: 'ValueCardProps.size: added, required' },
      { bump: 'major', what: 'ValueCardProps.title: became required' },
      { bump: 'major', what: 'ValueCardProps.value: added, required' },
    ]);
    expect(requiredVersion('1.2.3', 'major')).toBe('2.0.0');
  });

  it('a union of literals that gains a member is minor, one that loses a member is major', () => {
    const marks = (declared: string): Surface => ({ '.': { MarkType: { kind: 'type', declared } } });
    expect(classify(marks("'bar' | 'line'"), marks("'bar' | 'line' | 'area'"))).toEqual([{ bump: 'minor', what: "MarkType: gained 'area'" }]);
    expect(classify(marks("'bar' | 'line' | 'area'"), marks("'bar' | 'area'"))).toEqual([{ bump: 'major', what: "MarkType: lost 'line'" }]);
  });

  it('a version that is not enough for a breaking change fails the check', () => {
    const changes = classify(before, card({ title: { type: 'string', optional: true } }));
    expect(bumpOf(changes)).toBe('major');
    expect(compareVersions('1.3.0', requiredVersion('1.2.3', bumpOf(changes)))).toBeLessThan(0);
  });

  it('below 1.0.0 the bumps shift down, as Cargo does', () => {
    expect(requiredVersion('0.4.1', 'major')).toBe('0.5.0');
    expect(requiredVersion('0.4.1', 'minor')).toBe('0.4.2');
    expect(requiredVersion('0.0.3', 'minor')).toBe('0.0.4');
    expect(requiredVersion('1.0.0', 'none')).toBe('1.0.0');
  });
});
