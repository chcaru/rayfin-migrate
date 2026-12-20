import { aliasFormat, defineQuery, formats, tableauFormat } from '@rayfin-migrate/kit';

import text from './segment-shapes.dax?raw';

/** The rows the sheet 'Segment Shapes' draws: one per mark, as Tableau aggregates them. */
export const segmentShapes = defineQuery({
  name: 'segment-shapes',
  text,
  fields: {
    segment: {
      column: '[Segment]',
      type: 'string',
      title: 'Segment',
      format: aliasFormat([['Corporate', 'Business']], formats.text),
    },
    sales: { column: '[SUM(Sales)]', type: 'number', title: 'Sales', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
    profit: { column: '[SUM(Profit)]', type: 'number', title: 'Profit', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
    region: { column: '[Region]', type: 'string', title: 'Region' },
  },
});
