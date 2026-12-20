import { daxLiteral, defineQuery, formats } from '@rayfin-migrate/kit';

import { channelFilterValue, type DashboardParameters } from '../state/parameters';
import text from './revenue-by-region.dax?raw';

export const revenueByRegion = defineQuery({
  name: 'revenue-by-region',
  text,
  slots: (params: DashboardParameters) => ({ channel: daxLiteral.string(channelFilterValue(params.channel)) }),
  fields: {
    region: { column: 'Sales[Region]', type: 'string', title: 'Region' },
    revenue: { column: '[Revenue]', type: 'number', title: 'Revenue', format: formats.currency },
  },
});
