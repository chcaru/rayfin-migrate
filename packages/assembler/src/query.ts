// Query modules: `src/queries/<name>.ts` (the typed definition) and `<name>.dax` (its text, once written).

import { doc, Imports, key, literal, str } from './code.js';
import { formatCode, formatOf } from './formats.js';
import type { AppDomain, AppInput, AppParameter, DashboardModule, QueryModule, SheetTotal } from './input.js';
import { moduleQuery } from './module.js';

/** The kit's default role for a field type, which the module leaves unsaid. */
const defaultRole = (type: string): string => (type === 'number' ? 'measure' : 'dimension');

/** `src/queries/<name>.ts`. */
export function queryModule(query: QueryModule, sheetName: string, parameters: readonly AppParameter[] = [], locale?: string): string {
  return definition(query, parameters, locale, false, (module) =>
    module
      ? `The rows the sheet ${literal(sheetName)} draws: one per mark, as Tableau aggregates them, in each state of the inputs the query reads. The first case that holds gives the query; an unserved state names the check that reports it and the constructs why (replace it with a query to serve it). ${query.name}.dax is the query in the workbook's saved state, for the tools that check it.`
      : `The rows the sheet ${literal(sheetName)} draws: one per mark, as Tableau aggregates them.`,
  );
}

/** What a grand total of each kind holds. */
const TOTAL_KINDS: Readonly<Record<SheetTotal['kind'], string>> = {
  rows: 'the row of grand totals below the table',
  columns: 'the column of grand totals at its right',
  both: 'the cell where its grand total row and column cross',
};

/** `src/queries/<name>.ts` of a grand total's query: the sheet's query less the fields it totals across. */
export function totalModule(total: SheetTotal, sheetName: string, parameters: readonly AppParameter[] = [], locale?: string): string {
  const query = total.query;
  return definition(query, parameters, locale, false, (module) => {
    const about = `The marks of ${TOTAL_KINDS[total.kind]} the sheet ${literal(sheetName)} draws, written ${literal(total.label)}: its marks aggregated as Tableau aggregates them over every member of the fields it totals across.`;
    return module
      ? `${about} The first case that holds gives the query in a state of the inputs it reads; in an unserved state the sheet draws no total. ${query.name}.dax is the query in the workbook's saved state.`
      : about;
  });
}

/** What a domain query lists, by how the data plan formed it. */
const DOMAIN_FORMS: Readonly<Record<AppDomain['form'], string>> = {
  database: 'every value of the field in the data source, under the data source filters only',
  rows: "the values the worksheet's other dimension and context filters leave",
  marks: "the values in the worksheet's marks without the control's own filter",
};

/** `src/queries/<name>.ts` of the query that lists a filter control's members: sent behind the sheets' queries. */
export function domainModule(domain: AppDomain, sheetName: string, parameters: readonly AppParameter[] = []): string {
  const query = domain.query;
  const title = query.fields[0]?.title ?? '';
  return definition(query, parameters, undefined, true, (module) => {
    const about = `The members the filter control ${literal(title)} of the sheet ${literal(sheetName)} lists: ${DOMAIN_FORMS[domain.form]}. A member may come more than once; the control lists each once, in the order the query returns them, then any member its states name that the query does not return. It is sent after every query the sheets wait for.`;
    return module
      ? `${about} The first case that holds gives the query in a state of the inputs it reads; in an unserved state the control lists what its states name. ${query.name}.dax is the query in the workbook's saved state.`
      : about;
  });
}

function definition(query: QueryModule, parameters: readonly AppParameter[], locale: string | undefined, background: boolean, describe: (module: boolean) => string): string {
  const imports = new Imports().value('@rayfin-migrate/kit', 'defineQuery');
  const module = query.module;
  const unwritten = isUnwritten(query);
  if (module === undefined && !unwritten) imports.default(`./${query.name}.dax?raw`, 'text');
  const fields = query.fields.map((field) => {
    const spec: Record<string, string> = { column: str(field.column), type: str(field.type) };
    if (field.role !== defaultRole(field.type)) spec.role = str(field.role);
    spec.title = str(field.title);
    const format = formatOf(field, locale);
    if (format !== undefined) spec.format = formatCode(format, (name) => imports.value('@rayfin-migrate/kit', name));
    else if (field.real === true && field.type === 'number') spec.real = 'true';
    const body = Object.entries(spec)
      .map(([k, v]) => `${k}: ${v}`)
      .join(', ');
    return `${key(field.key)}: { ${body} },`;
  });
  const source = module !== undefined ? `\n  ${moduleQuery(query.name, module, parameters, imports)}` : unwritten ? '' : '\n  text,';
  const about = describe(module !== undefined);
  return `${imports.toString()}

${doc(unwritten ? `${about} ${unwrittenNote(query.name)}` : about)}
export const ${query.export} = defineQuery({
  name: ${str(query.name)},${source}
  fields: {
    ${fields.join('\n')}
  },${background ? '\n  background: true,' : ''}
});
`;
}

/** The module's note on a query the data path has not written. */
const unwrittenNote = (name: string): string =>
  `Its query is not written yet, so the app sends nothing and the sheet shows that it is not migrated: write it in ${name}.dax and pass that file's text as \`text\`.`;

/** Whether the data path has not written the query yet: it has no text and reads no input. */
export function isUnwritten(query: QueryModule): boolean {
  return query.dax === undefined && query.module === undefined;
}

/** Whether a dashboard draws from a query not written yet: a sheet's, or that of the sheet a legend shows. */
export function readsUnwritten(input: AppInput, dashboard: DashboardModule): boolean {
  const unwritten = new Set(input.queries.filter(isUnwritten).map((q) => q.name));
  if (unwritten.size === 0) return false;
  const sheetQuery = (id: string): string | undefined => input.sheets.find((s) => s.id === id)?.query;
  return dashboard.zones.some(({ content }) => {
    const query =
      content.kind === 'sheet' || content.kind === 'fieldLegend'
        ? sheetQuery(content.sheet)
        : content.kind === 'legend'
          ? input.scales?.find((s) => s.name === content.scale)?.query
          : undefined;
    return query !== undefined && unwritten.has(query);
  });
}

/** `src/queries/<name>.dax`: the text of a written query (see {@link isUnwritten}). */
export function queryText(query: QueryModule): string {
  const dax = query.dax ?? '';
  return dax.endsWith('\n') ? dax : `${dax}\n`;
}
