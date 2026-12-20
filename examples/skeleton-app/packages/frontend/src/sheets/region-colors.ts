import { colorScale } from '@rayfin-migrate/kit';

import { monthlyUnits } from '../queries/monthly-units';

/** Region colors as the workbook assigns them; one scale shared by the line chart and its legend zone. */
export const regionColors = colorScale.categorical(monthlyUnits.fields.region.discrete, {
  members: ['North', 'South', 'East', 'West'],
  assign: { North: '#4e79a7', South: '#f28e2b', East: '#e15759', West: '#76b7b2' },
});
