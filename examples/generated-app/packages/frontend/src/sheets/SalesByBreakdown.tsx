import { defaultTooltip, Layer, ScrollingTable, useQuery } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { salesByBreakdown } from '../queries/sales-by-breakdown';
import { SheetStatus } from './SheetStatus';

const { breakdownField, sales } = salesByBreakdown.fields;

/** Worksheet 'Sales by Breakdown'. Columns: Sales (continuous). Rows: Breakdown Field (discrete). Marks: bar. Its rows scroll, as in Tableau. */
export function SalesByBreakdown(): ReactElement {
  const state = useQuery(salesByBreakdown);
  if (state.status !== 'success') return <SheetStatus state={state} />;
  return (
    <ScrollingTable
      id="sales-by-breakdown"
      title="Sales by Breakdown"
      data={state.rows}
      columns={[sales.continuous]}
      rows={[breakdownField.discrete]}
    >
      <Layer mark="bar" tooltipText={defaultTooltip(breakdownField, sales)} band={0.75} />
    </ScrollingTable>
  );
}
