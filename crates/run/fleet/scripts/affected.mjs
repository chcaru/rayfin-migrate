// Prints the apps a change touches, for CI to check only those:
//
//   node scripts/affected.mjs <base>
//
// compares the working tree's HEAD with <base> (a commit) and prints `--all` when a shared file
// changed (the kit, the root workspace, the fleet's scripts or settings), else the slugs of the
// changed apps that still exist, space-separated (nothing when only the catalog or documentation
// changed). Each app's lockfile is its own (`apps/<slug>/package-lock.json`); the root's is
// shared. With GITHUB_OUTPUT set, also writes `apps=<the same>`.
import { execFileSync } from 'node:child_process';
import { appendFileSync, existsSync } from 'node:fs';

const base = process.argv[2];
if (!base) {
  console.error('usage: node scripts/affected.mjs <base commit>');
  process.exit(2);
}

/** @param {string[]} args */
const git = (args) => execFileSync('git', args, { encoding: 'utf8', maxBuffer: 1 << 28 });

/** Whether a path is shared by every app. @param {string} path */
const shared = (path) =>
  !path.startsWith('apps/') &&
  !path.startsWith('catalog/') &&
  !path.startsWith('patterns/') &&
  !/^[^/]+\.md$/.test(path);

const changed = git(['diff', '--name-only', '--no-renames', base, 'HEAD'])
  .split('\n')
  .filter((line) => line.length > 0);
const apps = new Set(changed.filter((p) => p.startsWith('apps/')).map((p) => p.split('/')[1] ?? ''));
apps.delete('');
const all = changed.some(shared);
const out = all ? '--all' : [...apps].filter((app) => existsSync(`apps/${app}`)).sort().join(' ');
console.log(out);
if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, `apps=${out}\n`);
