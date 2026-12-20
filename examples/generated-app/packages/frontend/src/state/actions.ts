import { defineFilterAction, selectOn } from '@rayfin-migrate/kit';
import { filters } from './filters';

/** The workbook's actions: what selecting marks on a chart changes. A filter action sets filters of `state/filters.ts` to the selected marks, a parameter action sets a parameter of `state/parameters.ts` from them; an action the app does not answer refuses the selection by name. Each `selectOn` registers a chart's actions so the selection store can apply them together. */

/** Filter action 'Filter Totals by Region': selecting marks on 'Sales by Region' filters one target to them, by the fields each pane carries (pane numbers as Tableau's; a pane listing `absent` fields refuses the selection). Clearing the selection shows every row. The `target` and `fields` IDs name the worksheet and its fields so another action can release its filter. */
export const filterTotalsByRegion = defineFilterAction({
  id: 'action:Action1_Region',
  caption: 'Filter Totals by Region',
  sources: {
    'sales-by-region': { 0: ['region'] },
  },
  targets: [
    {
      filter: filters.filterTotalsByRegion,
      clearing: 'showAll',
      target: 'ws:Totals',
      fields: ['fld:federated.golden/Region'],
    },
  ],
});

/** What selecting marks on 'Sales by Region' changes: each mark through the pane its layer draws (by layer: 0). */
export const salesByRegionSelection = selectOn('sales-by-region', [0], [filterTotalsByRegion]);
