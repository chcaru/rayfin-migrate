import { baseStyle, Chart, Layer, text, textStyle, useQuery } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { monthlySales } from '../queries/monthly-sales';
import { segmentColors } from './segment-colors';
import { SheetStatus } from './SheetStatus';

const { sales, orderDateMonth, segment } = monthlySales.fields;

/** Text styles of the tooltips, as the workbook sets them. */
const boldIn1F3A5F = textStyle({ bold: true, color: '#1f3a5f' });
const text787878 = textStyle({ color: '#787878' });
const bold = textStyle({ bold: true });

/** Worksheet 'Monthly Sales'. Columns: Month of Order Date (continuous). Rows: Sales (continuous). Marks: line, colored by Segment. A zone that hides the worksheet's title draws it `untitled`. */
export function MonthlySales({ untitled }: { readonly untitled?: boolean }): ReactElement {
  const state = useQuery(monthlySales);
  if (state.status !== 'success') return <SheetStatus state={state} />;
  return (
    <Chart
      id="monthly-sales"
      title={untitled ? undefined : 'Monthly Sales'}
      data={state.rows}
      columns={[orderDateMonth.continuous]}
      rows={[sales.continuous]}
    >
      <Layer
        mark="line"
        color={segmentColors}
        tooltipText={text`${boldIn1F3A5F}${segment}${baseStyle}\n${text787878}Month: ${baseStyle}${orderDateMonth}\n${text787878}Sales: ${bold}${sales}`}
      />
    </Chart>
  );
}
