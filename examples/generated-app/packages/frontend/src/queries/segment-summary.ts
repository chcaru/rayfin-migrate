import { aliasFormat, dax, defineQuery, formats } from '@rayfin-migrate/kit';

import { clock } from '../state/clock';

/** The rows the sheet 'Segment Summary' draws: one per mark, as Tableau aggregates them, in each state of the inputs the query reads. The first case that holds gives the query; an unserved state names the check that reports it and the constructs why (replace it with a query to serve it). segment-summary.dax is the query in the workbook's saved state, for the tools that check it. */
export const segmentSummary = defineQuery({
  name: 'segment-summary',
  inputs: { today: clock.today },
  query: ({ today }) => {
    return dax`DEFINE
    MEASURE 'Orders'[SUM(Profit)] =
        SUM('Orders'[Profit])
    MEASURE 'Orders'[SUM(Sales)] =
        SUM('Orders'[Sales])
    VAR __filter1 =
        FILTER(ALL('Orders'[Order Date]), NOT ISBLANK('Orders'[Order Date]) && 'Orders'[Order Date] <= ${dax.date(today)})
    VAR __result =
        SUMMARIZECOLUMNS(
            'Orders'[Segment],
            __filter1,
            "@rows", COUNTROWS('Orders'),
            "@m1", [SUM(Profit)],
            "@m2", [SUM(Sales)]
        )
EVALUATE
    UNION(
        SELECTCOLUMNS(
            __result,
            "Segment", 'Orders'[Segment],
            "Measure Names", "[federated.golden].[sum:Sales:qk]",
            "Measure Values", [@m2]
        ),
        SELECTCOLUMNS(
            __result,
            "Segment", 'Orders'[Segment],
            "Measure Names", "[federated.golden].[sum:Profit:qk]",
            "Measure Values", [@m1]
        )
    )
ORDER BY [Segment], [Measure Names]
`;
  },
  fields: {
    segment: {
      column: '[Segment]',
      type: 'string',
      title: 'Segment',
      format: aliasFormat([['Corporate', 'Business']], formats.text),
    },
    measureNames: { column: '[Measure Names]', type: 'string', title: 'Measure Names' },
    measureValues: { column: '[Measure Values]', type: 'number', title: 'Value' },
  },
});
