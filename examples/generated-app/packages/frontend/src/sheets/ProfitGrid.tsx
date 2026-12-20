import { defaultTooltip, Divider, Header, Layer, ScrollingTable, useQuery } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { profitGrid } from '../queries/profit-grid';
import { SheetStatus } from './SheetStatus';

const { yearOfOrderDate, segment, region, quarterOfOrderDate, profit } = profitGrid.fields;

/** Worksheet 'Profit Grid'. Columns: Quarter of Order Date (discrete), Profit (continuous). Rows: Year of Order Date (discrete), Segment (discrete), Region (discrete). Marks: bar. Its rows scroll, as in Tableau. */
export function ProfitGrid(): ReactElement {
  const state = useQuery(profitGrid);
  if (state.status !== 'success') return <SheetStatus state={state} />;
  return (
    <ScrollingTable
      id="profit-grid"
      data={state.rows}
      columns={[quarterOfOrderDate.discrete, profit.continuous]}
      rows={[yearOfOrderDate.discrete, segment.discrete, region.discrete]}
    >
      <Layer
        mark="bar"
        tooltipText={defaultTooltip(region, segment, quarterOfOrderDate, yearOfOrderDate, profit)}
        band={0.75}
      />
      <Header field={yearOfOrderDate} order={{ by: 'member' }} />
      <Header field={quarterOfOrderDate} order={{ by: 'member' }} />
      <Divider shelf="rows" level={2} />
    </ScrollingTable>
  );
}
