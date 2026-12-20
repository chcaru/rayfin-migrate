import { defineParameters } from '@rayfin-migrate/kit';

/** The workbook's parameters: the inputs a viewer can change, each with the values it can take and its value in the workbook's saved state (where the app opens). The query modules that read one re-run when it changes; controls set them through `useInput`. */
export const parameters = defineParameters({
  breakdown: {
    id: 'fld:Parameters/Parameter 1',
    caption: 'Breakdown',
    type: 'string',
    domain: { kind: 'list', values: ['Region', 'Segment'] },
    default: 'Region',
  },
  asOf: {
    id: 'fld:Parameters/Parameter 2',
    caption: 'As Of',
    type: 'date',
    domain: { kind: 'any' },
    default: '2026-02-19',
  },
});
