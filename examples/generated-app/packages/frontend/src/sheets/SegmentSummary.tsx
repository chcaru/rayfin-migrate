import {
  Divider,
  Header,
  Layer,
  ScrollingTable,
  tableauFormat,
  text,
  textStyle,
  unpivotedMeasures,
  useQuery,
} from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { segmentSummary } from '../queries/segment-summary';
import { SheetStatus } from './SheetStatus';

const { segment, measureNames, measureValues } = segmentSummary.fields;

/** The members of Measure Names, as the query returns them: one row each, Measure Values holding the value of each measure it shows. */
const measures = unpivotedMeasures(measureNames, measureValues, [
  { key: '[federated.golden].[sum:Sales:qk]', title: 'Sales', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
  { key: '[federated.golden].[sum:Profit:qk]', title: 'Profit', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
]);

/** Text styles of the tooltips, as the workbook sets them. */
const text757575 = textStyle({ color: '#757575' });
const bold = textStyle({ bold: true });

/** Worksheet 'Segment Summary'. Columns: Measure Names (discrete). Rows: Segment (discrete). Marks: text. Its rows scroll, as in Tableau. */
export function SegmentSummary(): ReactElement {
  const state = useQuery(segmentSummary);
  if (state.status !== 'success') return <SheetStatus state={state} />;
  return (
    <ScrollingTable
      id="segment-summary"
      title="Segment Summary"
      data={state.rows}
      columns={[measures.names.discrete]}
      rows={[segment.discrete]}
    >
      <Layer
        mark="text"
        label={measures.values.continuous}
        tooltipText={text`${text757575}Segment:\t${bold}${segment}${text757575}\n${measures.names}:\t${bold}${measures.values}`}
      />
      <Header field={measures.names} title={null} />
      <Divider shelf="rows" edges="both" />
    </ScrollingTable>
  );
}
