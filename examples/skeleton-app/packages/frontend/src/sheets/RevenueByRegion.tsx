import { Axis, Chart, formats, Header, Layer, useQuery } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { revenueByRegion } from '../queries/revenue-by-region';
import type { SheetProps } from './sheet-props';
import { SheetStatus } from './SheetStatus';

const { region, revenue } = revenueByRegion.fields;

/** Columns: Region (discrete). Rows: Revenue (continuous). Marks: bar. */
export function RevenueByRegion({ parameters, highlight, onSelect }: SheetProps): ReactElement {
  const state = useQuery(revenueByRegion, parameters);
  if (state.status !== 'success') return <SheetStatus state={state} />;
  return (
    <Chart
      id="revenue-by-region"
      title="Revenue by region"
      data={state.rows}
      columns={[region.discrete]}
      rows={[revenue.continuous]}
      selected={highlight}
      onSelect={onSelect}
    >
      <Layer mark="bar" color="#4e79a7" tooltip={[region.discrete, revenue.continuous]} />
      <Header field={region} title={null} labelAngle={0} />
      <Axis field={revenue} format={formats.currencyCompact} />
    </Chart>
  );
}
