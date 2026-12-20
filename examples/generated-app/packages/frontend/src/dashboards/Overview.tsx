import { Dashboard, ImageZone, SelectionScope, TextBlock, Zone } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import logo from '../assets/logo.svg';
import { SheetLegend } from '../components/SheetLegend';
import { Unsupported } from '../components/Unsupported';
import { monthlySales } from '../queries/monthly-sales';
import { MonthlySales } from '../sheets/MonthlySales';
import { SalesByRegion } from '../sheets/SalesByRegion';
import { segmentColors } from '../sheets/segment-colors';
import { Totals } from '../sheets/Totals';

import '../theme/fonts.css';

/** Dashboard 'Overview': 1000 × 700 px, zones at absolute positions as the workbook lays them out. */
export function Overview(): ReactElement {
  return (
    <Dashboard id="overview" width={1000} height={700}>
      <SelectionScope sheets={['totals', 'sales-by-region', 'monthly-sales']}>
        <Zone id="image-4" rect={[0, 0, 100, 84]}>
          <ImageZone id="image-4" src={logo} alt="" fit="none" center />
        </Zone>
        <Zone id="text-5" rect={[100, 0, 900, 84]} margin={8}>
          <TextBlock
            id="text-5"
            paragraphs={[
              { runs: [{ text: 'Orders overview', bold: true, fontSize: 18, color: '#1f3a5f' }] },
              {
                runs: [
                  {
                    text: 'Sales and profit by region, segment and month. All figures are invented.',
                    color: '#5b6b7b',
                  },
                ],
              },
            ]}
          />
        </Zone>
        <Zone id="totals" rect={[0, 84, 340, 140]}>
          <Totals />
        </Zone>
        <Zone id="sales-by-region" rect={[0, 224, 340, 476]}>
          <SalesByRegion />
        </Zone>
        <Zone id="monthly-sales" rect={[340, 84, 500, 616]}>
          <MonthlySales untitled />
        </Zone>
        <Zone id="legend-12" rect={[840, 84, 160, 210]}>
          <SheetLegend
            id="legend-12"
            query={monthlySales}
            scale={segmentColors}
            measures={[monthlySales.fields.sales, monthlySales.fields.orderDateMonth]}
          />
        </Zone>
        <Zone id="object-13" rect={[840, 294, 160, 406]}>
          <Unsupported id="object-13" label="Web page" />
        </Zone>
      </SelectionScope>
    </Dashboard>
  );
}
