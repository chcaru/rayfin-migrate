import {
  average,
  defaultTooltip,
  Layer,
  maximum,
  minimum,
  ReferenceBand,
  ReferenceLine,
  ScrollingTable,
  useQuery,
  useSelectOn,
} from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { salesByRegion } from '../queries/sales-by-region';
import { salesByRegionSelection } from '../state/actions';
import { SheetStatus } from './SheetStatus';

const { region, sales } = salesByRegion.fields;

/** Worksheet 'Sales by Region'. Columns: Sales (continuous). Rows: Region (discrete). Marks: bar. With a reference line at the average of Sales across the table. With a reference band from the minimum of Sales to the maximum of Sales across the table. Its rows scroll, as in Tableau. */
export function SalesByRegion(): ReactElement {
  const state = useQuery(salesByRegion);
  const { selected, onSelect } = useSelectOn(salesByRegionSelection);
  if (state.status !== 'success') return <SheetStatus state={state} />;
  return (
    <ScrollingTable
      id="sales-by-region"
      data={state.rows}
      columns={[sales.continuous]}
      rows={[region.discrete]}
      selected={selected}
      onSelect={onSelect}
    >
      <Layer mark="bar" tooltipText={defaultTooltip(region, sales)} band={0.75} />
      <ReferenceLine
        axis={sales}
        value={average(sales.continuous)}
        scope="table"
        color="#555555"
        width={2}
        pattern="dotted"
      />
      <ReferenceBand
        axis={sales}
        from={minimum(sales.continuous)}
        to={maximum(sales.continuous)}
        scope="table"
        color="#e6e6e6"
        opacity={1}
        edges={{ color: '#898989', pattern: 'dashed' }}
      />
    </ScrollingTable>
  );
}
