import type { Selection } from '@rayfin-migrate/kit';

import type { DashboardParameters } from '../state/parameters';

/** What the dashboard passes every sheet: its parameters, and the highlight it shares across sheets. */
export interface SheetProps {
  readonly parameters: DashboardParameters;
  /** Marks to highlight; the others are dimmed. */
  readonly highlight?: Selection | undefined;
  /** Called with the marks the user selects in this sheet. */
  readonly onSelect?: ((selection: Selection) => void) | undefined;
}
