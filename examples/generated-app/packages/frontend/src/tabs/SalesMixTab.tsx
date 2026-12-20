import { Dashboard, Zone } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { SalesMix } from '../sheets/SalesMix';

import '../theme/fonts.css';

/** Worksheet 'Sales Mix' as a tab of its own: 1000 × 673 px, its cards where Tableau puts them. */
export function SalesMixTab(): ReactElement {
  return (
    <Dashboard id="sales-mix-tab" width={1000} height={673}>
      <Zone id="sales-mix" rect={[0, 0, 1000, 673]}>
        <SalesMix />
      </Zone>
    </Dashboard>
  );
}
