import type { RequestDefinition } from '@rayfin-migrate/kit';

import { request1 } from './request-1';
import { request2 } from './request-2';

/** The app's requests, one or more per dashboard: a query one of them holds is sent as its statement, with the others wanted at the same moment. */
export const requests: readonly RequestDefinition[] = [request1, request2];
