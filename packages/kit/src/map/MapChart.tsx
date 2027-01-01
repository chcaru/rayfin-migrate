import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactElement } from 'react';
import type { ScenegraphEvent, View } from 'vega';
import { flushSync } from 'react-dom';
import { createRoot } from 'react-dom/client';
import { belowTitle, ChartFailure, UNSEEN } from '../ChartFailure.js';
import type { Field, FieldUse } from '../fields.js';
import { DEFAULT_CHART_SIZE, matchRows, type SelectedMark, type Selection, type SelectionTuple } from '../grammar/Chart.js';
import { SELECTED_SIGNAL } from '../grammar/compile.js';
import { memberKey, type Member } from '../grammar/scales.js';
import { isTemplate, renderLines, type Template } from '../grammar/template.js';
import { DRAWN_MARKS_CAP, emptyReason, TooltipBox, type DrawnMark, type DrawnTooltipsEmpty, type TooltipState } from '../grammar/tooltip.js';
import { useZoneId, useZoneSize } from '../layout.js';
import { errorMessage, registerChart, type JudgedByLabel, type ProbeGrammar } from '../probe.js';
import { CollectingLogger, createChartView, type Row } from '../render.js';
import { surfaceOrigin } from '../surface.js';
import { resolveRuns, TEXT_DEFAULTS, textContent, TitleView, type Paragraph, type StyledLine } from '../text.js';
import { markStage } from '../timing.js';
import { compileMapForView, MAP_LAYER, MAP_ROW, mapLayers, mapMarkFields, mapMarkValues, mapSelectionFields, type FillOmission, type MapDescription, type MapLayer } from './compile.js';
import { extentAttribute, mapFrame, viewProjection, type FramePadding } from './frame.js';
import type { AreaLoader } from './regions.js';

export interface MapChartProps extends MapDescription {
  /** Stable, unique chart id; the probe reports the chart under it. */
  id: string;
  /** The query's rows, in the order the query returns them. */
  data: readonly Row[];
  /** Drawn above the map, as a {@link Chart}'s title. */
  title?: string | readonly Paragraph[] | undefined;
  /** Size in pixels. Default: the enclosing zone's inner size, else {@link DEFAULT_CHART_SIZE}. */
  width?: number | undefined;
  height?: number | undefined;
  className?: string | undefined;
  /** Fields a selected mark reports. Default: the member, the fields on Detail and a discrete color field. */
  selectBy?: readonly Field[] | undefined;
  /**
   * Called when the user selects marks (click; Shift/Ctrl/Cmd-click to add or remove) or clears the
   * selection (a click off the marks, or Escape), as a {@link Chart}'s: with the selected marks, each
   * with its layer and its query row. A string returned refuses the selection: the map keeps its
   * selection and states the refusal (`data-rfm-refusal`).
   */
  onSelect?: ((selection: Selection, marks: readonly SelectedMark[]) => unknown) | undefined;
  /** Marks to highlight, as a {@link Chart} takes them: given, controlled; omitted, the map highlights its own selection. */
  selected?: Selection | undefined;
  /**
   * Loads the outlines a `filled` map's area ids need ({@link areaLoader}), added to `areas` before
   * the map is drawn: live, the query's members decide which region files the app fetches.
   */
  loadAreas?: AreaLoader | undefined;
  /**
   * The credit lines the data placing the marks requires, drawn small in the map's corner
   * (`data-rfm-map-credit`): `GEONAMES_CREDIT` for a map that may place a city by the GeoNames
   * data. Omitted: none.
   */
  credit?: string | readonly string[] | undefined;
  /**
   * Frame the map's pane with a 1 px grey line, as Tableau frames a map drawn on the author's own
   * coordinates (an axis pane). Default: no frame, as on a map of Tableau's generated coordinates.
   */
  framed?: boolean | undefined;
}

/** The frame Tableau draws round an axis pane. */
const FRAME_COLOR = '#d7d7d7';

const OFFSET = 12;
/** The height of a credit line, in pixels. */
const CREDIT_LINE = 10;

/** What a template says, as a key that changes when its text or fields do. */
function templateKey(t: Template): unknown[] {
  return t.parts.map((p) => (typeof p === 'string' ? p : 'field' in p ? [p.field.name, p.format?.id ?? p.field.format?.id] : p.text));
}

/** What a map layer draws, as a key that changes when its fields, text or outlines do. */
function layerKey(l: MapLayer): Record<string, unknown> {
  return {
    kind: l.kind,
    location: l.location?.name,
    area: l.area?.name,
    geometry: l.geometry?.name,
    color: typeof l.color === 'string' ? l.color : l.color && JSON.stringify(l.color, (k, v: unknown) => (k === 'format' ? undefined : v)),
    size: typeof l.size === 'number' ? l.size : l.size?.field.name,
    tooltip: l.tooltip?.map((u) => [u.field.name, u.field.format?.id]),
    tooltipText: l.tooltipText && templateKey(l.tooltipText),
    detail: l.detail?.map((u) => u.field.name),
    label: l.label === undefined ? undefined : isTemplate(l.label) ? templateKey(l.label) : (Array.isArray(l.label) ? l.label : [l.label]).map((u: FieldUse) => u.field.name),
    labelText: l.labelText && templateKey(l.labelText),
    labelStyle: l.labelStyle,
    opacity: l.opacity,
    outline: l.outline,
    halo: l.halo,
    shape: l.shape,
    path: l.path && [l.path.field.name, l.path.kind],
    lineWidth: l.lineWidth,
    markers: l.markers,
    markSize: l.markSize,
    areas: l.areas?.length,
    grain: l.grain,
  };
}

function sameTuple(a: SelectionTuple, b: SelectionTuple): boolean {
  const ka = Object.keys(a);
  return ka.length === Object.keys(b).length && ka.every((k) => memberKey(a[k]) === memberKey(b[k]));
}

/** The map layer that draws `datum` (0 on a map of one layer). */
function layerOf(datum: Row | undefined): number {
  const layer = datum?.[MAP_LAYER];
  return typeof layer === 'number' ? layer : 0;
}

/** The tooltip of the drawn row `item` (a Vega scenegraph item), from the query's row and its layer's template; `null` when it has none. */
function rowLines(templates: readonly (Template | null)[], data: readonly Row[], item: unknown): StyledLine[] | null {
  const datum = (item as { datum?: Row } | null)?.datum;
  const index = datum?.[MAP_ROW];
  const row = typeof index === 'number' ? data[index] : undefined;
  const template = templates[layerOf(datum)] ?? null;
  if (!template || !row) return null;
  const lines = renderLines(template, row);
  return lines.some((l) => l.runs.some((r) => r.text !== '')) ? lines : null;
}

/** A Vega scenegraph node, as far as the drawn marks are read from it. */
interface SgItem {
  datum?: Row;
  bounds?: { x1: number; y1: number; x2: number; y2: number };
  x?: number;
  y?: number;
  size?: number;
  items?: SgMark[];
}
interface SgMark {
  name?: string;
  marktype?: string;
  role?: string;
  items?: SgItem[];
}

/**
 * A drawn mark of a map: a {@link DrawnMark} and, for a point, its symbol's radius in px without
 * its stroke (`r`) and the coordinates the app placed it at (`lat`, `lon`, degrees). A blank
 * custom shape's mark (`shape: 'none'`) is its transparent hit area: it paints no pixel.
 */
type MapDrawnMark = DrawnMark & { r?: number; lat?: number; lon?: number; shape?: 'none' };

/** The fields that place a map's points: latitude and longitude. */
interface Coordinates {
  readonly lat: string | undefined;
  readonly lon: string | undefined;
}

/**
 * States the drawn frame on the map's root, before the probe reads it: the projection
 * (`data-rfm-map-projection`), the extent in degrees of the whole surface the map draws on, plot
 * and padding (`data-rfm-map-extent`, `west,south,east,north`; the evidence's plot rectangle is
 * that surface) and the ground metres per px at its centre (`data-rfm-metres-per-pixel`).
 * Attributes it cannot state are removed.
 */
function stateFrame(root: HTMLElement | null, view: View, spec: unknown): void {
  if (!root) return;
  const projection = viewProjection(view, spec);
  const pad = view.padding() as number | FramePadding;
  const padding = typeof pad === 'number' ? { top: pad, left: pad, right: pad, bottom: pad } : pad;
  const frame = projection ? mapFrame(projection, view.width(), view.height(), padding) : null;
  const set = (name: string, value: string | null): void => {
    if (value === null) root.removeAttribute(name);
    else root.setAttribute(name, value);
  };
  set('data-rfm-map-projection', projection ? 'mercator' : null);
  set('data-rfm-map-extent', frame ? extentAttribute(frame.extent) : null);
  set('data-rfm-metres-per-pixel', frame ? String(Math.round(frame.metresPerPixel * 1000) / 1000) : null);
}

/** A map layer's own marks (`rfm_layer_<i>_<n>_marks`), not its labels (`…_label_marks`). */
const LAYER_MARKS = /^rfm_layer_\d+_\d+_marks$/;

/**
 * The distinct tooltips of the drawn marks, as boxes in `into` (the probe's tooltip evidence), why
 * there are none when there are none, and each drawn mark ({@link DrawnMark}) with its layer, the
 * values of its own layer's fields ({@link mapMarkFields}), its tooltip and its centre.
 */
function drawAllMapTooltips(
  view: View,
  templates: readonly (Template | null)[],
  fields: readonly (readonly string[])[],
  data: readonly Row[],
  coordinates: Coordinates,
  shapes: readonly ('none' | undefined)[],
  into: HTMLElement,
): { rows: number; marks: MapDrawnMark[]; marksComplete: boolean; empty?: DrawnTooltipsEmpty; dispose: () => void } {
  const distinct = new Map<string, { index: number; lines: StyledLine[] }>();
  const tooltipOf = (datum: Row): number | null => {
    const lines = rowLines(templates, data, { datum });
    if (!lines) return null;
    const key = JSON.stringify(lines);
    const known = distinct.get(key) ?? { index: distinct.size, lines };
    distinct.set(key, known);
    return known.index;
  };
  let rows = 0;
  const drawn = view.data('rfm_map_rows') as Row[];
  for (const datum of drawn) if (tooltipOf(datum) !== null) rows += 1;

  const marks: MapDrawnMark[] = [];
  const listed = new Set<string>();
  let marksComplete = true;
  const visit = (mark: SgMark, dx: number, dy: number): void => {
    const own = mark.role === 'mark' && mark.marktype !== 'group' && LAYER_MARKS.test(mark.name ?? '');
    for (const item of mark.items ?? []) {
      const index = item.datum?.[MAP_ROW];
      const row = typeof index === 'number' ? data[index] : undefined;
      const b = item.bounds;
      if (own && item.datum && row && b && typeof index === 'number') {
        const layer = layerOf(item.datum);
        const key = `${layer}:${index}`;
        if (!listed.has(key)) {
          listed.add(key);
          if (marks.length < DRAWN_MARKS_CAP) {
            const lat = coordinates.lat === undefined ? undefined : row[coordinates.lat];
            const lon = coordinates.lon === undefined ? undefined : row[coordinates.lon];
            const point = mark.marktype === 'symbol';
            marks.push({
              layer,
              values: mapMarkValues(row, fields[layer] ?? []),
              tooltip: tooltipOf(item.datum),
              x: dx + (b.x1 + b.x2) / 2,
              y: dy + (b.y1 + b.y2) / 2,
              // A circle's size is the area of its bounding square (Vega's `symbol`), its stroke apart.
              ...(point && typeof item.size === 'number' && item.size >= 0 ? { r: Math.sqrt(item.size) / 2 } : {}),
              ...(point && typeof lat === 'number' && typeof lon === 'number' ? { lat, lon } : {}),
              ...(shapes[layer] === 'none' ? { shape: 'none' as const } : {}),
            });
          } else marksComplete = false;
        }
      }
      if (mark.marktype === 'group') for (const child of item.items ?? []) visit(child, dx + (item.x ?? 0), dy + (item.y ?? 0));
    }
  };
  const [ox, oy] = surfaceOrigin(view);
  visit((view.scenegraph() as unknown as { root: SgMark }).root, ox, oy);

  const root = createRoot(into);
  flushSync(() =>
    root.render(
      <>
        {[...distinct.values()].map(({ lines }, i) => (
          <TooltipBox key={i} id={`rfm-evidence-tooltip-${i}`} tooltip={{ lines, x: 0, y: 0 }} />
        ))}
      </>,
    ),
  );
  const empty = emptyReason(rows, drawn.length, templates.some((t) => t !== null));
  return { rows, marks, marksComplete, ...(empty ? { empty } : {}), dispose: () => root.unmount() };
}

/**
 * A geographic map: rows placed by their coordinates (`symbol`, or `text` for their label alone),
 * joined in path order (`path`), filled by their area (`filled`), or stroked along the line their spatial value holds (`line`), over outlines bundled with the app, in Web Mercator fitted to the marks. With `basemap`,
 * the land is drawn as Tableau's background map of that style (its sea, land and borders); there are
 * no streets, terrain or place labels. Rows that cannot be placed are counted in the corner as
 * Tableau's "N unknown" indicator does (`data-rfm-unknown`). An expandable note names returned
 * rows with missing fills and explains why. The credits the placing data's licence
 * requires (`credit`) are drawn small in the bottom-right corner (`data-rfm-map-credit`). The land is drawn by a view of its own
 * under the marks, in an element marked `data-rfm-map-background`: the probe reads only the marks'
 * view (plot, mark positions, tooltips), and the land is the map's background, as Tableau's basemap
 * is. The probe reports the map's grammar
 * as a `Chart`'s. Once drawn, the root states its frame: `data-rfm-map-projection` (`mercator`),
 * `data-rfm-map-extent` (the `west,south,east,north` of the whole surface, plot and padding, degrees) and
 * `data-rfm-metres-per-pixel` (ground metres per px at the plot's centre); each drawn point reports
 * its radius and coordinates to the evidence. A compile or render error is reported to the probe and stated in the
 * map's place ({@link ChartFailure}), with `data-rfm-error` on the root, until the next good draw; it is never thrown.
 */
export function MapChart(props: MapChartProps): ReactElement {
  const { id, data, className, onSelect, selected } = props;
  const credits = props.credit === undefined ? [] : typeof props.credit === 'string' ? [props.credit] : [...props.credit];
  const zone = useZoneId();
  const zoneSize = useZoneSize();
  const width = props.width ?? zoneSize?.width ?? DEFAULT_CHART_SIZE.width;
  const height = props.height ?? zoneSize?.height ?? DEFAULT_CHART_SIZE.height;
  const ref = useRef<HTMLDivElement>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const landRef = useRef<HTMLDivElement>(null);
  const tooltipId = useId();
  const [tooltip, setTooltip] = useState<TooltipState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [unknown, setUnknown] = useState(0);
  const [disclosure, setDisclosure] = useState<{ data: readonly Row[]; omissions: readonly FillOmission[] } | null>(null);
  const [disclosureOpen, setDisclosureOpen] = useState(false);
  const [streetScale, setStreetScale] = useState(false);
  const omitted = disclosure?.data === data ? disclosure.omissions : undefined;
  const layered = props.layers !== undefined;
  const omissionList = useMemo(() => {
    if (!disclosureOpen || !omitted) return null;
    const repeated = new Map<string, number>();
    const placeKey = ({ layer, place }: FillOmission): string => `${layer}:${place}`;
    for (const item of omitted) {
      const key = placeKey(item);
      repeated.set(key, (repeated.get(key) ?? 0) + 1);
    }
    return {
      numbered: [...repeated.values()].some((count) => count > 1),
      items: omitted.map((item) => {
        const layer = layered ? ` (layer ${item.layer + 1})` : '';
        const row = (repeated.get(placeKey(item)) ?? 0) > 1 ? ` (row ${item.row + 1})` : '';
        return <li key={`${item.layer}:${item.row}`}>{item.place}{layer}{row}: {item.reason}</li>;
      }),
    };
  }, [disclosureOpen, omitted, layered]);

  const title = typeof props.title === 'string' ? [{ runs: [{ text: props.title }] }] : props.title;
  const titleKey = JSON.stringify(title ?? null);
  const titleRuns = useMemo(() => (title ? resolveRuns(title, {}, TEXT_DEFAULTS.worksheetTitle) : null), [titleKey]);
  const titleContent = useRef<ReturnType<typeof textContent> | null>(null);
  titleContent.current = titleRuns ? textContent(titleRuns) : null;
  const titleRef = useRef<HTMLDivElement>(null);
  const [titleHeight, setTitleHeight] = useState<number | null>(() => (title ? null : 0));
  useLayoutEffect(() => {
    const el = titleRef.current;
    if (!el) {
      setTitleHeight(0);
      return undefined;
    }
    const read = (): void => setTitleHeight(Math.ceil(el.getBoundingClientRect().height));
    read();
    if (typeof ResizeObserver === 'undefined') return undefined;
    const observer = new ResizeObserver(read);
    observer.observe(el);
    return () => observer.disconnect();
  }, [titleKey]);
  const plotHeight = titleHeight === null ? null : Math.max(0, height - titleHeight);

  const descRef = useRef<MapDescription>(props);
  descRef.current = props;
  const loadRef = useRef(props.loadAreas);
  loadRef.current = props.loadAreas;
  const descKey = JSON.stringify({
    ...layerKey({ ...props, grain: undefined }),
    latitude: props.latitude?.name,
    longitude: props.longitude?.name,
    extent: props.extent,
    streets: props.streets,
    labelPosition: props.labelPosition,
    labelInk: props.labelInk,
    dualAxis: props.dualAxis,
    basemap: props.basemap,
    areas: props.areas?.length,
    grain: props.grain?.name,
    layers: props.layers?.map((l) => layerKey(l)),
  });
  // A click selects by the fields of the clicked mark's layer.
  const selectFields = mapLayers(props).map((l) => mapSelectionFields({ ...l, selectBy: props.selectBy }));
  const selectRef = useRef(selectFields);
  selectRef.current = selectFields;

  const [internal, setInternal] = useState<Selection>([]);
  const [refusal, setRefusal] = useState<string | null>(null);
  const current = selected ?? internal;
  const currentRef = useRef(current);
  currentRef.current = current;
  // The marks of the last selection committed, by tuple.
  const marksRef = useRef<readonly { readonly tuple: SelectionTuple; readonly mark: SelectedMark }[]>([]);
  const marksOf = (selection: Selection): SelectedMark[] =>
    selection.map((t) => marksRef.current.find((m) => sameTuple(m.tuple, t))?.mark ?? { layer: null, values: t });
  const commit = useCallback(
    (next: Selection, marks: readonly SelectedMark[]) => {
      const answer = onSelect?.(next, marks);
      if (typeof answer === 'string') {
        setRefusal(answer);
        return;
      }
      setRefusal(null);
      marksRef.current = next.map((tuple, i) => ({ tuple, mark: marks[i] ?? { layer: null, values: tuple } }));
      if (selected === undefined) setInternal(next);
    },
    [selected, onSelect],
  );
  const commitRef = useRef(commit);
  commitRef.current = commit;
  const viewRef = useRef<View | null>(null);
  const [rendered, setRendered] = useState(0);

  /** A click on a mark selects its row's tuple (Shift/Ctrl/Cmd adds or removes it); a click elsewhere clears. */
  const onMarkClick = (event: ScenegraphEvent, item: unknown): void => {
    const mouse = event as MouseEvent;
    const additive = mouse.shiftKey || mouse.ctrlKey || mouse.metaKey;
    const datum = (item as { datum?: Row } | null)?.datum;
    const index = datum?.[MAP_ROW];
    const row = typeof index === 'number' ? data[index] : undefined;
    if (!row) {
      if (!additive) commitRef.current([], []);
      return;
    }
    const layer = layerOf(datum);
    const tuple: Record<string, Member> = {};
    for (const f of selectRef.current[layer] ?? []) tuple[f] = (row[f] ?? null) as Member;
    // The actions read a mark's fields through its layer's pane: every value of its query row.
    const values: Record<string, Member> = {};
    for (const [k, v] of Object.entries(row)) values[k] = (v ?? null) as Member;
    const mark: SelectedMark = { layer, values };
    const prev = currentRef.current;
    if (!additive) {
      if (prev.length === 1 && prev[0] && sameTuple(prev[0], tuple)) commitRef.current([], []);
      else commitRef.current([tuple], [mark]);
      return;
    }
    const without = prev.filter((t) => !sameTuple(t, tuple));
    if (without.length < prev.length) commitRef.current(without, marksOf(without));
    else commitRef.current([...prev, tuple], [...marksOf(prev), mark]);
  };
  const clickRef = useRef(onMarkClick);
  clickRef.current = onMarkClick;

  useEffect(() => {
    const el = ref.current;
    if (!el || plotHeight === null) return undefined;
    let view: View | null = null;
    let land: View | null = null;
    let structure: ProbeGrammar | null = null;
    let templates: readonly (Template | null)[] = [];
    let markFields: readonly (readonly string[])[] = [];
    let coordinates: Coordinates = { lat: undefined, lon: undefined };
    let shapes: readonly ('none' | undefined)[] = [];
    let judgedByLabel: JudgedByLabel | null = null;
    const registration = registerChart(id, () => ref.current, {
      zone,
      title: () => titleContent.current,
      grammar: () => structure,
      judgedByLabel: () => judgedByLabel,
      tooltips: (into) => (view ? drawAllMapTooltips(view, templates, markFields, data, coordinates, shapes, into) : { rows: 0, dispose: () => {}, empty: 'notDrawn' }),
    });
    const log = new CollectingLogger();
    let disposed = false;
    const run = async (): Promise<void> => {
      let desc = descRef.current;
      const load = loadRef.current;
      // The outlines every filled layer's area ids need, loaded once and added to each filled layer.
      const filled = mapLayers(desc).filter((l) => l.kind === 'filled' && l.area !== undefined);
      if (load && filled.length > 0) {
        const ids = [...new Set(filled.flatMap((l) => data.map((r) => r[l.area?.name ?? ''])).filter((v): v is string => typeof v === 'string' && v !== ''))];
        if (ids.length > 0) {
          const more = await load(ids);
          if (disposed) return;
          desc = desc.layers
            ? { ...desc, layers: desc.layers.map((l) => (l.kind === 'filled' ? { ...l, areas: [...(l.areas ?? []), ...more] } : l)) }
            : { ...desc, areas: [...(desc.areas ?? []), ...more] };
        }
      }
      const omissions: FillOmission[] = [];
      const compiled = compileMapForView(desc, data, width, plotHeight, omissions);
      structure = compiled.structure;
      judgedByLabel = compiled.judgedByLabel;
      templates = compiled.tooltips;
      markFields = mapLayers(desc).map(mapMarkFields);
      coordinates = { lat: desc.latitude?.name, lon: desc.longitude?.name };
      shapes = mapLayers(desc).map((l) => (l.kind === 'symbol' || l.kind === undefined ? l.shape : undefined));
      setUnknown(compiled.unplaced);
      setStreetScale(compiled.streetScale);
      const landEl = landRef.current;
      if (compiled.land && landEl) {
        const drawn = await createChartView({ spec: compiled.land.spec as never, data: compiled.land.data }, { container: landEl, logger: log });
        if (disposed) {
          drawn.view.finalize();
          return;
        }
        land = drawn.view;
      }
      const chart = await createChartView({ spec: compiled.spec as never, data: compiled.data }, { container: el, logger: log });
      if (disposed) {
        chart.view.finalize();
        return;
      }
      view = chart.view;
      viewRef.current = view;
      view.addEventListener('click', (event: ScenegraphEvent, item: unknown) => clickRef.current(event, item));
      view.tooltip((_handler: unknown, event: MouseEvent, item: unknown, value: unknown) => {
        const lines = value === null || value === undefined ? null : rowLines(templates, data, item);
        setTooltip(lines ? { lines, x: event.clientX + OFFSET, y: event.clientY + OFFSET } : null);
      });
      // Setting a tooltip handler gives the view a new, empty renderer: draw again.
      await view.runAsync();
      if (disposed) return;
      stateFrame(rootRef.current, view, chart.compiled.vega);
      setError(log.errors[0] ?? null);
      setDisclosure(omissions.length ? { data, omissions } : null);
      setRendered((n) => n + 1);
      registration.rendered(chart.view, chart.compiled.scaleNames, log);
      markStage('chart', id, 'drawn');
    };
    run().catch((e: unknown) => {
      if (disposed) return;
      registration.failed(e, log);
      markStage('chart', id, 'drawn');
      setDisclosure(null);
      setError(errorMessage(e));
    });
    return () => {
      disposed = true;
      view?.finalize();
      viewRef.current = null;
      land?.finalize();
      setTooltip(null);
      registration.dispose();
      el.replaceChildren();
      landRef.current?.replaceChildren();
    };
  }, [id, zone, data, width, plotHeight, descKey, props.areas, props.background, props.borders]);

  // Highlight: the rows the selection matches keep their opacity, the others are dimmed.
  const highlightKey = JSON.stringify(current.map((t) => Object.entries(t).map(([k, v]) => [k, memberKey(v)])));
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.signal(SELECTED_SIGNAL, matchRows(data, current));
    void view.runAsync();
    // `current` is compared by highlightKey.
  }, [rendered, data, highlightKey]);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (e.key !== 'Escape') return;
    commit([], []);
    setTooltip(null);
  };

  return (
    <div
      ref={rootRef}
      className={className}
      data-rfm-chart={id}
      data-rfm-map={props.kind}
      style={{ position: 'relative', width, height }}
      tabIndex={0}
      onKeyDown={onKeyDown}
      role="group"
      aria-roledescription="map"
      aria-label={titleContent.current?.text.replace(/\s+/g, ' ').trim() || id}
      {...(error === null ? {} : { 'data-rfm-error': error })}
    >
      {title && titleRuns ? <TitleView paragraphs={title} resolved={titleRuns} innerRef={titleRef} /> : null}
      {/* The marks come first, so the chart's surface (`svg.marks`) is theirs; the land lies under them. */}
      <div ref={ref} style={{ position: 'relative', zIndex: 1, ...(error === null ? {} : UNSEEN) }} />
      <div
        ref={landRef}
        data-rfm-map-background=""
        aria-hidden="true"
        style={{ position: 'absolute', left: 0, top: titleHeight ?? 0, zIndex: 0, pointerEvents: 'none', ...(error === null ? {} : UNSEEN) }}
      />
      {error === null ? null : <ChartFailure message={error} style={belowTitle(titleHeight ?? 0)} />}
      {props.framed === true && plotHeight !== null && error === null ? (
        // An SVG stroke, not a CSS border: the marks render clears borders, and Tableau draws
        // this frame on the canvases its colours are counted on.
        <svg
          data-rfm-map-frame=""
          aria-hidden="true"
          width={width}
          height={plotHeight}
          style={{ position: 'absolute', left: 0, top: titleHeight ?? 0, zIndex: 2, pointerEvents: 'none' }}
        >
          <rect
            x={0.5}
            y={0.5}
            width={Math.max(0, width - 1)}
            height={Math.max(0, plotHeight - 1)}
            fill="none"
            stroke={FRAME_COLOR}
            strokeWidth={1}
            shapeRendering="crispEdges"
          />
        </svg>
      ) : null}
      {credits.length > 0 && error === null ? (
        // The licence's credit, not Tableau's text; the oracle is asked to skip `[data-rfm-map-note]`.
        <div
          data-rfm-map-credit=""
          data-rfm-map-note=""
          style={{
            position: 'absolute',
            right: 4,
            bottom: 2,
            fontSize: 8,
            lineHeight: `${CREDIT_LINE}px`,
            color: '#767676',
            textAlign: 'right',
            pointerEvents: 'none',
          }}
        >
          {credits.map((line) => (
            <div key={line}>{line}</div>
          ))}
        </div>
      ) : null}
      {(unknown > 0 || omitted) && error === null ? (
        <div
          style={{
            position: 'absolute',
            right: 4,
            bottom: 2 + credits.length * CREDIT_LINE,
            zIndex: omitted ? 2 : undefined,
            fontSize: 9,
            color: '#666666',
            pointerEvents: 'none',
            textAlign: 'right',
            maxWidth: 'calc(100% - 8px)',
          }}
        >
          {unknown > 0 ? <div data-rfm-unknown={unknown}>{unknown} unknown</div> : null}
          {omitted ? (
            <details
              data-rfm-map-note=""
              open={disclosureOpen}
              onToggle={(event) => setDisclosureOpen(event.currentTarget.open)}
              style={{ pointerEvents: 'auto', background: 'white', color: '#333', padding: '2px 4px', fontSize: 11 }}
            >
              <summary aria-live="polite">{omitted.length} filled-map {omitted.length === 1 ? 'row' : 'rows'} with missing fills</summary>
              {omissionList ? (
                <>
                  {omissionList.numbered ? <p style={{ margin: 0, textAlign: 'start' }}>Row numbers refer to the current results.</p> : null}
                  <ul style={{ maxHeight: Math.max(24, height / 3), overflow: 'auto', margin: 0, paddingInlineStart: 18, textAlign: 'start', overflowWrap: 'anywhere' }}>
                    {omissionList.items}
                  </ul>
                </>
              ) : null}
            </details>
          ) : null}
        </div>
      ) : null}
      {streetScale && error === null ? (
        // The app's own disclosure, not Tableau's text; the oracle is asked to skip `[data-rfm-map-note]`.
        <div
          data-rfm-map-note=""
          style={{
            position: 'absolute',
            left: 4,
            bottom: 2,
            fontSize: 9,
            color: '#666666',
            pointerEvents: 'none',
          }}
        >
          Streets not shown
        </div>
      ) : null}
      {refusal === null || error !== null ? null : (
        <div role="status" data-rfm-refusal={refusal} style={REFUSAL_NOTE}>
          {refusal}
        </div>
      )}
      {tooltip && error === null ? <TooltipBox id={tooltipId} tooltip={tooltip} /> : null}
    </div>
  );
}

/** A refused selection's statement, over the top of the map, as a {@link Chart} states one. */
const REFUSAL_NOTE = {
  position: 'absolute',
  right: 4,
  top: 4,
  zIndex: 2,
  padding: '1px 4px',
  background: 'rgba(255, 255, 255, 0.85)',
  color: '#a33a00',
  font: '11px Arial, sans-serif',
  pointerEvents: 'none',
} as const;
