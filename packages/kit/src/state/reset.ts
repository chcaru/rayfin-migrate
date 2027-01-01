/**
 * The state the app opened in, for the Reset control and the state probe: every parameter and
 * filter, each chart's selection and each highlight.
 */
import { highlights } from './highlights.js';
import { inputs } from './inputs.js';
import { resetSelections, selectionsHeld, subscribeSelections } from './selection.js';

/** Returns the app's state to how it opened. What a page holds itself is the caller's to drop. */
export function resetState(): void {
  inputs.reset();
  highlights.reset();
  resetSelections();
}

/**
 * Whether the app's state is another than the one it opened in. A highlight is not asked for: it
 * starts and ends with the selection of its source.
 */
export function leftOpening(): boolean {
  return inputs.moved || selectionsHeld();
}

/** Calls `listener` after each change {@link leftOpening} can follow; returns the unsubscribe. */
export function subscribeState(listener: () => void): () => void {
  const ends = [inputs.subscribeAll(listener), subscribeSelections(listener)];
  return () => { for (const end of ends) end(); };
}
