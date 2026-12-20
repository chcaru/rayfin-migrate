import { Dashboard, Zone } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { ProfitGrid } from '../sheets/ProfitGrid';

import '../theme/fonts.css';

/** Worksheet 'Profit Grid' as a tab of its own: 1000 × 673 px, its cards where Tableau puts them. */
export function ProfitGridTab(): ReactElement {
  return (
    <Dashboard id="profit-grid-tab" width={1000} height={673}>
      <Zone id="profit-grid" rect={[0, 0, 1000, 673]}>
        <ProfitGrid />
      </Zone>
    </Dashboard>
  );
}
