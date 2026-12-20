import { QueryProvider, type QueryRequests } from '@rayfin-migrate/kit';
import type { ReactElement } from 'react';

import { executeSemanticModelQuery, sendSemanticModelRequest } from './lib/semantic-model';
import { requests } from './queries/requests';
import { Workbook } from './Workbook';

/**
 * What each dashboard sends together (`queries/requests.ts`): the queries its sheets want at one
 * moment go to the model as one request. `?requests=off` sends every query alone instead.
 */
const together: QueryRequests | undefined =
  new URLSearchParams(window.location.search).get('requests') === 'off'
    ? undefined
    : { modules: requests, transport: sendSemanticModelRequest };

/** The workbook as an app: its dashboards, every query read through the app's connector. */
export default function App(): ReactElement {
  return (
    <QueryProvider executor={executeSemanticModelQuery} requests={together}>
      <Workbook />
    </QueryProvider>
  );
}
