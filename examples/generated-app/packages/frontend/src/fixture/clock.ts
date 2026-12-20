import { clock } from '@rayfin-migrate/kit';

/** The clock's reading when the plan was made (the capture's time, on the wall clock of the Tableau site's time zone): what TODAY() and NOW() return in fixture mode and in the tests. */
export const PLAN_READING = '2025-01-15T00:00:00';

// Every query that reads the clock is then the planner's text for this reading, which the fixtures
// answer, on any day. The production build does not import this module: it reads the real clock.
clock.pin(PLAN_READING);
