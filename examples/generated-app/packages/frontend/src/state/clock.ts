import { clock } from '@rayfin-migrate/kit';

/** TODAY() and NOW() read the clock in the time zone of the Tableau site the workbook was published to (the plan's, UTC), never the viewer's: the app reads it there, from one reading at page load. The query modules that read the clock import it from here, so the zone is set before the first reading. */
clock.setZone('UTC');

export { clock };
