import { aliasFormat, defineQuery, formats, tableauFormat } from '@rayfin-migrate/kit';

import text from './sales-mix.dax?raw';

/** The rows the sheet 'Sales Mix' draws: one per mark, as Tableau aggregates them. */
export const salesMix = defineQuery({
  name: 'sales-mix',
  text,
  fields: {
    measureValues: { column: '[Measure Values]', type: 'number', title: 'Value' },
    avgSales: {
      column: '[AVG(Sales)]',
      type: 'number',
      title: 'Avg. Sales',
      format: tableauFormat('c"$"#,##0;-"$"#,##0'),
    },
    orderDateMonth: {
      column: '[Order Date (Start of Month)]',
      type: 'date',
      title: 'Month of Order Date',
      format: formats.monthDate,
    },
    region: { column: '[Region]', type: 'string', title: 'Region' },
    measureNames: { column: '[Measure Names]', type: 'string', title: 'Measure Names' },
    segment: {
      column: '[Segment]',
      type: 'string',
      title: 'Segment',
      format: aliasFormat([['Corporate', 'Business']], formats.text),
    },
    grain: { column: '[@grain]', type: 'number', role: 'dimension', title: 'Grain' },
  },
});
