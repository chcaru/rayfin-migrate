// The template shell: files every generated app carries unchanged, copied byte for byte from the
// skeleton app (`examples/skeleton-app`), the one place they are maintained. A few more of its files
// are read as the base of files the assembler writes (package manifests, lint config, manifest).

import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

/** Reads a template file by its path relative to the app root. */
export type TemplateReader = (path: string) => Buffer;

/** The copyright line in the header of every template file that `LICENSE` covers. */
export const TEMPLATE_COPYRIGHT = 'Copyright (c) Microsoft Corporation.';

/** Files copied unchanged, relative to the app root. */
export const SHELL_FILES = [
  'LICENSE',
  'tsconfig.base.json',
  'rayfin/.gitignore',
  'rayfin/tsconfig.json',
  'packages/frontend/public/app-icon.svg',
  'packages/frontend/src/ErrorFallback.tsx',
  'packages/frontend/src/Root.tsx',
  'packages/frontend/src/components/auth-gate.component.tsx',
  'packages/frontend/src/global.css',
  'packages/frontend/src/hooks/auth.context.ts',
  'packages/frontend/src/hooks/theme.context.ts',
  'packages/frontend/src/hooks/use-auth.tsx',
  'packages/frontend/src/hooks/use-theme.ts',
  'packages/frontend/src/lib/rayfin-client.ts',
  'packages/frontend/src/main.tsx',
  'packages/frontend/src/services/rayfin-auth.service.ts',
  'packages/frontend/src/sheets/SheetStatus.tsx',
  'packages/frontend/src/vite-env.d.ts',
  'packages/frontend/tsconfig.json',
  'packages/frontend/vite.config.ts',
  'packages/frontend/vitest.config.ts',
] as const;

/** Files read as the base of generated files. */
export const BASE_FILES = [
  '.gitignore',
  'package.json',
  'packages/frontend/eslint.config.js',
  'packages/frontend/index.html',
  'packages/frontend/package.json',
  'packages/frontend/src/__tests__/setup.ts',
  'packages/frontend/src/lib/connectors.ts',
  'packages/frontend/src/lib/semantic-model.ts',
  'rayfin/.env.example',
  'rayfin/connectors/salesmodel/schema.ts',
  'rayfin/rayfin.yml',
] as const;

export const FORM_FILES = [
  'packages/frontend/src/forms/form-fixtures.ts',
  'packages/frontend/src/forms/form-runtime.tsx',
  'packages/frontend/src/forms/form-values.ts',
  'packages/frontend/src/forms/record-adapter.ts',
] as const;

/** A reader over a directory laid out like the skeleton app. */
export function directoryTemplate(root: string): TemplateReader {
  return (path) => readFileSync(join(root, ...path.split('/')));
}

/**
 * The template next to the built assembler (`dist/template`, copied there by the build), or the
 * skeleton app itself when running from source in this repository.
 */
export function defaultTemplate(): TemplateReader {
  const here = dirname(fileURLToPath(import.meta.url));
  const bundled = join(here, 'template');
  if (existsSync(join(bundled, 'package.json'))) return directoryTemplate(bundled);
  return directoryTemplate(join(here, '..', '..', '..', 'examples', 'skeleton-app'));
}
