// Fails while a migration's or a template upgrade's conflicts are unresolved: an app holds
// `migration/conflicts.json`, the fleet holds `.rayfin-migrate/conflicts.json`, or a file holds a
// conflict marker line. A new migration of an app merges its new output with the hand edits made
// since the last one, and `rayfin-migrate fleet upgrade` merges a new fleet template with the
// fleet's own changes to its shared files; where both changed the same lines, they leave the file
// with conflict markers for a person or an agent to resolve (see AGENTS.md).
//
// The shared files (everything outside `apps/`, the library copy and build output) are always
// checked; then the apps named, every app with `--all` or with no argument, none with only
// `--shared`.
//
//   node scripts/conflicts.mjs [--shared] [--all | <app>...]
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

const args = process.argv.slice(2);
const names = args.filter((a) => a !== '--shared');
const existing = existsSync('apps')
  ? readdirSync('apps', { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .map((entry) => entry.name)
      .sort()
  : [];
const every = names.includes('--all') || args.length === 0;
const apps = every ? existing : names.filter((n) => existing.includes(n));
const skipped = new Set(['node_modules', 'dist', 'dist-fixture', 'coverage', '.vite', '.temp']);
const marker = /^(<<<<<<<|>>>>>>>) /m;

/** @param {string} dir @returns {string[]} */
const files = (dir) =>
  readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return skipped.has(entry.name) ? [] : files(path);
    return entry.isFile() ? [path] : [];
  });

/** @param {string} path @returns {boolean} */
const hasMarkers = (path) => {
  const bytes = readFileSync(path);
  return !bytes.subarray(0, 8000).includes(0) && marker.test(bytes.toString('utf8'));
};

/** @type {string[]} */
const found = [];
if (existsSync(join('.rayfin-migrate', 'conflicts.json'))) found.push(join('.rayfin-migrate', 'conflicts.json'));
for (const entry of readdirSync('.', { withFileTypes: true })) {
  if (entry.isFile()) {
    if (hasMarkers(entry.name)) found.push(entry.name);
  } else if (entry.isDirectory() && !['.git', 'apps'].includes(entry.name) && !skipped.has(entry.name)) {
    // The library copy is the tool's build, not a shared file a person edits.
    const shared = files(entry.name).filter((p) => entry.name !== 'packages' || p.split(/[\\/]/)[1] !== 'kit');
    found.push(...shared.filter(hasMarkers));
  }
}
for (const app of apps) {
  const root = join('apps', app);
  if (existsSync(join(root, 'migration', 'conflicts.json'))) found.push(join(root, 'migration', 'conflicts.json'));
  found.push(...files(root).filter(hasMarkers));
}
if (found.length > 0) {
  console.error('unresolved conflicts (resolve them, then delete the conflicts.json that lists them):');
  for (const path of found) console.error(`  ${path.replaceAll('\\', '/')}`);
  process.exit(1);
}
