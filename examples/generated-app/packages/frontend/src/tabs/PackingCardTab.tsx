import { Dashboard, Zone } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { PackingCard } from '../sheets/PackingCard';

import '../theme/fonts.css';

/** Worksheet 'Packing Card' as a tab of its own: 1000 × 800 px, its cards where Tableau puts them. */
export function PackingCardTab(): ReactElement {
  return (
    <Dashboard id="packing-card-tab" width={1000} height={800}>
      <Zone id="packing-card" rect={[0, 0, 1000, 800]}>
        <PackingCard />
      </Zone>
    </Dashboard>
  );
}
