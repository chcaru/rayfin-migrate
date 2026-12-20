import { dax, defineQuery, noVariant, tableauFormat } from '@rayfin-migrate/kit';

import { parameters } from '../state/parameters';

/** The rows the sheet 'Sales by Breakdown' draws: one per mark, as Tableau aggregates them, in each state of the inputs the query reads. The first case that holds gives the query; an unserved state names the check that reports it and the constructs why (replace it with a query to serve it). sales-by-breakdown.dax is the query in the workbook's saved state, for the tools that check it. */
export const salesByBreakdown = defineQuery({
  name: 'sales-by-breakdown',
  inputs: { breakdown: parameters.breakdown },
  query: ({ breakdown }) => {
    switch (breakdown) {
      case 'Region':
        return dax`DEFINE
    MEASURE 'Orders'[SUM(Sales)] =
        SUM('Orders'[Sales])
    VAR __result =
        SUMMARIZECOLUMNS(
            'Orders'[Region],
            "@rows", COUNTROWS('Orders'),
            "@m1", [SUM(Sales)]
        )
EVALUATE
    SELECTCOLUMNS(
        __result,
        "Region", 'Orders'[Region],
        "SUM(Sales)", [@m1]
    )
ORDER BY [Region]
`;
      case 'Segment':
        return dax`DEFINE
    MEASURE 'Orders'[SUM(Sales)] =
        SUM('Orders'[Sales])
    VAR __result =
        SUMMARIZECOLUMNS(
            'Orders'[Segment],
            "@rows", COUNTROWS('Orders'),
            "@m1", [SUM(Sales)]
        )
EVALUATE
    SELECTCOLUMNS(
        __result,
        "Segment", 'Orders'[Segment],
        "SUM(Sales)", [@m1]
    )
ORDER BY [Segment]
`.columns({ breakdownField: '[Segment]' });
      default:
        return noVariant('sales-by-breakdown');
    }
  },
  fields: {
    breakdownField: { column: '[Region]', type: 'string', title: 'Breakdown Field' },
    sales: { column: '[SUM(Sales)]', type: 'number', title: 'Sales', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
  },
});
