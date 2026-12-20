import type { QueryState } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

/** Loading, unserved, not migrated and error placeholder shared by the sheets; `null` once rows are available. */
export function SheetStatus<R>({ state }: { readonly state: QueryState<R> }): ReactElement | null {
  if (state.status === 'loading' && state.retrying !== undefined) {
    return <div className="p-2 text-sm text-muted-foreground">The data service is busy. Trying again…</div>;
  }
  if (state.status === 'loading') {
    return <div className="p-2 text-sm text-muted-foreground">Loading…</div>;
  }
  if (state.status === 'unserved') {
    // The query does not serve this state of the inputs: nothing was sent. The check names the
    // case in the query module, the constructs why the planner refused it.
    return (
      <div role="status" className="p-2 text-sm text-muted-foreground">
        This view is not available for the current selection ({state.check}: {state.constructs.join(', ')}).
      </div>
    );
  }
  if (state.status === 'unwritten') {
    // The sheet's query is not written yet: nothing was sent.
    return (
      <div role="status" className="p-2 text-sm text-muted-foreground">
        This view is not migrated yet: its query has not been written.
      </div>
    );
  }
  if (state.status === 'error') {
    return (
      <div role="alert" className="p-2 text-sm text-destructive">
        {state.error.message}
      </div>
    );
  }
  return null;
}
