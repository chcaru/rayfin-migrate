import type { CSSProperties, ReactElement } from 'react';

// What a chart shows in its plot's place when a draw ends in failure. The element carries its own
// style (an application's style sheet may not scan this library), in rem, as the app's own text is.
// An application hides or restyles it by its attribute: `[data-rfm-failure] { display: none !important; }`.

/** What a failed chart keeps in the page and does not show: the element Vega draws into. */
export const UNSEEN: CSSProperties = { visibility: 'hidden' };

const STYLE: CSSProperties = {
  boxSizing: 'border-box',
  padding: '0.5rem',
  overflow: 'auto',
  overflowWrap: 'anywhere',
  fontFamily: 'inherit',
  fontSize: '0.875rem',
  lineHeight: '1.25rem',
  color: 'var(--color-destructive, #c50f1f)',
  background: '#ffffff',
};

/** The plot's place, below a title `top` px tall; over the title's foot where less than one line is left. */
export const belowTitle = (top: number): CSSProperties => ({ position: 'absolute', left: 0, right: 0, bottom: 0, top: `min(${top}px, max(0px, 100% - 2.25rem))` });

/** States that the chart could not be drawn, and why: `message` is the library's, shown as text. */
export function ChartFailure({ message, style }: { readonly message: string; readonly style: CSSProperties }): ReactElement {
  return <div role="alert" data-rfm-failure="" style={{ ...STYLE, ...style }}>This chart could not be drawn. {message}</div>;
}
