import { defineQuery, tableauFormat } from '@rayfin-migrate/kit';

import text from './sales-by-region.dax?raw';

/** The rows the sheet 'Sales by Region' draws: one per mark, as Tableau aggregates them. */
export const salesByRegion = defineQuery({
  name: 'sales-by-region',
  text,
  fields: {
    region: { column: '[Region]', type: 'string', title: 'Region' },
    sales: { column: '[SUM(Sales)]', type: 'number', title: 'Sales', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
  },
});
