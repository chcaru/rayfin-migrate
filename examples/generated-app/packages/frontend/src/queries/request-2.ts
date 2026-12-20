import { defineRequest } from '@rayfin-migrate/kit';

import { fused1 } from './fused-1';

/** What one dashboard sends together: each issuer its statement in the current state (a fused module its query, or its members theirs), combined into one text, the cached and those in flight left out. A sheet whose statement fails fails alone. */
export const request2 = defineRequest({
  name: 'request-2',
  issuers: [fused1],
});
