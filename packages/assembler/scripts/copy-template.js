// Copies the template shell from the skeleton app into dist/template, so that the built assembler
// carries the files it copies into every app. Runs after tsc.

import { copyFileSync, mkdirSync, rmSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { BASE_FILES, FORM_FILES, SHELL_FILES } from '../dist/template.js';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const source = join(root, '..', '..', 'examples', 'skeleton-app');
const target = join(root, 'dist', 'template');

rmSync(target, { recursive: true, force: true });
for (const path of [...SHELL_FILES, ...BASE_FILES, ...FORM_FILES]) {
  const to = join(target, ...path.split('/'));
  mkdirSync(dirname(to), { recursive: true });
  copyFileSync(join(source, ...path.split('/')), to);
}
