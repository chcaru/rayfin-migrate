/**
 * Stage timings as User Timing marks, in production as in the gate harness, so that the time from
 * navigation to all visuals drawn can be measured from outside the page (gate G5) without a probe.
 *
 * - `rfm:query:<name>:sent` when a query is handed to the executor, again after each retry (a query
 *   waiting for one of the bounded slots in flight is not yet sent);
 * - `rfm:query:<name>:retry` when a throttled query is set to be retried after a delay;
 * - `rfm:query:<name>:failed` when it ended in an error (the request failed, or its rows could not
 *   be decoded), just before its `settled` mark: a load with such a mark drew no data and is not
 *   timed;
 * - `rfm:query:<name>:settled` when its answer (rows or error) has arrived and been decoded;
 * - `rfm:request:<name>:sent` each time a call of a request module is handed to the transport
 *   (the queries it serves each have their own `sent` mark too);
 * - `rfm:chart:<id>:drawn` when a chart has drawn (or failed to draw) its marks.
 *
 * A mark costs a few microseconds; where the platform has no User Timing it is skipped.
 *
 * To read the marks of a load by hand (for example in a signed-in browser's developer tools):
 * `performance.getEntriesByType('mark').filter((m) => m.name.startsWith('rfm:')).map((m) => [m.name, m.startTime])`.
 */
export const TIMING_PREFIX = 'rfm:';

/** Records one stage mark. */
export function markStage(kind: 'query' | 'request' | 'chart', id: string, stage: 'sent' | 'retry' | 'failed' | 'settled' | 'drawn'): void {
  if (typeof performance === 'undefined' || typeof performance.mark !== 'function') return;
  performance.mark(`${TIMING_PREFIX}${kind}:${id}:${stage}`);
}
