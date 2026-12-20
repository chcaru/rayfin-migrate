import { aliasFormat, defineQuery, formats, tableauFormat } from '@rayfin-migrate/kit';

import text from './monthly-sales.dax?raw';

/** The rows the sheet 'Monthly Sales' draws: one per mark, as Tableau aggregates them. */
export const monthlySales = defineQuery({
  name: 'monthly-sales',
  text,
  fields: {
    sales: { column: '[SUM(Sales)]', type: 'number', title: 'Sales', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
    orderDateMonth: {
      column: '[Order Date (Start of Month)]',
      type: 'date',
      title: 'Month of Order Date',
      format: formats.monthDate,
    },
    segment: {
      column: '[Segment]',
      type: 'string',
      title: 'Segment',
      format: aliasFormat([['Corporate', 'Business']], formats.text),
    },
  },
});
