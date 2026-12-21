import { useCallback, useLayoutEffect, useRef, useState, type ReactElement, type ReactNode, type UIEvent } from 'react';

// Browsers cap element height. Beyond this travel, one pixel can move by more than one row.
const MAX_TRAVEL = 8_000_000;

export function useScrollWindow(height: number, lineHeight: number, total: number, chromeHeight: number, available = true) {
  const shown = available ? Math.max(1, Math.floor((height - chromeHeight) / lineHeight)) : 0;
  const last = Math.max(0, total - shown);
  const travel = Math.min(last * lineHeight, MAX_TRAVEL);
  const scrolls = available && total > shown;
  const scroller = useRef<HTMLDivElement>(null);
  const [first, setFirst] = useState(0);
  const [gutter, setGutter] = useState(0);
  useLayoutEffect(() => {
    const element = scroller.current;
    if (element) setGutter(element.offsetWidth - element.clientWidth);
  }, [scrolls]);
  const onScroll = (event: UIEvent<HTMLDivElement>): void => {
    setFirst(Math.min(last, Math.max(0, Math.floor((event.currentTarget.scrollTop / travel) * last))));
  };
  const scrollTo = useCallback((offset: number): void => {
    const next = Math.min(last, Math.max(0, offset));
    const element = scroller.current;
    if (element && last > 0) element.scrollTop = Math.ceil((next / last) * travel);
    setFirst(next);
  }, [last, travel]);
  return { first: Math.min(first, last), shown, scrolls, travel, gutter, scroller, onScroll, scrollTo };
}

interface ScrollFrameProps {
  readonly id: string;
  readonly width: number;
  readonly height: number;
  readonly window: ReturnType<typeof useScrollWindow>;
  readonly clip?: boolean;
  readonly children?: ReactNode;
  readonly horizontal?: boolean;
}

export function ScrollFrame({ id, width, height, window, clip, children, horizontal = false }: ScrollFrameProps): ReactElement {
  return (
    <div
      ref={window.scroller}
      data-rfm-scroll={id}
      style={{ position: 'relative', width, height, overflowX: horizontal ? 'auto' : 'hidden', overflowY: 'auto' }}
      onScroll={window.scrolls ? window.onScroll : undefined}
    >
      <div style={{ height: height + window.travel }}>
        <div style={{ position: 'sticky', top: 0, height: clip ? height : undefined, overflow: clip ? 'hidden' : undefined }}>
          {children}
        </div>
      </div>
    </div>
  );
}
