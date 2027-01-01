import { snapshot } from '@rayfin-migrate/kit';
import { waitFor } from '@testing-library/react';

/** How long a test waits for a page to finish drawing: long enough for a loaded machine, so that reaching it means something never drew. */
export const DRAW_CEILING = 60_000;

/** Waits until each chart named has rendered or failed. */
export function sheetsDrawn(container: HTMLElement, ids: readonly string[]): Promise<void> {
  return untilDrawn(container, 'sheets', ids, () => snapshot().charts.filter((chart) => chart.status !== 'pending'));
}

/** Waits until each component named is shown. */
export function componentsShown(container: HTMLElement, ids: readonly string[]): Promise<void> {
  return untilDrawn(container, 'components', ids, () => snapshot().components);
}

/**
 * Waits until nothing named is still drawing: each has drawn, or its zone shows that its query
 * failed or was not served, which no wait changes. If the ceiling passes first, the error says how
 * many had not drawn and which.
 */
async function untilDrawn(
  container: HTMLElement,
  noun: string,
  ids: readonly string[],
  drawn: () => readonly { readonly id: string }[],
): Promise<void> {
  const wontDraw = (id: string): boolean =>
    container.querySelector(
      `[data-rfm-zone="${id}"] [role="alert"]:not([data-rfm-failure]), [data-rfm-zone="${id}"] [role="status"]`,
    ) !== null;
  const stillDrawing = (): string[] => {
    const done = new Set(drawn().map(({ id }) => id));
    return ids.filter((id) => !done.has(id) && !wontDraw(id));
  };
  await waitFor(
    () => {
      if (stillDrawing().length > 0) throw new Error('still drawing');
    },
    {
      timeout: DRAW_CEILING,
      onTimeout: () => {
        const left = stillDrawing();
        return new Error(
          `${left.length} of ${ids.length} ${noun} had not drawn after ${DRAW_CEILING / 1000} s: ${left.join(', ')}`,
        );
      },
    },
  );
}
