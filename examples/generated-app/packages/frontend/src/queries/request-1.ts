import { defineRequest } from '@rayfin-migrate/kit';

import { salesByBreakdown } from './sales-by-breakdown';
import { segmentSummary } from './segment-summary';

/** What one dashboard sends together: each issuer its statement in the current state (a fused module its query, or its members theirs), combined into one text, the cached and those in flight left out. A sheet whose statement fails fails alone. */
export const request1 = defineRequest({
  name: 'request-1',
  issuers: [salesByBreakdown, segmentSummary],
});
