import { dax, defineFused, fused, hasNull, keepsAll, unfused } from '@rayfin-migrate/kit';

import { filters } from '../state/filters';
import { monthlySales } from './monthly-sales';
import { salesByRegion } from './sales-by-region';
import { totals } from './totals';

/** The sheets monthly-sales, sales-by-region, totals of one dashboard answered by one query: each draws its rows (its `[@grain]`) and its columns out of the result, under its own names, so that its chart is the same as from its own query. In a state where the group is `unfused`, each sends its own. */
export const fused1 = defineFused({
  name: 'fused-1',
  members: [monthlySales, salesByRegion, totals],
  inputs: { filterTotalsByRegion: filters.filterTotalsByRegion },
  query: ({ filterTotalsByRegion }) => {
    if (keepsAll(filterTotalsByRegion) && !hasNull(filterTotalsByRegion)) {
      return fused(
        dax`DEFINE
    MEASURE 'Orders'[SUM(Sales)] =
        SUM('Orders'[Sales])
    MEASURE 'Orders'[SUM(Profit)] =
        SUM('Orders'[Profit])
    VAR __grain1 =
        SUMMARIZECOLUMNS(
            'Orders'[Order Date (Start of Month)],
            'Orders'[Segment],
            "@rows", COUNTROWS('Orders'),
            "@m1", [SUM(Sales)]
        )
    VAR __grain2 =
        SUMMARIZECOLUMNS(
            'Orders'[Region],
            "@rows", COUNTROWS('Orders'),
            "@m1", [SUM(Sales)]
        )
    VAR __grain3 =
        SUMMARIZECOLUMNS(
            "@rows", COUNTROWS('Orders'),
            "@m1", [SUM(Sales)],
            "@m2", [SUM(Profit)]
        )
    VAR __result =
        UNION(
            SELECTCOLUMNS(
                __grain1,
                "@grain", 1,
                "@g1", 'Orders'[Order Date (Start of Month)],
                "@g2", 'Orders'[Segment],
                "@g3", CONVERT(BLANK(), STRING),
                "@rows", [@rows],
                "@m1", [@m1],
                "@m2", CONVERT(BLANK(), DOUBLE)
            ),
            SELECTCOLUMNS(
                __grain2,
                "@grain", 2,
                "@g1", CONVERT(BLANK(), DATETIME),
                "@g2", CONVERT(BLANK(), STRING),
                "@g3", 'Orders'[Region],
                "@rows", [@rows],
                "@m1", [@m1],
                "@m2", CONVERT(BLANK(), DOUBLE)
            ),
            SELECTCOLUMNS(
                __grain3,
                "@grain", 3,
                "@g1", CONVERT(BLANK(), DATETIME),
                "@g2", CONVERT(BLANK(), STRING),
                "@g3", CONVERT(BLANK(), STRING),
                "@rows", [@rows],
                "@m1", [@m1],
                "@m2", [@m2]
            )
        )
EVALUATE
    SELECTCOLUMNS(
        __result,
        "Order Date (Start of Month)", [@g1],
        "Segment", [@g2],
        "Region", [@g3],
        "SUM(Sales)", [@m1],
        "SUM(Profit)", [@m2],
        "@grain", [@grain]
    )
ORDER BY [@grain], [Order Date (Start of Month)], [Segment], [Region]
`,
        [
          {
            query: monthlySales,
            grain: 1,
            columns: [
              ['Order Date (Start of Month)', 'Order Date (Start of Month)'],
              ['Segment', 'Segment'],
              ['SUM(Sales)', 'SUM(Sales)'],
            ],
          },
          {
            query: salesByRegion,
            grain: 2,
            columns: [
              ['Region', 'Region'],
              ['SUM(Sales)', 'SUM(Sales)'],
            ],
          },
          {
            query: totals,
            grain: 3,
            columns: [
              ['SUM(Profit)', 'SUM(Profit)'],
              ['SUM(Sales)', 'SUM(Sales)'],
            ],
          },
        ],
      );
    }
    return unfused();
  },
});
