import { defineQuery, tableauFormat } from '@rayfin-migrate/kit';

import text from './packing-card.dax?raw';

/** The rows the sheet 'Packing Card' draws: one per mark, as Tableau aggregates them. */
export const packingCard = defineQuery({
  name: 'packing-card',
  text,
  fields: {
    sales: { column: '[SUM(Sales)]', type: 'number', title: 'Sales', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
    profit: { column: '[SUM(Profit)]', type: 'number', title: 'Profit', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
  },
});
