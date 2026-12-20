import { createContext, useContext, useMemo, type CSSProperties, type ReactElement, type ReactNode } from 'react';

/** `[left, top, width, height]` in pixels, relative to the dashboard. */
export type ZoneRect = readonly [number, number, number, number];

export interface DashboardProps {
  /** Stable id; the dashboard element carries it as `data-rfm-dashboard`. */
  id: string;
  width: number;
  height: number;
  background?: string | undefined;
  className?: string | undefined;
  children?: ReactNode;
}

/**
 * A fixed-size dashboard canvas: zones are placed at absolute pixel positions, as in a Tableau
 * dashboard with a fixed size. Provisional; scaling and automatic sizing come later.
 */
export function Dashboard({ id, width, height, background, className, children }: DashboardProps): ReactElement {
  const style: CSSProperties = { position: 'relative', width, height, overflow: 'hidden' };
  if (background !== undefined) style.background = background;
  return (
    <div data-rfm-dashboard={id} className={className} style={style}>
      {children}
    </div>
  );
}

const ZoneSizeContext = createContext<{ width: number; height: number } | null>(null);
const ZoneIdContext = createContext<string | null>(null);

export interface ZoneProps {
  /** Stable id; the zone element carries it as `data-rfm-zone`. */
  id: string;
  rect: ZoneRect;
  /**
   * Outer margin in pixels, inside the rect: one value, or `[top, right, bottom, left]`. Default 0. The rect stays
   * the zone's outer rectangle (as Tableau reports it); background, border and padding are drawn inside the margin.
   */
  margin?: Edges | undefined;
  /** CSS background of the zone. Default none. */
  background?: string | undefined;
  /** Border, drawn inside the zone's rect (and margin). Default none. */
  border?: { readonly width: number; readonly color: string; readonly style?: 'solid' | 'dashed' | 'dotted' | undefined } | undefined;
  /** Inner padding in pixels: one value, or `[top, right, bottom, left]`. Default 0. */
  padding?: Edges | undefined;
  className?: string | undefined;
  children?: ReactNode;
}

/** Pixels on each side: one value, or `[top, right, bottom, left]`. */
export type Edges = number | readonly [number, number, number, number];

function edges(value: Edges | undefined): readonly [number, number, number, number] {
  return typeof value === 'number' ? [value, value, value, value] : (value ?? [0, 0, 0, 0]);
}

/**
 * One absolutely positioned zone of a {@link Dashboard}. Its content reads its inner size (the rect
 * minus margin, border and padding) with {@link useZoneSize} and the zone id with {@link useZoneId}.
 */
export function Zone({ id, rect, margin, background, border, padding, className, children }: ZoneProps): ReactElement {
  const [left, top, width, height] = rect;
  const [mt, mr, mb, ml] = edges(margin);
  const [pt, pr, pb, pl] = edges(padding);
  const bw = border?.width ?? 0;
  const box: CSSProperties = {};
  if (border || padding !== undefined) box.boxSizing = 'border-box';
  if (background !== undefined) box.background = background;
  if (border) box.border = `${border.width}px ${border.style ?? 'solid'} ${border.color}`;
  if (padding !== undefined) box.padding = `${pt}px ${pr}px ${pb}px ${pl}px`;
  const inner = useMemo(
    () => ({
      width: Math.max(0, width - ml - mr - pl - pr - 2 * bw),
      height: Math.max(0, height - mt - mb - pt - pb - 2 * bw),
    }),
    [width, height, mt, mr, mb, ml, pt, pr, pb, pl, bw],
  );
  const content = (
    <ZoneIdContext.Provider value={id}>
      <ZoneSizeContext.Provider value={inner}>{children}</ZoneSizeContext.Provider>
    </ZoneIdContext.Provider>
  );
  const outer: CSSProperties = { position: 'absolute', left, top, width, height };
  if (margin === undefined) {
    return (
      <div data-rfm-zone={id} className={className} style={{ ...outer, ...box }}>
        {content}
      </div>
    );
  }
  return (
    <div data-rfm-zone={id} className={className} style={outer}>
      <div data-rfm-zone-box style={{ position: 'absolute', top: mt, right: mr, bottom: mb, left: ml, ...box }}>{content}</div>
    </div>
  );
}

/** The inner size of the enclosing {@link Zone}, or `null` outside one. */
export function useZoneSize(): { width: number; height: number } | null {
  return useContext(ZoneSizeContext);
}

/** The id of the enclosing {@link Zone}, or `null` outside one. */
export function useZoneId(): string | null {
  return useContext(ZoneIdContext);
}
