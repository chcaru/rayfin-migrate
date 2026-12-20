// Runs one npm script (typecheck, lint, test, build) in the apps named after it, or in every app
// (and every shared package) when none is named or `--all` is passed:
//
//   node scripts/each.mjs <script> [--all | <app>...]
//
// Each app is an npm project of its own, with its own lockfile: the script runs in the app's
// directory, after `npm ci` there when the app is not installed yet. `ci` installs the apps from
// their lockfiles. Each app's connector first gets the placeholder model ids of its
// `rayfin/.env.example`, so that apps build and test without access to Fabric. Variables already
// set in the environment win. Every app runs, and the ones that failed are named at the end.
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

const [script, ...names] = process.argv.slice(2);
const npm = process.env.npm_execpath;
if (!script || !npm) {
  console.error('usage: npm run <script> [-- --all | -- <app>...] (run by the root scripts of package.json)');
  process.exit(2);
}

const existing = existsSync('apps')
  ? readdirSync('apps', { withFileTypes: true })
      .filter((entry) => entry.isDirectory() && existsSync(join('apps', entry.name, 'package.json')))
      .map((entry) => entry.name)
      .sort()
  : [];
const all = names.length === 0 || names.includes('--all');
const apps = all ? existing : [...new Set(names)].sort();
const unknown = apps.filter((app) => !existing.includes(app));
if (unknown.length > 0) {
  console.error(`no such app under apps/: ${unknown.join(', ')}`);
  process.exit(2);
}

/** @param {string[]} args @param {string} cwd @param {NodeJS.ProcessEnv} env */
const run = (args, cwd, env) =>
  spawnSync(process.execPath, [npm, ...args], { stdio: 'inherit', cwd, env }).status === 0;

/** @param {string} dir */
const install = (dir) =>
  existsSync(join(dir, 'package-lock.json')) ? ['ci', '--no-audit', '--no-fund'] : ['install', '--no-audit', '--no-fund'];

const base = { ...process.env, RAYFIN_TELEMETRY_OPTOUT: process.env.RAYFIN_TELEMETRY_OPTOUT ?? '1' };
/** @type {string[]} */
const failed = [];
if (all && script !== 'ci' && !run(['run', script, '--workspaces', '--if-present'], '.', base)) failed.push('packages');
for (const app of apps) {
  const dir = join('apps', app);
  /** @type {NodeJS.ProcessEnv} */
  const env = { ...base };
  const example = join(dir, 'rayfin', '.env.example');
  if (existsSync(example)) {
    for (const line of readFileSync(example, 'utf8').split(/\r?\n/)) {
      const match = /^([A-Z][A-Z0-9_]*)=(.*)$/.exec(line.trim());
      if (match && env[match[1]] === undefined) env[match[1]] = match[2];
    }
  }
  const ok =
    script === 'ci'
      ? run(install(dir), dir, env)
      : (existsSync(join(dir, 'node_modules')) || run(install(dir), dir, env)) &&
        run(['run', script, '--if-present'], dir, env);
  if (!ok) failed.push(app);
}
if (failed.length > 0) {
  console.error(`npm ${script} failed in: ${failed.join(', ')}`);
  process.exit(1);
}