import { QueryProvider } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { SalesOverview } from './dashboards/SalesOverview';
import { executeSemanticModelQuery } from './lib/semantic-model';

/** One workbook, one app: the dashboards it publishes, all reading through the app's connector. */
export default function App(): ReactElement {
  return (
    <QueryProvider executor={executeSemanticModelQuery}>
      <main className="flex min-h-screen items-start justify-center overflow-auto bg-background p-6 text-foreground">
        <SalesOverview />
      </main>
    </QueryProvider>
  );
}
