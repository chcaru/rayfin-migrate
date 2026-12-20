import { defaultTooltip, useQuery, ValueCard } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { totals } from '../queries/totals';
import { SheetStatus } from './SheetStatus';

const { sales, profit } = totals.fields;

/** Worksheet 'Totals'. A text sheet with no rows or columns, shown as a value card. */
export function Totals(): ReactElement {
  const state = useQuery(totals);
  if (state.status !== 'success') return <SheetStatus state={state} />;
  return (
    <ValueCard
      id="totals"
      data={state.rows}
      label={[sales.continuous, profit.continuous]}
      tooltipText={defaultTooltip(profit, sales)}
    />
  );
}
