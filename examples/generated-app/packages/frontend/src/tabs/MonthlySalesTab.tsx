import { Dashboard, Zone } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { SheetLegend } from '../components/SheetLegend';
import { monthlySales } from '../queries/monthly-sales';
import { MonthlySales } from '../sheets/MonthlySales';
import { segmentColors } from '../sheets/segment-colors';

import '../theme/fonts.css';

/** Worksheet 'Monthly Sales' as a tab of its own: 1000 × 673 px, its cards where Tableau puts them. */
export function MonthlySalesTab(): ReactElement {
  return (
    <Dashboard id="monthly-sales-tab" width={1000} height={673}>
      <Zone id="monthly-sales" rect={[0, 0, 835, 673]}>
        <MonthlySales />
      </Zone>
      <Zone id="legend-4" rect={[835, 0, 165, 86]}>
        <SheetLegend
          id="legend-4"
          query={monthlySales}
          scale={segmentColors}
          measures={[monthlySales.fields.sales, monthlySales.fields.orderDateMonth]}
        />
      </Zone>
    </Dashboard>
  );
}
