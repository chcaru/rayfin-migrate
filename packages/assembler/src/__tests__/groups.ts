// The fused groups and requests of the kit's artifact (crates/plan/tests/modules.rs), as the app
// input carries them (`rfm_ir::app::AppFusedQuery`, `AppRequest`): shared by the tests that run
// and typecheck their generated modules.

import type * as kit from '@rayfin-migrate/kit';

import type { AppFusedQuery, AppFusedVariant, AppRequest, QueryTemplate, VariantCase } from '../input.js';

type Columns = readonly { readonly member: string; readonly fused: string }[];

/** A member of a fused variant as the plan writes it: by worksheet. */
export interface PlannedMember {
  readonly worksheet: string;
  readonly grain?: number;
  readonly columns: Columns;
}

/** A fused group of the artifact: its module, and each case's text and members by index. */
export interface FusedUnit {
  readonly fused: string;
  /** Its members in the plan's order. */
  readonly worksheets: readonly string[];
  readonly module: {
    readonly inputs?: AppFusedQuery['inputs'];
    readonly variants: readonly (
      | { readonly status: 'fused'; readonly when?: readonly VariantCase[]; readonly template: QueryTemplate; readonly members: readonly PlannedMember[] }
      | { readonly status: 'unfused'; readonly when?: readonly VariantCase[] }
    )[];
  };
  readonly texts: readonly string[];
  readonly members: readonly (readonly PlannedMember[])[];
  readonly cases: readonly { readonly label: string; readonly state: kit.State; readonly rendered: number | null }[];
}

/** A statement of a request case: its text by reference. */
export type PlannedStatement =
  | { readonly kind: 'fused'; readonly fused: string; readonly text: number }
  | { readonly kind: 'worksheet'; readonly worksheet: string; readonly text?: number; readonly fixedText?: number }
  | { readonly kind: 'total'; readonly worksheet: string; readonly total: string; readonly fixedText: number };

/** An issuer of a request as the plan writes it; a total is one the app does not send yet. */
export type PlannedIssuer =
  | { readonly kind: 'fused'; readonly fused: string }
  | { readonly kind: 'worksheet'; readonly worksheet: string }
  | { readonly kind: 'total'; readonly worksheet: string; readonly total: string };

/** A request of the artifact and its cases: each case's statements, and its text's SHA-256. */
export interface RequestUnit {
  readonly dashboard: string;
  readonly request: {
    readonly name: string;
    readonly issuers: readonly PlannedIssuer[];
  };
  readonly cases: readonly { readonly label: string; readonly state: kit.State; readonly statements: readonly PlannedStatement[]; readonly digest: string | null }[];
}

/** `export` names a group's or request's module export (`fused-2` → `fused2`). */
const exportOf = (name: string): string => name.replaceAll('-', '');

/** A group as the app input carries it, its members named by `query` (worksheet id → query name). */
export function appFused(unit: FusedUnit, dashboard: string, query: (worksheet: string) => string): AppFusedQuery {
  const variants = unit.module.variants.map((v): AppFusedVariant => {
    const when = v.when === undefined ? {} : { when: v.when };
    if (v.status === 'unfused') return { status: 'unfused', ...when };
    const members = v.members.map((m) => ({ query: query(m.worksheet), ...(m.grain === undefined ? {} : { grain: m.grain }), columns: m.columns }));
    return { status: 'fused', ...when, template: v.template, members };
  });
  return {
    name: unit.fused,
    export: exportOf(unit.fused),
    dashboard,
    members: unit.worksheets.map(query),
    ...(unit.module.inputs === undefined ? {} : { inputs: unit.module.inputs }),
    variants,
  };
}

/**
 * A request as the app input carries it, or none when it would send nothing. As the assembler
 * does (`crates/assemble`), a total is left out: it has no gate yet, so the app sends none.
 */
export function appRequest(unit: RequestUnit, query: (worksheet: string) => string): AppRequest | undefined {
  const issuers = unit.request.issuers.flatMap((i): AppRequest['issuers'][number][] =>
    i.kind === 'fused' ? [{ kind: 'fused', fused: i.fused }] : i.kind === 'worksheet' ? [{ kind: 'query', query: query(i.worksheet) }] : [],
  );
  if (issuers.length === 0) return undefined;
  return { name: unit.request.name, export: exportOf(unit.request.name), dashboard: unit.dashboard, issuers };
}

/** Query names for worksheet ids: each module's own (`q<m>`, by its display name), any other `x<k>`. */
export function queryNames(modules: readonly { readonly worksheet: string }[]): (worksheet: string) => string {
  const names = new Map(modules.map(({ worksheet }, m) => [`ws:${worksheet}`, `q${m}`]));
  return (worksheet) => {
    let name = names.get(worksheet);
    if (name === undefined) {
      name = `x${names.size - modules.length}`;
      names.set(worksheet, name);
    }
    return name;
  };
}
