import { Axis, Chart, formats, Layer, text, useQuery } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { monthlyUnits } from '../queries/monthly-units';
import { regionColors } from './region-colors';
import type { SheetProps } from './sheet-props';
import { SheetStatus } from './SheetStatus';

const { month, region, units } = monthlyUnits.fields;

/** Columns: Month (continuous). Rows: Units (continuous). Marks: line, colored by Region. */
export function MonthlyUnits({ parameters, highlight, onSelect }: SheetProps): ReactElement {
  const state = useQuery(monthlyUnits, parameters);
  if (state.status !== 'success') return <SheetStatus state={state} />;
  return (
    <Chart
      id="monthly-units"
      title="Units by month"
      data={state.rows}
      columns={[month.continuous]}
      rows={[units.continuous]}
      selected={highlight}
      onSelect={onSelect}
    >
      <Layer mark="line" color={regionColors} size={2} tooltip={text`${region}, ${month}: ${units} units`} />
      <Axis field={month} title={null} format={formats.month} />
      <Axis field={units} />
    </Chart>
  );
}
