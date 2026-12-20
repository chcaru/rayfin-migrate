// Types for scripts/surface.mjs, the library's version contract.

export interface ExportDescription {
  readonly kind: string;
  readonly type?: string;
  readonly declared?: string;
  readonly signatures?: readonly string[];
  readonly construct?: readonly string[];
  readonly typeParameters?: readonly string[];
  readonly members?: Readonly<Record<string, { readonly type: string; readonly optional?: boolean }>>;
}

export type Surface = Readonly<Record<string, Readonly<Record<string, ExportDescription>>>>;

export interface Change {
  readonly bump: 'major' | 'minor';
  readonly what: string;
}

export interface SurfaceFile {
  readonly version: string;
  readonly pending: readonly Change[];
  readonly entries: Surface;
}

export const KIT_ROOT: string;
export const SURFACE_FILE: string;
export function surface(root?: string): Surface;
export function classify(released: Surface, current: Surface): Change[];
export function bumpOf(changes: readonly Change[]): 'major' | 'minor' | 'none';
export function requiredVersion(released: string, bump: 'major' | 'minor' | 'none'): string;
export function compareVersions(a: string, b: string): -1 | 0 | 1;
export function kitImports(text: string): Set<string>;
export function memberName(name: string): string;
export function readSurfaceFile(file?: string): SurfaceFile;
export function packageVersion(root?: string): string;
