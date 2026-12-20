import { vi } from 'vitest';

import './Details.test';

// The dashboards whose sheets read the clock, tested again on another day: the tests read the clock the plan read
// (`fixture/clock.ts`, imported by `setup.ts`), never the date they run on, so that what a sheet asks for is what
// its fixture answers on any day. Hoisted above the imports, so that no module reads the date before it moves.
vi.hoisted(() => {
  vi.setSystemTime(Date.now() + 366 * 24 * 60 * 60 * 1000);
});
