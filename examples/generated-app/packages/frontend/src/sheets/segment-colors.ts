import { colorScale } from '@rayfin-migrate/kit';

import { monthlySales } from '../queries/monthly-sales';

/** Colors of Segment in the default palette; shared by the sheet 'Monthly Sales' and its legend. */
export const segmentColors = colorScale.categorical(monthlySales.fields.segment.discrete);
