import { daxLiteral, defineQuery, formats } from '@rayfin-migrate/kit';

import { channelFilterValue, type DashboardParameters } from '../state/parameters';
import text from './monthly-units.dax?raw';

export const monthlyUnits = defineQuery({
  name: 'monthly-units',
  text,
  slots: (params: DashboardParameters) => ({ channel: daxLiteral.string(channelFilterValue(params.channel)) }),
  fields: {
    month: { column: 'Sales[Month]', type: 'date', title: 'Month', format: formats.monthYear },
    region: { column: 'Sales[Region]', type: 'string', title: 'Region' },
    units: { column: '[Units]', type: 'number', title: 'Units', format: formats.integer },
  },
});
