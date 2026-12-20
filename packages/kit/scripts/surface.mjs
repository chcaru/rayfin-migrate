// The library's contract with the code generated against it: its public surface, and how a
// change to it moves the version.
//
// The surface is every export of every entry point of package.json's `exports`, as the
// TypeScript compiler sees it: its kind, its type or signatures, and for object types each
// member with its type and whether it is optional. `surface.json` holds the surface of the last
// release (`version`, `entries`) and the changes made since (`pending`), each classified:
//
// - major: an export, member or entry point removed; a kind, type or signature changed; a member
//   that became required, or a new required member (code that builds the props breaks); a union
//   of literals that lost a member.
// - minor: a new export or entry point (a promoted component is one); a new optional member; a
//   member that became optional; a union of literals that gained a member.
//
// Below 1.0.0 the bumps shift down, as Cargo's do: a major change needs 0.(m+1).0, a minor one
// 0.m.(p+1). `src/surface.test.ts` fails when `pending` is not what the source says (run
// `npm run surface -w @rayfin-migrate/kit` and review the diff, as for a snapshot) and when
// package.json's version is ahead of the release but not by enough for what is pending.
// `--release` makes the current surface the released one, at package.json's version.
//
// Usage: node scripts/surface.mjs [--write | --release | --print]

import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';

export const KIT_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
export const SURFACE_FILE = join(KIT_ROOT, 'surface.json');

const FORMAT = ts.TypeFormatFlags.NoTruncation | ts.TypeFormatFlags.UseSingleQuotesForStringLiteralType;

const byKey = ([a], [b]) => (a < b ? -1 : a > b ? 1 : 0);
const sortObject = (object) => Object.fromEntries(Object.entries(object).sort(byKey));

/** The source file of each entry point of package.json's `exports`, by entry. */
function entryPoints(root) {
  const manifest = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));
  const exports = typeof manifest.exports === 'string' ? { '.': manifest.exports } : (manifest.exports ?? {});
  const out = {};
  for (const [entry, target] of Object.entries(exports)) {
    const file = typeof target === 'string' ? target : (target.import ?? target.default);
    if (typeof file !== 'string') continue;
    out[entry] = join(root, file.replace(/^\.\/dist\//, 'src/').replace(/\.js$/, '.ts'));
  }
  return out;
}

function kindOf(symbol) {
  const f = symbol.flags;
  const kinds = [];
  if (f & ts.SymbolFlags.Class) kinds.push('class');
  else if (f & ts.SymbolFlags.Function) kinds.push('function');
  else if (f & ts.SymbolFlags.Variable) kinds.push('const');
  if (f & ts.SymbolFlags.Interface) kinds.push('interface');
  if (f & ts.SymbolFlags.TypeAlias) kinds.push('type');
  if (f & ts.SymbolFlags.Enum) kinds.push('enum');
  return kinds.join('+') || 'other';
}

/**
 * A member's name as source code writes it. The compiler names a member keyed by a symbol
 * (`[literalBrand]`, `[Symbol.iterator]`) `__@<name>@<id>`, where the id is the symbol's number in
 * this compilation, which changes whenever another file declares a symbol first: such a member is
 * `[<name>]`.
 */
export function memberName(name) {
  const match = /^__@(.+)@\d+$/.exec(name);
  return match ? `[${match[1]}]` : name;
}

/** `entries` with every member named by `memberName`: a surface written before it existed. */
function stableNames(entries) {
  const out = {};
  for (const [entry, exports] of Object.entries(entries)) {
    out[entry] = {};
    for (const [name, description] of Object.entries(exports)) {
      if (!description.members) {
        out[entry][name] = description;
        continue;
      }
      const renamed = Object.entries(description.members).map(([member, value]) => [memberName(member), value]);
      out[entry][name] = { ...description, members: sortObject(Object.fromEntries(renamed)) };
    }
  }
  return out;
}

function members(checker, type) {
  const out = {};
  for (const property of checker.getPropertiesOfType(type)) {
    const member = { type: checker.typeToString(checker.getTypeOfSymbol(property), undefined, FORMAT) };
    if (property.flags & ts.SymbolFlags.Optional) member.optional = true;
    out[memberName(property.getName())] = member;
  }
  return sortObject(out);
}

const signatures = (checker, list) => list.map((s) => checker.signatureToString(s, undefined, FORMAT));

function typeParameters(symbol) {
  const declaration = symbol.declarations?.find((d) => d.typeParameters);
  return declaration ? declaration.typeParameters.map((p) => p.getText().replace(/\s+/g, ' ')) : [];
}

function describe(checker, symbol) {
  const f = symbol.flags;
  const out = { kind: kindOf(symbol) };
  const generics = typeParameters(symbol);
  if (generics.length > 0) out.typeParameters = generics;
  if (f & ts.SymbolFlags.Class) {
    out.construct = signatures(checker, checker.getTypeOfSymbol(symbol).getConstructSignatures());
    out.members = members(checker, checker.getDeclaredTypeOfSymbol(symbol));
  } else if (f & ts.SymbolFlags.Function) {
    out.signatures = signatures(checker, checker.getTypeOfSymbol(symbol).getCallSignatures());
  } else if (f & ts.SymbolFlags.Variable) {
    out.type = checker.typeToString(checker.getTypeOfSymbol(symbol), undefined, FORMAT);
  }
  if (f & (ts.SymbolFlags.Interface | ts.SymbolFlags.TypeAlias)) {
    const type = checker.getDeclaredTypeOfSymbol(symbol);
    const objectLike = !type.isUnion() && (type.flags & ts.TypeFlags.Object || type.isIntersection());
    if (objectLike && checker.getPropertiesOfType(type).length > 0) {
      out.members = members(checker, type);
      const calls = type.getCallSignatures();
      if (calls.length > 0) out.signatures = signatures(checker, calls);
    } else {
      out.declared = checker.typeToString(type, undefined, FORMAT | ts.TypeFormatFlags.InTypeAlias);
    }
  }
  return out;
}

/** The surface of the package at `root`: `{ entry: { export: description } }`. */
export function surface(root = KIT_ROOT) {
  const entries = entryPoints(root);
  const config = ts.getParsedCommandLineOfConfigFile(join(root, 'tsconfig.build.json'), {}, {
    ...ts.sys,
    onUnRecoverableConfigFileDiagnostic: (d) => {
      throw new Error(ts.flattenDiagnosticMessageText(d.messageText, '\n'));
    },
  });
  if (!config) throw new Error('tsconfig.build.json cannot be read');
  const program = ts.createProgram(Object.values(entries), { ...config.options, noEmit: true });
  const checker = program.getTypeChecker();
  const out = {};
  for (const [entry, file] of Object.entries(entries)) {
    const source = program.getSourceFile(file);
    const module = source && checker.getSymbolAtLocation(source);
    if (!module) throw new Error(`${entry}: ${file} is not a module`);
    const exports = {};
    for (const symbol of checker.getExportsOfModule(module)) {
      const target = symbol.flags & ts.SymbolFlags.Alias ? checker.getAliasedSymbol(symbol) : symbol;
      exports[symbol.getName()] = describe(checker, target);
    }
    out[entry] = sortObject(exports);
  }
  return sortObject(out);
}

function literals(text) {
  if (typeof text !== 'string') return null;
  const parts = text.split(' | ');
  return parts.every((p) => /^('[^']*'|-?\d+(\.\d+)?|true|false|null|undefined)$/.test(p)) ? new Set(parts) : null;
}

function compareType(what, before, after, changes) {
  if (before === after) return;
  const [a, b] = [literals(before), literals(after)];
  if (a && b && a.size > 1 && b.size > 1) {
    const removed = [...a].filter((x) => !b.has(x));
    const added = [...b].filter((x) => !a.has(x));
    if (removed.length > 0) changes.push({ bump: 'major', what: `${what}: lost ${removed.join(', ')}` });
    if (added.length > 0) changes.push({ bump: 'minor', what: `${what}: gained ${added.join(', ')}` });
    return;
  }
  changes.push({ bump: 'major', what: `${what}: type changed` });
}

function compareExport(name, before, after, changes) {
  if (before.kind !== after.kind) {
    changes.push({ bump: 'major', what: `${name}: ${before.kind} became ${after.kind}` });
    return;
  }
  compareType(name, before.type, after.type, changes);
  compareType(name, before.declared, after.declared, changes);
  const labels = { signatures: 'signature', construct: 'constructor', typeParameters: 'type parameters' };
  for (const [key, label] of Object.entries(labels)) {
    if (JSON.stringify(before[key] ?? []) !== JSON.stringify(after[key] ?? [])) {
      changes.push({ bump: 'major', what: `${name}: ${label} changed` });
    }
  }
  const [a, b] = [before.members ?? {}, after.members ?? {}];
  for (const [member, was] of Object.entries(a)) {
    const now = b[member];
    const path = `${name}.${member}`;
    if (!now) {
      changes.push({ bump: 'major', what: `${path}: removed` });
      continue;
    }
    compareType(path, was.type, now.type, changes);
    if (was.optional && !now.optional) changes.push({ bump: 'major', what: `${path}: became required` });
    if (!was.optional && now.optional) changes.push({ bump: 'minor', what: `${path}: became optional` });
  }
  for (const [member, now] of Object.entries(b)) {
    if (a[member]) continue;
    changes.push({ bump: now.optional ? 'minor' : 'major', what: `${name}.${member}: added${now.optional ? '' : ', required'}` });
  }
}

/** The changes from the released surface to the current one, each with its bump, sorted. */
export function classify(released, current) {
  const changes = [];
  for (const [entry, exports] of Object.entries(released)) {
    const now = current[entry];
    if (!now) {
      changes.push({ bump: 'major', what: `entry ${entry}: removed` });
      continue;
    }
    const prefix = entry === '.' ? '' : `${entry}:`;
    for (const [name, was] of Object.entries(exports)) {
      if (!now[name]) changes.push({ bump: 'major', what: `${prefix}${name}: removed` });
      else compareExport(`${prefix}${name}`, was, now[name], changes);
    }
    for (const name of Object.keys(now)) {
      if (!exports[name]) changes.push({ bump: 'minor', what: `${prefix}${name}: added` });
    }
  }
  for (const entry of Object.keys(current)) {
    if (!released[entry]) changes.push({ bump: 'minor', what: `entry ${entry}: added` });
  }
  return changes.sort((x, y) => (x.what < y.what ? -1 : x.what > y.what ? 1 : 0));
}

/** `major`, `minor` or `none`: the largest bump of `changes`. */
export function bumpOf(changes) {
  if (changes.some((c) => c.bump === 'major')) return 'major';
  return changes.length > 0 ? 'minor' : 'none';
}

function parse(version) {
  const match = /^(\d+)\.(\d+)\.(\d+)(?:-.+)?$/.exec(version);
  if (!match) throw new Error(`${version} is not a version`);
  return match.slice(1, 4).map(Number);
}

/** The least version after `released` that a change of `bump` may be published as. */
export function requiredVersion(released, bump) {
  const [major, minor, patch] = parse(released);
  if (bump === 'none') return released;
  if (major > 0) return bump === 'major' ? `${major + 1}.0.0` : `${major}.${minor + 1}.0`;
  if (minor > 0) return bump === 'major' ? `0.${minor + 1}.0` : `0.${minor}.${patch + 1}`;
  return `0.0.${patch + 1}`;
}

/** Orders two versions by their numbers. */
export function compareVersions(a, b) {
  const [x, y] = [parse(a), parse(b)];
  for (let i = 0; i < 3; i += 1) {
    if (x[i] !== y[i]) return x[i] < y[i] ? -1 : 1;
  }
  return 0;
}

/** The names a source text imports (or re-exports) from the library. */
export function kitImports(text) {
  const names = new Set();
  const pattern = /(?:import|export)\s+(?:type\s+)?\{([^}]*)\}\s*from\s*['"]@rayfin-migrate\/kit['"]/g;
  for (const match of text.matchAll(pattern)) {
    for (const part of match[1].split(',')) {
      const name = part.trim().replace(/^type\s+/, '').split(/\s+as\s+/)[0]?.trim();
      if (name) names.add(name);
    }
  }
  return names;
}

export function readSurfaceFile(file = SURFACE_FILE) {
  const stored = JSON.parse(readFileSync(file, 'utf8'));
  return { ...stored, entries: stableNames(stored.entries ?? {}) };
}

export function packageVersion(root = KIT_ROOT) {
  return JSON.parse(readFileSync(join(root, 'package.json'), 'utf8')).version;
}

function write(file, value) {
  writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
}

function readStored() {
  try {
    return readSurfaceFile();
  } catch {
    return null;
  }
}

function main(mode) {
  const current = surface();
  const stored = readStored();
  if (mode === '--print') {
    process.stdout.write(`${JSON.stringify(current, null, 2)}\n`);
    return 0;
  }
  if (mode === '--release' || !stored) {
    const version = packageVersion();
    if (stored) {
      const bump = bumpOf(classify(stored.entries, current));
      const needed = requiredVersion(stored.version, bump);
      if (compareVersions(version, needed) < 0) {
        console.error(`the changes since ${stored.version} are ${bump}: release them as ${needed} or later, not ${version}`);
        return 1;
      }
    }
    write(SURFACE_FILE, { version, pending: [], entries: current });
    console.error(`surface.json: the released surface is now ${version}'s`);
    return 0;
  }
  if (mode === '--write') {
    const pending = classify(stored.entries, current);
    write(SURFACE_FILE, { version: stored.version, pending, entries: stored.entries });
    console.error(`surface.json: ${pending.length} changes since ${stored.version} (${bumpOf(pending)})`);
    return 0;
  }
  console.error('usage: node scripts/surface.mjs [--write | --release | --print]');
  return 2;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main(process.argv[2] ?? '--write');
}
