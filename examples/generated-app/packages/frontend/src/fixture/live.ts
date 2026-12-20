import type { QueryExecutor, TabularResult } from '@rayfin-migrate/kit';

function isTabular(value: unknown): value is TabularResult {
  if (typeof value !== 'object' || value === null) return false;
  const { columns, rows } = value as { columns?: unknown; rows?: unknown };
  return (
    Array.isArray(columns) &&
    columns.every(
      (c: unknown) => typeof c === 'object' && c !== null && typeof (c as { name?: unknown }).name === 'string',
    ) &&
    Array.isArray(rows) &&
    rows.every((r: unknown) => Array.isArray(r))
  );
}

/**
 * Live mode of the gate harness (`fixture.html?data=live`): sends each query's name and DAX to the
 * harness's validation endpoint on the page's own origin, which runs it on the semantic model and
 * answers with the result. The page holds no token. Never part of the production build.
 */
export const liveExecutor: QueryExecutor = async ({ name, dax }) => {
  const response = await fetch('/__rfm/query', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ name, dax }),
  });
  if (!response.ok) throw new Error(`live query ${name}: ${response.status} ${await response.text()}`);
  const result: unknown = await response.json();
  if (!isTabular(result)) throw new Error(`live query ${name}: the answer is not a table`);
  return result;
};
