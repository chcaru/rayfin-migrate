import {
  Chart,
  defaultTooltip,
  dualAxis,
  Layer,
  tableauFormat,
  text,
  textStyle,
  unpivotedMeasures,
  useQuery,
} from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { salesMix } from '../queries/sales-mix';
import { SheetStatus } from './SheetStatus';

const { measureValues, avgSales, orderDateMonth, region, measureNames, segment, grain } = salesMix.fields;

/** The members of Measure Names, as the query returns them: one row each, Measure Values holding the value of each measure it shows. */
const measures = unpivotedMeasures(measureNames, measureValues, [
  { key: '[federated.golden].[sum:Sales:qk]', title: 'Sales', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
  { key: '[federated.golden].[sum:Profit:qk]', title: 'Profit', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
  { key: '[federated.golden].[avg:Sales:qk]', title: 'Avg. Sales' },
]);

/** Text styles of the tooltips, as the workbook sets them. */
const text757575 = textStyle({ color: '#757575' });
const bold = textStyle({ bold: true });

/** Worksheet 'Sales Mix'. Columns: Month of Order Date (continuous). Rows: Value and Avg. Sales (dual axis). Marks: line, colored by Region; circle, colored by Segment. */
export function SalesMix(): ReactElement {
  const state = useQuery(salesMix);
  if (state.status !== 'success') return <SheetStatus state={state} />;
  return (
    <Chart
      id="sales-mix"
      data={state.rows}
      columns={[orderDateMonth.continuous]}
      rows={[dualAxis(measures.values.continuous, avgSales.continuous)]}
      grain={grain}
    >
      <Layer
        mark="line"
        measure={measures.values}
        color={region.discrete}
        tooltipText={text`${text757575}Region:\t${bold}${region}${text757575}\nMonth of Order Date:\t${bold}${orderDateMonth}${text757575}\n${measures.names}:\t${bold}${measures.values}`}
        detail={measures.names.discrete}
        grain={1}
      />
      <Layer
        mark="circle"
        measure={avgSales}
        color={segment.discrete}
        tooltipText={defaultTooltip(segment, orderDateMonth, avgSales)}
        grain={2}
      />
    </Chart>
  );
}
