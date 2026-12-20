import { daxLiteral, defineQuery, formats } from '@rayfin-migrate/kit';

import { channelFilterValue, type DashboardParameters } from '../state/parameters';
import text from './sales-totals.dax?raw';

export const salesTotals = defineQuery({
  name: 'sales-totals',
  text,
  slots: (params: DashboardParameters) => ({ channel: daxLiteral.string(channelFilterValue(params.channel)) }),
  fields: {
    revenue: { column: '[Revenue]', type: 'number', title: 'Total revenue', format: formats.currency },
    units: { column: '[Units]', type: 'number', title: 'Units', format: formats.integer },
  },
});
