// Writing an assembled app to disk, and comparing one on disk with what the assembler would write.

import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

import { FORMATTED, formatSource, SOURCE_MAP, type SourceMap } from './assemble.js';

/** Folders the app's tools write, which a check ignores (the app's .gitignore lists them). */
const GENERATED_DIRS = new Set(['node_modules', 'dist', 'dist-fixture', 'dist-ssr', '.vite', '.temp', '.agents', 'coverage']);

/** Files the app's tools write: build state, environment files, Rayfin CLI state. */
function toolWritten(path: string): boolean {
  const name = path.slice(path.lastIndexOf('/') + 1);
  if (/\.(?:local|tsbuildinfo|log)$/.test(name)) return true;
  if (path === 'AGENTS.md' || name === 'rayfin.config.json') return true;
  if (!path.startsWith('rayfin/') || path.indexOf('/', 'rayfin/'.length) >= 0) return false;
  if (name.startsWith('.env')) return name !== '.env.example';
  return ['.deployments.json', '.project.json', '.lockfile.json'].includes(name) || /^\..*\.tmp$/.test(name);
}

const bytes = (content: string | Uint8Array): Uint8Array => (typeof content === 'string' ? Buffer.from(content, 'utf8') : content);

/** Writes every file; files already on disk that the app no longer has are left alone. */
export function writeApp(root: string, files: ReadonlyMap<string, string | Uint8Array>): void {
  for (const [path, content] of files) {
    const target = join(root, ...path.split('/'));
    mkdirSync(dirname(target), { recursive: true });
    const data = bytes(content);
    if (existsSync(target) && Buffer.compare(readFileSync(target), data) === 0) continue;
    writeFileSync(target, data);
  }
}

export interface CheckResult {
  readonly missing: readonly string[];
  readonly changed: readonly string[];
  readonly extra: readonly string[];
}

/** Compares the app on disk with the files the assembler writes. */
export function checkApp(root: string, files: ReadonlyMap<string, string | Uint8Array>): CheckResult {
  const missing: string[] = [];
  const changed: string[] = [];
  for (const [path, content] of files) {
    const target = join(root, ...path.split('/'));
    if (!existsSync(target)) missing.push(path);
    else if (Buffer.compare(readFileSync(target), bytes(content)) !== 0) changed.push(path);
  }
  const extra = listFiles(root).filter((path) => !files.has(path) && !toolWritten(path));
  return { missing, changed, extra };
}

function listFiles(root: string, prefix = ''): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(join(root, ...prefix.split('/').filter(Boolean)), { withFileTypes: true })) {
    const path = prefix === '' ? entry.name : `${prefix}/${entry.name}`;
    if (entry.isDirectory()) {
      if (!GENERATED_DIRS.has(entry.name)) out.push(...listFiles(root, path));
    } else if (entry.isFile()) {
      out.push(path);
    }
  }
  return out.sort();
}

/** The generated files of an app on disk whose formatting differs from the app's prettier configuration. */
export async function checkFormat(root: string): Promise<string[]> {
  const map = JSON.parse(readFileSync(join(root, ...SOURCE_MAP.split('/')), 'utf8')) as SourceMap;
  const out: string[] = [];
  for (const file of map.files) {
    if ((file.kind !== 'emitted' && file.kind !== 'data') || !FORMATTED.test(file.path)) continue;
    const target = join(root, ...file.path.split('/'));
    if (!existsSync(target)) {
      out.push(file.path);
      continue;
    }
    const text = readFileSync(target, 'utf8');
    if ((await formatSource(file.path, text)) !== text) out.push(file.path);
  }
  return out;
}
