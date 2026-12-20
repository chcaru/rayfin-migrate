import { aliasFormat, defineQuery, formats, tableauFormat } from '@rayfin-migrate/kit';

import text from './profit-grid.dax?raw';

/** The rows the sheet 'Profit Grid' draws: one per mark, as Tableau aggregates them. */
export const profitGrid = defineQuery({
  name: 'profit-grid',
  text,
  fields: {
    yearOfOrderDate: {
      column: '[Order Date (Year)]',
      type: 'number',
      role: 'dimension',
      title: 'Year of Order Date',
      format: formats.wholeNumber,
    },
    segment: {
      column: '[Segment]',
      type: 'string',
      title: 'Segment',
      format: aliasFormat([['Corporate', 'Business']], formats.text),
    },
    region: { column: '[Region]', type: 'string', title: 'Region' },
    quarterOfOrderDate: {
      column: '[Order Date (Quarter)]',
      type: 'number',
      role: 'dimension',
      title: 'Quarter of Order Date',
      format: formats.quarterPart,
    },
    profit: { column: '[SUM(Profit)]', type: 'number', title: 'Profit', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
  },
});
