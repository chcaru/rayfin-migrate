// Fused query modules and request modules: `src/queries/<name>.ts` for each, and
// `src/queries/requests.ts`, the list the app's `QueryProvider` sends by (`docs/spikes/fusion.md`,
// "The contract for the library and the generated modules").

import { doc, Imports, str } from './code.js';
import type { AppFusedQuery, AppParameter, AppRequest, QueryModule } from './input.js';
import { fusedQuery } from './module.js';

const KIT = '@rayfin-migrate/kit';

/** The fused and request modules the app holds, once the sheets the app draws are known. */
export interface Requests {
  readonly fused: readonly AppFusedQuery[];
  readonly requests: readonly AppRequest[];
}

/**
 * The fused and request modules over the query modules the app emits (`emitted`, by name): a sheet
 * drawn as a placeholder has no query module, so it sends nothing. A fused group with a member that
 * has none is left out, and its other members are issued on their own in its place; an issuer
 * without a module is left out; a request left with no issuer is not written.
 */
export function requestsOver(input: { readonly fused?: readonly AppFusedQuery[]; readonly requests?: readonly AppRequest[] }, emitted: ReadonlySet<string>): Requests {
  const fused = (input.fused ?? []).filter((f) => f.members.every((m) => emitted.has(m)));
  const kept = new Map(fused.map((f) => [f.name, f]));
  const byName = new Map((input.fused ?? []).map((f) => [f.name, f]));
  const requests: AppRequest[] = [];
  for (const request of input.requests ?? []) {
    const issuers: AppRequest['issuers'][number][] = [];
    for (const issuer of request.issuers) {
      if (issuer.kind === 'query') {
        if (emitted.has(issuer.query)) issuers.push(issuer);
      } else if (kept.has(issuer.fused)) {
        issuers.push(issuer);
      } else {
        for (const m of byName.get(issuer.fused)?.members ?? []) if (emitted.has(m)) issuers.push({ kind: 'query', query: m });
      }
    }
    if (issuers.length > 0) requests.push({ ...request, issuers });
  }
  const used = new Set(requests.flatMap((r) => r.issuers.flatMap((i) => (i.kind === 'fused' ? [i.fused] : []))));
  return { fused: fused.filter((f) => used.has(f.name)), requests };
}

/** `src/queries/<name>.ts` of a fused query. */
export function fusedModule(fused: AppFusedQuery, queries: ReadonlyMap<string, QueryModule>, parameters: readonly AppParameter[]): string {
  const imports = new Imports().value(KIT, 'defineFused');
  const members = new Map<string, string>();
  for (const name of fused.members) {
    const query = queries.get(name);
    if (query === undefined) throw new Error(`fused query ${fused.name}: no query module ${name}`);
    members.set(name, query.export);
    imports.value(`./${name}`, query.export);
  }
  const source = fusedQuery(fused, members, parameters, imports);
  return `${imports.toString()}

${doc(`The sheets ${[...members.keys()].join(', ')} of one dashboard answered by one query: each draws its rows (its \`[@grain]\`) and its columns out of the result, under its own names, so that its chart is the same as from its own query. In a state where the group is \`unfused\`, each sends its own.`)}
export const ${fused.export} = defineFused({
  name: ${str(fused.name)},
  members: [${[...members.values()].join(', ')}],
  ${source}
});
`;
}

/** `src/queries/<name>.ts` of a request. */
export function requestModule(request: AppRequest, queries: ReadonlyMap<string, QueryModule>, fused: ReadonlyMap<string, AppFusedQuery>): string {
  const imports = new Imports().value(KIT, 'defineRequest');
  const issuers = request.issuers.map((issuer) => {
    if (issuer.kind === 'query') {
      const query = queries.get(issuer.query);
      if (query === undefined) throw new Error(`request ${request.name}: no query module ${issuer.query}`);
      imports.value(`./${query.name}`, query.export);
      return query.export;
    }
    const group = fused.get(issuer.fused);
    if (group === undefined) throw new Error(`request ${request.name}: no fused module ${issuer.fused}`);
    imports.value(`./${group.name}`, group.export);
    return group.export;
  });
  return `${imports.toString()}

${doc('What one dashboard sends together: each issuer its statement in the current state (a fused module its query, or its members theirs), combined into one text, the cached and those in flight left out. A sheet whose statement fails fails alone.')}
export const ${request.export} = defineRequest({
  name: ${str(request.name)},
  issuers: [${issuers.join(', ')}],
});
`;
}

/** `src/queries/requests.ts`: every request module, which `App.tsx` and fixture mode send by. */
export function requestsIndex(requests: readonly AppRequest[]): string {
  const imports = new Imports().type(KIT, 'RequestDefinition');
  for (const r of requests) imports.value(`./${r.name}`, r.export);
  return `${imports.toString()}

${doc("The app's requests, one or more per dashboard: a query one of them holds is sent as its statement, with the others wanted at the same moment.")}
export const requests: readonly RequestDefinition[] = [${requests.map((r) => r.export).join(', ')}];
`;
}
