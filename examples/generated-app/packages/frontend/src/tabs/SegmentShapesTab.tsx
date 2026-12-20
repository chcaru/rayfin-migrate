import { Dashboard, Zone } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { SheetLegend, SheetShapeLegend, SheetSizeLegend } from '../components/SheetLegend';
import { segmentShapes } from '../queries/segment-shapes';
import { profitColors } from '../sheets/profit-colors';
import { SegmentShapes } from '../sheets/SegmentShapes';

import '../theme/fonts.css';

/** Worksheet 'Segment Shapes' as a tab of its own: 1000 × 673 px, its cards where Tableau puts them. */
export function SegmentShapesTab(): ReactElement {
  return (
    <Dashboard id="segment-shapes-tab" width={1000} height={673}>
      <Zone id="segment-shapes" rect={[0, 0, 835, 673]}>
        <SegmentShapes />
      </Zone>
      <Zone id="legend-4-2" rect={[835, 0, 165, 59]}>
        <SheetLegend
          id="legend-4-2"
          query={segmentShapes}
          scale={profitColors}
          measures={[segmentShapes.fields.sales]}
        />
      </Zone>
      <Zone id="legend-5" rect={[835, 59, 165, 123]}>
        <SheetSizeLegend
          id="legend-5"
          query={segmentShapes}
          field={segmentShapes.fields.profit.continuous}
          mark="shape"
          measures={[segmentShapes.fields.sales]}
        />
      </Zone>
      <Zone id="legend-6" rect={[835, 182, 165, 67]}>
        <SheetShapeLegend
          id="legend-6"
          query={segmentShapes}
          field={segmentShapes.fields.region.discrete}
          measures={[segmentShapes.fields.sales]}
        />
      </Zone>
    </Dashboard>
  );
}
