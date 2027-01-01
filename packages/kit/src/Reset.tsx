import { Fragment, useState, useSyncExternalStore, type CSSProperties, type ReactElement, type ReactNode } from 'react';
import { leftOpening, resetState, subscribeState } from './state/reset.js';

/** In the page's top padding (1.5rem), so that it covers no dashboard and moves nothing when it appears. */
const STYLE: CSSProperties = {
  position: 'absolute',
  top: '0.125rem',
  right: '1.5rem',
  height: '1.25rem',
  padding: '0 0.5rem',
  fontFamily: 'inherit',
  fontSize: '0.75rem',
  color: 'var(--color-foreground, #242424)',
  background: 'var(--color-background, #ffffff)',
  border: '1px solid var(--color-border, #e0e0e0)',
  borderRadius: 4,
  cursor: 'pointer',
};

/**
 * The app's pages, after a Reset control while the app's state is another than the one it opened in.
 * A press returns that state and mounts the pages again, which drops what they hold themselves: an
 * open panel, a mark selected on a chart without an action, a table's scroll position.
 */
export function Resettable({ children }: { readonly children?: ReactNode }): ReactElement {
  const left = useSyncExternalStore(subscribeState, leftOpening, leftOpening);
  const [opening, setOpening] = useState(0);
  const reset = (): void => {
    resetState();
    setOpening((n) => n + 1);
  };
  return (
    <>
      {left ? <button type="button" data-rfm-reset="" title="Return the app to how it opened" style={STYLE} onClick={reset}>Reset</button> : null}
      <Fragment key={opening}>{children}</Fragment>
    </>
  );
}
