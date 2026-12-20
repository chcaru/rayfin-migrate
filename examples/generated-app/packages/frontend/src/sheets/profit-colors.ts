import { colorScale } from '@rayfin-migrate/kit';

import { segmentShapes } from '../queries/segment-shapes';

/** Colors of Profit on the library's default ramp; shared by the sheet 'Segment Shapes' and its legend. */
export const profitColors = colorScale.sequential(segmentShapes.fields.profit.continuous);
