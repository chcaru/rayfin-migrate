// Writes `dist.source.json` next to a package's build: the content hash of everything the build
// was made from. `rayfin-migrate run` and `assemble` compute the same hash from the working tree
// and refuse a build whose stamp differs, so the gates never check an app made by other code than
// the repository's. Run from a package directory, after its build (see its `build` script).
//
// The inputs, named relative to the repository root with `/`:
// - every file under the package's `src/`, `scripts/` and `fonts/` (the kit's bundled typefaces);
// - the package's `package.json` and `tsconfig.build.json`;
// - the root `tsconfig.base.json`, `package-lock.json` and this script;
// - for every file the build copied under `dist/template/`, its original under
//   `examples/skeleton-app/`.
// An input that does not exist is left out. The hash is the SHA-256 of the lines
// `<name>\0<SHA-256 of the file, hex>\n` in byte order of the names.
// `crates/run/src/packages.rs` implements the same rule; change both together.

import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const pkg = process.cwd();

function walk(dir) {
  if (!existsSync(dir)) return [];
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    return entry.isDirectory() ? walk(path) : entry.isFile() ? [path] : [];
  });
}

const name = (path) => relative(root, path).split(sep).join('/');
const template = join(pkg, 'dist', 'template');

const inputs = [
  ...walk(join(pkg, 'src')),
  ...walk(join(pkg, 'scripts')),
  ...walk(join(pkg, 'fonts')),
  join(pkg, 'package.json'),
  join(pkg, 'tsconfig.build.json'),
  join(root, 'tsconfig.base.json'),
  join(root, 'package-lock.json'),
  join(root, 'scripts', 'source-stamp.mjs'),
  ...walk(template).map((path) =>
    join(root, 'examples', 'skeleton-app', relative(template, path)),
  ),
];

const files = Object.fromEntries(
  inputs
    .filter((path) => statSync(path, { throwIfNoEntry: false })?.isFile())
    .map((path) => [name(path), createHash('sha256').update(readFileSync(path)).digest('hex')])
    .sort(([a], [b]) => Buffer.compare(Buffer.from(a), Buffer.from(b))),
);
const hash = createHash('sha256');
for (const [file, sha] of Object.entries(files)) hash.update(`${file}\0${sha}\n`);

const manifest = JSON.parse(readFileSync(join(pkg, 'package.json'), 'utf8'));
const stamp = { version: 1, package: manifest.name, hash: hash.digest('hex'), files };
writeFileSync(join(pkg, 'dist.source.json'), `${JSON.stringify(stamp, null, 2)}\n`);
