import { useEffect, useRef, useSyncExternalStore, type CSSProperties, type ReactElement, type ReactNode } from 'react';
import { fontStack, PT_TO_PX } from './fonts.js';
import { useZoneId, useZoneSize } from './layout.js';
import { registerComponent, type ProbeButtonContent } from './probe.js';
import type { RunStyle } from './text.js';

// Routing between dashboards: the page's hash names the dashboard shown (`#<dashboard id>`), so a
// dashboard can be linked to, bookmarked and opened directly, and the browser's back button works.

function subscribe(onChange: () => void): () => void {
  window.addEventListener('hashchange', onChange);
  return () => window.removeEventListener('hashchange', onChange);
}

const currentHash = (): string => decodeURIComponent(window.location.hash.slice(1));

/** The link to a dashboard: `#<id>`. */
export function dashboardHref(id: string): string {
  return `#${encodeURIComponent(id)}`;
}

/** The dashboard the page's hash names, among `ids`; the first of `ids` when the hash names none of them. */
export function useDashboardRoute(ids: readonly string[]): string {
  const hash = useSyncExternalStore(subscribe, currentHash, () => '');
  return ids.includes(hash) ? hash : (ids[0] ?? '');
}


/** What a button shows: a caption, or an image scaled to fit and centred, and the tooltip on hover. */
export interface ButtonFace {
  readonly caption?: string | undefined;
  /** Caption style; unset properties are the library's: 10pt, `#333333`, Tableau's text face. */
  readonly style?: RunStyle | undefined;
  /** Image URL. */
  readonly image?: string | undefined;
  readonly tooltip?: string | undefined;
}

function faceStyle(style: RunStyle | undefined): CSSProperties {
  const s: CSSProperties = {
    fontFamily: fontStack(style?.fontFamily),
    fontSize: (style?.fontSize ?? 10) * PT_TO_PX,
    color: style?.color ?? '#333333',
  };
  if (style?.bold === true) s.fontWeight = 'bold';
  if (style?.italic === true) s.fontStyle = 'italic';
  if (style?.underline === true) s.textDecoration = 'underline';
  return s;
}

function Face({ face, glyph }: { face: ButtonFace; glyph: string }): ReactNode {
  if (face.image !== undefined) {
    return (
      <img
        src={face.image}
        alt={face.caption ?? ''}
        style={{
          display: 'block',
          width: '100%',
          height: '100%',
          objectFit: 'contain',
        }}
      />
    );
  }
  return <span style={faceStyle(face.style)}>{face.caption ?? glyph}</span>;
}

/** The box of a button: fills its zone, content centred; the zone draws the background and border. */
function boxStyle(width: number | undefined, height: number | undefined): CSSProperties {
  const s: CSSProperties = {
    display: 'flex',
    alignItems: 'center',
    justifyContent: 'center',
    boxSizing: 'border-box',
    overflow: 'hidden',
    padding: 0,
    border: 'none',
    background: 'none',
    cursor: 'pointer',
    textDecoration: 'none',
    font: 'inherit',
  };
  if (width !== undefined) s.width = width;
  if (height !== undefined) s.height = height;
  return s;
}

/** Registers a button with the probe; `content` is read at snapshot time, from the element it is given. */
function useButtonProbe<E extends Element>(id: string, ref: { readonly current: E | null }, content: (element: E | null) => ProbeButtonContent): void {
  const zone = useZoneId();
  const read = useRef(content);
  read.current = content;
  useEffect(
    () =>
      registerComponent(
        'button',
        id,
        zone,
        () => ref.current,
        () => read.current(ref.current),
      ),
    [id, zone, ref],
  );
}

/** The dashboard a link goes to, read from its `href`. */
function linkTarget(element: HTMLAnchorElement | null): string | null {
  const href = element?.getAttribute('href');
  return href?.startsWith('#') === true ? decodeURIComponent(href.slice(1)) : null;
}

/** The glyph drawn for a navigation button that has neither caption nor image: Tableau's built-in icon is not reproduced. */
export const NAVIGATION_GLYPH = '→';

export interface NavigationButtonProps extends ButtonFace {
  /** Stable id; the probe reports the button under it. */
  id: string;
  /** The dashboard it goes to (its `Dashboard` id). */
  to: string;
  className?: string | undefined;
}

/** A button that goes to another dashboard (Tableau's navigation button): a link to `#<to>`, filling its zone. */
export function NavigationButton({ id, to, caption, style, image, tooltip, className }: NavigationButtonProps): ReactElement {
  const size = useZoneSize();
  const ref = useRef<HTMLAnchorElement>(null);
  useButtonProbe(id, ref, (element) => ({
    action: 'navigate',
    target: linkTarget(element),
    shown: null,
    caption: caption ?? null,
    image: image ?? null,
    tooltip: tooltip ?? null,
  }));
  return (
    <a ref={ref} href={dashboardHref(to)} title={tooltip} className={className} style={boxStyle(size?.width, size?.height)} data-rfm-button={id}>
      <Face face={{ caption, style, image }} glyph={NAVIGATION_GLYPH} />
    </a>
  );
}

/** The glyphs drawn for a show/hide face that has neither caption nor image: Tableau's built-in icons are not reproduced. */
export const SHOW_HIDE_GLYPHS = { shown: '×', hidden: '☰' } as const;

export interface ShowHideButtonProps {
  /** Stable id; the probe reports the button under it. */
  id: string;
  /** Whether the zones it toggles are shown. */
  shown: boolean;
  /** Called with the new state when the button is pressed. */
  onToggle: (shown: boolean) => void;
  /** The face while the zones are shown; default the glyph `×`. */
  whenShown?: ButtonFace | undefined;
  /** The face while the zones are hidden; default the glyph `☰`. */
  whenHidden?: ButtonFace | undefined;
  className?: string | undefined;
}

/** A button that shows and hides zones of its dashboard (Tableau's show/hide button). The dashboard holds the state. */
export function ShowHideButton({ id, shown, onToggle, whenShown = {}, whenHidden = {}, className }: ShowHideButtonProps): ReactElement {
  const size = useZoneSize();
  const ref = useRef<HTMLButtonElement>(null);
  const face = shown ? whenShown : whenHidden;
  useButtonProbe(id, ref, () => ({
    action: 'toggle',
    target: null,
    shown,
    caption: face.caption ?? null,
    image: face.image ?? null,
    tooltip: face.tooltip ?? null,
  }));
  return (
    <button ref={ref} type="button" title={face.tooltip} aria-pressed={shown} onClick={() => onToggle(!shown)} className={className} style={boxStyle(size?.width, size?.height)} data-rfm-button={id}>
      <Face face={face} glyph={shown ? SHOW_HIDE_GLYPHS.shown : SHOW_HIDE_GLYPHS.hidden} />
    </button>
  );
}
