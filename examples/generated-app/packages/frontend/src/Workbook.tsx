import { dashboardHref, useDashboardRoute } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { Details } from './dashboards/Details';
import { Overview } from './dashboards/Overview';
import { MonthlySalesTab } from './tabs/MonthlySalesTab';
import { PackingCardTab } from './tabs/PackingCardTab';
import { ProfitGridTab } from './tabs/ProfitGridTab';
import { SalesMixTab } from './tabs/SalesMixTab';
import { SegmentShapesTab } from './tabs/SegmentShapesTab';

const pages = [
  { id: 'overview', name: 'Overview' },
  { id: 'details', name: 'Details' },
  { id: 'monthly-sales-tab', name: 'Monthly Sales' },
  { id: 'sales-mix-tab', name: 'Sales Mix' },
  { id: 'profit-grid-tab', name: 'Profit Grid' },
  { id: 'segment-shapes-tab', name: 'Segment Shapes' },
  { id: 'packing-card-tab', name: 'Packing Card' },
];

function Current({ id }: { readonly id: string }): ReactElement {
  switch (id) {
    case 'details':
      return <Details />;
    case 'monthly-sales-tab':
      return <MonthlySalesTab />;
    case 'sales-mix-tab':
      return <SalesMixTab />;
    case 'profit-grid-tab':
      return <ProfitGridTab />;
    case 'segment-shapes-tab':
      return <SegmentShapesTab />;
    case 'packing-card-tab':
      return <PackingCardTab />;
    default:
      return <Overview />;
  }
}

/** The workbook's dashboards and worksheet tabs in tab order, one at a time: the page's hash (`#<page id>`) names the one shown. */
export function Workbook(): ReactElement {
  const shown = useDashboardRoute(pages.map((page) => page.id));
  return (
    <main className="flex min-h-screen flex-col items-center gap-4 overflow-auto bg-background p-6 text-foreground">
      <nav aria-label="Sheets" className="flex gap-4 text-sm">
        {pages.map((page) => (
          <a key={page.id} href={dashboardHref(page.id)} aria-current={page.id === shown ? 'page' : undefined}>
            {page.name}
          </a>
        ))}
      </nav>
      <Current id={shown} />
    </main>
  );
}
