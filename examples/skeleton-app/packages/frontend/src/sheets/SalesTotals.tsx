import { KpiCard, useQuery } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { salesTotals } from '../queries/sales-totals';
import type { SheetProps } from './sheet-props';
import { SheetStatus } from './SheetStatus';

const { revenue, units } = salesTotals.fields;

/** A one-row text sheet shown as a KPI: total revenue, with units below it. */
export function SalesTotals({ parameters }: SheetProps): ReactElement {
  const state = useQuery(salesTotals, parameters);
  if (state.status !== 'success') return <SheetStatus state={state} />;
  const totals = state.rows[0];
  return (
    <KpiCard
      id="sales-totals"
      label={revenue.title}
      value={totals?.revenue ?? null}
      format={revenue.format}
      secondary={{ label: units.title, value: totals?.units ?? null, format: units.format }}
    />
  );
}
