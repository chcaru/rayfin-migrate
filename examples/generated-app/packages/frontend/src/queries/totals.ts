import { dax, defineQuery, hasNull, keepsAll, noVariant, optional, tableauFormat, unserved } from '@rayfin-migrate/kit';

import { filters } from '../state/filters';

/** The rows the sheet 'Totals' draws: one per mark, as Tableau aggregates them, in each state of the inputs the query reads. The first case that holds gives the query; an unserved state names the check that reports it and the constructs why (replace it with a query to serve it). totals.dax is the query in the workbook's saved state, for the tools that check it. */
export const totals = defineQuery({
  name: 'totals',
  inputs: { filterTotalsByRegion: filters.filterTotalsByRegion },
  query: ({ filterTotalsByRegion }) => {
    if (!hasNull(filterTotalsByRegion)) {
      return dax`DEFINE
    MEASURE 'Orders'[SUM(Profit)] =
        SUM('Orders'[Profit])
    MEASURE 'Orders'[SUM(Sales)] =
        SUM('Orders'[Sales])
${optional(
  !keepsAll(filterTotalsByRegion),
  () => dax`    VAR __filter1 =
        ${dax.members("'Orders'[Region]", filterTotalsByRegion)}
`,
)}    VAR __result =
        SUMMARIZECOLUMNS(
            ${optional(
              !keepsAll(filterTotalsByRegion),
              dax`__filter1,
            `,
            )}"@rows", COUNTROWS('Orders'),
            "@m1", [SUM(Profit)],
            "@m2", [SUM(Sales)]
        )
EVALUATE
    SELECTCOLUMNS(
        __result,
        "SUM(Profit)", [@m1],
        "SUM(Sales)", [@m2]
    )
`;
    }
    if (hasNull(filterTotalsByRegion)) {
      return unserved('module:action:actfilter:Totals/Action1_Region has null is true', ['actionFilter']);
    }
    return noVariant('totals');
  },
  fields: {
    sales: { column: '[SUM(Sales)]', type: 'number', title: 'Sales', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
    profit: { column: '[SUM(Profit)]', type: 'number', title: 'Profit', format: tableauFormat('c"$"#,##0;-"$"#,##0') },
  },
});
