import type { QueryExecutor, TabularResult } from '@rayfin-migrate/kit';

/** A fixture: Tableau's rows, and for a query that reads inputs, the text they answer. */
type Fixture = TabularResult & { readonly dax?: string };

const fixtures = import.meta.glob<Fixture>(['../../fixtures/*.json', '../../fixtures/scenarios/*/*.json'], {
  import: 'default',
});

/**
 * Answers each query with the rows the workbook showed for its sheet, recorded in
 * `fixtures/<query>.json`; a query that reads inputs, only for the text a fixture answers (the
 * dashboard as it opens, or a captured scenario's state in `fixtures/scenarios/<scenario>/`). Used
 * by the tests and by fixture mode, never by the production build.
 */
export const fixtureExecutor: QueryExecutor = async ({ name, dax }) => {
  const paths = Object.keys(fixtures)
    .filter((path) => path.endsWith(`/${name}.json`))
    .sort((a, b) => a.split('/').length - b.split('/').length || (a < b ? -1 : a > b ? 1 : 0));
  for (const path of paths) {
    const load = fixtures[path];
    if (load === undefined) continue;
    const fixture = await load();
    if (fixture.dax === undefined || fixture.dax === dax) return fixture;
  }
  throw new Error(`no fixture for query ${name}${paths.length > 0 ? ' in this state' : ''}`);
};
