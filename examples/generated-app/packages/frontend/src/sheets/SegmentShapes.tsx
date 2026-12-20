import { defaultTooltip, Layer, ScrollingTable, useQuery } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { segmentShapes } from '../queries/segment-shapes';
import { profitColors } from './profit-colors';
import { SheetStatus } from './SheetStatus';

const { segment, sales, profit, region } = segmentShapes.fields;

/** Worksheet 'Segment Shapes'. Columns: Sales (continuous). Rows: Segment (discrete). Marks: shape, colored by Profit. Its rows scroll, as in Tableau. */
export function SegmentShapes(): ReactElement {
  const state = useQuery(segmentShapes);
  if (state.status !== 'success') return <SheetStatus state={state} />;
  return (
    <ScrollingTable id="segment-shapes" data={state.rows} columns={[sales.continuous]} rows={[segment.discrete]}>
      <Layer
        mark="shape"
        color={profitColors}
        size={profit.continuous}
        shape={region.discrete}
        tooltipText={defaultTooltip(region, segment, profit, sales)}
      />
    </ScrollingTable>
  );
}
