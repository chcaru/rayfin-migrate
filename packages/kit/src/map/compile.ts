/**
 * A geographic map as a Vega-Lite spec: outlines bundled with the app, drawn in Web Mercator as
 * Tableau draws its maps, with no basemap tiles (the app stays on its own origin; see
 * `docs/spikes/maps.md`). Two kinds:
 *
 * - `symbol`: a mark at each row's latitude and longitude (from the query: the geocoded
 *   coordinates, or the author's), sized and colored by fields, over the land outlines.
 * - `filled`: each row's area filled, the row joined to an outline by the area id the query
 *   returns or, without one, by the member's name among the outline's match keys.
 *
 * The view fits the marks with a margin, as Tableau fits a map to its data (round symbols alone,
 * widened by the largest symbol's radius); a saved extent fills
 * the whole surface, as Tableau shows a map's fixed axes edge to edge.
 */

import type { Field, FieldUse } from '../fields.js';
import { PT_TO_PX } from '../fonts.js';
import { formatWith, plainText } from '../format.js';
import { compileGrammar, DATASET, DIM_FACTOR, ROW_FIELD, SELECTED_SIGNAL } from '../grammar/compile.js';
import { DEFAULT_SEQUENTIAL, resolveScale, TABLEAU_10, type ColorScale } from '../grammar/scales.js';
import { isTemplate, isTemplateValue, renderTemplate, type Template } from '../grammar/template.js';
import type { LabelStyle } from '../grammar/types.js';
import { KEEPER_MARK, type GrammarBinding, type GrammarShelfField, type JudgedByLabel, type ProbeGrammar } from '../probe.js';
import type { Row } from '../render.js';
import { parseSpatial, type SpatialGeometry } from './spatial.js';
import { AREA_SEPARATOR, joinFeatures, joinedRings, ringsCentroid } from './join.js';

/** One outline: a GeoJSON feature keyed by the gazetteer's id, with the gazetteer's match keys. */
export interface MapFeature {
  readonly type: 'Feature';
  readonly id: string;
  readonly properties: {
    readonly name: string;
    readonly keys: readonly string[];
  };
  readonly geometry: unknown;
}

/** Outlines, as the library's `geo` folder holds them (`countries.json`, `regions/<country>.json`). */
export interface MapGeography {
  readonly type: 'FeatureCollection';
  readonly features: readonly MapFeature[];
}

/**
 * Border lines, as the library's `geo` folder holds them: `borders.json` between countries
 * (`level: 'country'`), `borders/<country>.json` between one country's first-level regions
 * (`level: 'state'`). Coasts are no border.
 */
export interface MapLines {
  readonly type: 'FeatureCollection';
  readonly features: readonly {
    readonly type: 'Feature';
    readonly properties: { readonly level: 'country' | 'state'; readonly country?: string };
    readonly geometry: unknown;
  }[];
}

/**
 * Tableau's background map, as the map draws it from bundled outlines: the style's water and land,
 * washed out toward white, and the border lines given in `borders`. No streets, terrain or place
 * labels.
 */
export interface MapBasemap {
  /** The background map's style; Light when the workbook names none. */
  readonly style: 'light' | 'normal' | 'dark' | 'streets';
  /** Washed out toward white, from 0 (not at all) to 1 (no basemap). Default 0. */
  readonly washout?: number | undefined;
  /** The water layer is shown. Default true. */
  readonly water?: boolean | undefined;
}

/** A basemap's colours: the sea, the land and the border lines between countries and between regions. */
interface BasemapColors {
  readonly water: string;
  readonly noWater: string;
  readonly land: string;
  readonly country: string;
  readonly state: string;
}

/**
 * The colours of each style, measured on Tableau's renders (`docs/spikes/maps.md`, "The basemap").
 * Dark is estimated from a render washed out 0.54, unblended.
 */
export const BASEMAP_COLORS: Readonly<Record<MapBasemap['style'], BasemapColors>> = {
  light: { water: '#ffffff', noWater: '#ffffff', land: '#e8e8e8', country: '#b4b4b4', state: '#cccccc' },
  normal: { water: '#c1d2d2', noWater: '#f5f5f5', land: '#e6e6e6', country: '#b0b0b0', state: '#cccccc' },
  dark: { water: '#2a2a2a', noWater: '#2a2a2a', land: '#0e0e0e', country: '#555555', state: '#444444' },
  streets: { water: '#75cff0', noWater: '#f5f5f5', land: '#e4ecc2', country: '#b4b4b4', state: '#cccccc' },
};

/**
 * The widest view, in degrees of longitude, at which the basemap draws the borders between a
 * country's regions: at the scale of the world Tableau's basemap shows the borders between
 * countries only.
 */
export const STATE_BORDER_SPAN = 90;

/** A drawn line: a row's spatial value as a GeoJSON feature. */
interface LineFeature {
  readonly type: 'Feature';
  readonly properties: Record<string, never>;
  readonly geometry: SpatialGeometry;
}

/** Anything drawn with a GeoJSON geometry: an outline or a line. */
type Shaped = { readonly geometry: unknown };

/** West, south, east, north, in degrees. */
export type MapExtent = readonly [number, number, number, number];

/** A dual axis of a coordinate: the shelf whose coordinate Tableau's view lists twice, and whether its two axes are synchronized. */
export interface MapDualAxis {
  readonly shelf: 'rows' | 'columns';
  readonly synchronized: boolean;
}

export interface MapDescription {
  /**
   * `symbol`: a mark per row at its coordinates. `filled`: each row's area filled. `line`: each
   * row's spatial value (`geometry`, a line or points the data's own coordinates build, as
   * Tableau's `MAKELINE` and `MAKEPOINT` do) stroked, as great-circle arcs. `text`: each row's
   * label centred on its coordinates, with no symbol (Tableau's text mark). `path`: a line through
   * the rows' coordinates in `path` order, straight in the projection (Tableau's line mark on a map).
   */
  readonly kind: 'symbol' | 'filled' | 'line' | 'text' | 'path';
  /** The geographic member (the finest geographic field of the view). */
  readonly location?: Field | undefined;
  /** The gazetteer area id of each row; joins a row to its outline before the member's name does. */
  readonly area?: Field | undefined;
  readonly latitude?: Field | undefined;
  readonly longitude?: Field | undefined;
  /**
   * The view's coordinate on a dual axis (a map of two layers on one coordinate shelf): the probe
   * lists that coordinate twice, as Tableau's description does. It changes nothing drawn.
   */
  readonly dualAxis?: MapDualAxis | undefined;
  /**
   * Tableau's generated geometry, which its description lists on a filled map's marks card. Reported
   * to the probe as the `geometry` channel; the outlines drawn are `areas`. On a `line` map, the
   * spatial value each row's line is drawn from: well-known text, in Tableau's `GEOGRAPHY('…')`
   * or bare, or a GeoJSON geometry.
   */
  readonly geometry?: Field | undefined;
  /** Outlines a `filled` map joins rows to. */
  readonly areas?: readonly MapGeography[] | undefined;
  /** Land drawn under the marks. Default none. */
  readonly background?: MapGeography | undefined;
  /**
   * Tableau's background map, drawn with `background` as its land: the style's sea fills the view,
   * the land and `borders` are drawn in the style's colours, washed out as given; a washout of 1
   * draws nothing. Absent: `background` in the library's default look (grey land, white edges).
   */
  readonly basemap?: MapBasemap | undefined;
  /** Border lines the basemap draws over its land (`borders.json`, `borders/<country>.json`). */
  readonly borders?: readonly MapLines[] | undefined;
  /** A field (default scale), a scale, or one fixed color. Default Tableau's blue. */
  readonly color?: FieldUse | ColorScale | string | undefined;
  /**
   * A continuous field (area from zero, the largest 20.7 px across at `markSize` 1), or one fixed
   * area in px. On a `line` map, the line's width: a field (1 to 8 px), or one fixed width in px.
   */
  readonly size?: FieldUse | number | undefined;
  /**
   * Tableau's mark size slider as the worksheet writes it (Size on the marks card), for symbols:
   * a symbol of no size field is 64 × `markSize` px in area, and a size field's largest symbol is
   * 20.7 × `markSize` px across. Absent: 1, the slider's place when the worksheet writes none.
   */
  readonly markSize?: number | undefined;
  /**
   * The shape of a symbol, where not a circle: `none` draws nothing (Tableau's custom shape whose
   * image is blank), and keeps a transparent hit area of the symbol's size, its labels and tooltips.
   */
  readonly shape?: 'none' | undefined;
  /**
   * The order of a `path` line's points (Tableau's Path), as a chart's line takes it. Absent: by
   * longitude, as a chart's line without a path runs along its x (an assumption on a map).
   */
  readonly path?: FieldUse | undefined;
  /** A `path` line's width in px with no size field. Default 2.6, a `line` map's. */
  readonly lineWidth?: number | undefined;
  /** A `path` line draws a marker at each point (Tableau's markers set to all). */
  readonly markers?: boolean | undefined;
  /** Tooltip fields (Tableau's Tooltip shelf): one `Title: value` line each unless `tooltipText` says otherwise. */
  readonly tooltip?: readonly FieldUse[] | undefined;
  /** What the tooltip says (Tableau's "Edit Tooltip" text), as a `Layer` takes it. */
  readonly tooltipText?: Template | undefined;
  /** Fields on Detail: they split the marks (the geographic fields of the view), as a `Layer` takes them. */
  readonly detail?: readonly FieldUse[] | undefined;
  /**
   * Mark label fields (Tableau's Label shelf), as a `Layer` takes them: drawn at each row's
   * coordinates, beside a symbol or centred on an area (at the point the query places the member).
   * Rows without coordinates get no label.
   */
  readonly label?: FieldUse | readonly FieldUse[] | Template | undefined;
  /** What the label says (Tableau's "Edit Label" text), as a `Layer` takes it. */
  readonly labelText?: Template | undefined;
  /** As a `Layer`'s: `visible: false` keeps the label fields bound without drawing them. */
  readonly labelStyle?: LabelStyle | undefined;
  /** Mark opacity, 0 to 1. Default Tableau's for a map: 0.8 for areas, 1 for symbols and lines. */
  readonly opacity?: number | undefined;
  /**
   * The line round each filled area or symbol: the colour the worksheet sets for its marks' border,
   * or `none` when the border is off. Default: on areas, Tableau's automatic outline, a 1 px grey;
   * on symbols, none.
   */
  readonly outline?: string | undefined;
  /**
   * The halo Tableau draws round its symbols over a background map (Color, Effects, Halo): a ring
   * of this colour 1.5 px wide just outside each mark, under every mark of its layer. Absent: none.
   * Not read on areas or lines.
   */
  readonly halo?: string | undefined;
  /** The extent to show; default the marks' extent. */
  readonly extent?: MapExtent | undefined;
  /**
   * Tableau's view shows streets at city scale (its background map is on and its street layers are
   * not switched off). The app draws no streets; at that scale the map says so in its corner.
   */
  readonly streets?: boolean | undefined;
  /**
   * Where a symbol's label is drawn: `below` the mark, centred under it (Tableau's automatic
   * alignment; the default), or on the `mark`, centred on it (the worksheet's labels aligned to the
   * middle). An area's label is always centred on the area.
   */
  readonly labelPosition?: 'below' | 'mark' | undefined;
  /**
   * The worksheet's text colour, when it is not black: Tableau's automatic label colour uses it
   * where it would draw black (below a symbol, and on a light mark). A layer's own label colour
   * wins. Default: black.
   */
  readonly labelInk?: string | undefined;
  /**
   * The map's layers, in drawing order (later layers paint over earlier ones), when it has several
   * (Tableau's map layers, or a dual axis of coordinates): each draws its own marks with its own
   * kind, place, color, size, label and tooltip, and the description's own marks fields are not
   * read. Absent: the description is the map's one layer.
   */
  readonly layers?: readonly MapLayer[] | undefined;
  /**
   * The column saying which grain each row is at, when the query returns the layers' grains as one
   * result: each layer then draws only the rows of its own `grain`.
   */
  readonly grain?: Field | undefined;
}

/** One layer of a map of several: the marks fields of a {@link MapDescription}, and its grain. */
export interface MapLayer {
  readonly kind: 'symbol' | 'filled' | 'line' | 'text' | 'path';
  readonly location?: Field | undefined;
  readonly area?: Field | undefined;
  readonly geometry?: Field | undefined;
  readonly areas?: readonly MapGeography[] | undefined;
  readonly color?: FieldUse | ColorScale | string | undefined;
  readonly size?: FieldUse | number | undefined;
  readonly tooltip?: readonly FieldUse[] | undefined;
  readonly tooltipText?: Template | undefined;
  readonly detail?: readonly FieldUse[] | undefined;
  readonly label?: FieldUse | readonly FieldUse[] | Template | undefined;
  readonly labelText?: Template | undefined;
  readonly labelStyle?: LabelStyle | undefined;
  readonly opacity?: number | undefined;
  /** As {@link MapDescription.markSize}. */
  readonly markSize?: number | undefined;
  /** As {@link MapDescription.outline}. */
  readonly outline?: string | undefined;
  /** As {@link MapDescription.halo}. */
  readonly halo?: string | undefined;
  /** As {@link MapDescription.shape}. */
  readonly shape?: 'none' | undefined;
  /** As {@link MapDescription.path}. */
  readonly path?: FieldUse | undefined;
  /** As {@link MapDescription.lineWidth}. */
  readonly lineWidth?: number | undefined;
  /** As {@link MapDescription.markers}. */
  readonly markers?: boolean | undefined;
  /** The grain whose rows the layer draws, by the map's `grain` column; absent: every row. */
  readonly grain?: number | undefined;
}

/** The layers a map draws: its `layers`, else the description itself as its one layer. */
export function mapLayers(desc: MapDescription): readonly MapLayer[] {
  return desc.layers ?? [{ ...desc, grain: undefined }];
}

export interface CompiledMap {
  /** The marks: the rows, and nothing else, so that every Vega mark of this view is a data mark. */
  readonly spec: Record<string, unknown>;
  readonly data: Record<string, Row[]>;
  /**
   * The land under the marks, as a view of its own with the same size and projection: the map's
   * background, as Tableau's basemap is, never counted as marks. `null` without `background`.
   */
  readonly land: { readonly spec: Record<string, unknown>; readonly data: Record<string, Row[]> } | null;
  /** Rows drawn. */
  readonly placed: number;
  /** Rows whose member found no outline (filled) or that have no coordinates (symbol): not drawn. */
  readonly unplaced: number;
  /**
   * The map as the probe reports a chart's grammar: latitude on rows, longitude on columns and one
   * marks card (`circle`, or `map` for filled areas, as Tableau's description names them). `null`
   * when the grammar cannot describe it.
   */
  readonly structure: ProbeGrammar | null;
  /** The tooltip of each drawn row, as a `Chart` builds it from `tooltip` and `tooltipText`; `null`: none. The first layer's when there are several. */
  readonly tooltip: Template | null;
  /** The tooltip of each layer's rows, in the order of {@link mapLayers}; `null`: none. */
  readonly tooltips: readonly (Template | null)[];
  /** `streets` is set and the view spans less than {@link STREET_SPAN} degrees of longitude: Tableau would show streets here. */
  readonly streetScale: boolean;
  /** The marks that paint nothing of their own (a blank shape's, a text's), which the probe judges by their labels. */
  readonly judgedByLabel: JudgedByLabel;
}

/**
 * The widest view, in degrees of longitude, at which Tableau's background map shows streets: about
 * zoom 9, where a view some 600 px wide spans 1.7°.
 */
export const STREET_SPAN = 2;

/** Row key of the tooltip text on a drawn row. */
export const MAP_TOOLTIP = '__rfm_map_tooltip';
/** Row key of a drawn row's index in the query's rows. */
export const MAP_ROW = '__rfm_map_row';
/** Row key of the layer that draws a row, on a map of several layers (absent: the map's one layer). */
export const MAP_LAYER = '__rfm_map_layer';
/** Name of the unit that draws the rows, as a `Chart` names the unit of its layer 0 (the land under them has another name). */
const MAP_UNIT = 'rfm_layer_0_0';
/** Prefix of a map layer's unit name, `rfm_layer_<layer>_0`, as a `Chart` names the units of its layers. */
const LAYER_MARK = 'rfm_layer_';
/** Name Vega gives the marks that draw the rows (of the first layer, on a map of several). */
export const MAP_MARKS = `${MAP_UNIT}_marks`;
const SHAPE = '__rfm_map_shape';
/** A `path` layer's row's place on its line: its path rank, else its longitude. */
const PATH_ORDER = '__rfm_map_path';
const LABEL_LON = '__rfm_map_label_lon';
const LABEL_LAT = '__rfm_map_label_lat';
const LABEL_TEXT = '__rfm_map_label';
const LAND = '#e6e6e6';
const BORDER = '#ffffff';
/**
 * Tableau's automatic outline round filled areas, where the workbook sets no border: a grey about
 * 1 px wide (in its screenshots of three workbooks' filled maps, `#686868` to `#7a7877` at the
 * darkest pixel of each crossing). A border the worksheet sets is drawn instead (`outline`).
 */
const AREA_OUTLINE = '#707070';
/**
 * Tableau's opacity for a filled map's areas where the workbook writes none: 80% (alpha 205 in its
 * marks-only renders of 12 filled zones in 4 workbooks, the basemap on or off). A symbol or a line
 * with none written is opaque (alpha 255 in 3 workbooks). A written opacity is drawn as written.
 * It is the fill's alone: the outline round the areas stays opaque (its grey at alpha 246 to 254,
 * against 205 for the fill, in 12 zones of 3 workbooks).
 */
const AREA_OPACITY = 0.8;
const DEFAULT_COLOR = '#4e79a7';
/**
 * Tableau's map symbols by its mark size slider `s` (`markSize`, 1 unwritten), measured on its
 * marks renders (`docs/spikes/maps.md`, round 19): a size field's largest symbol is 20.7·s px
 * across (20.0 to 21.0 px per unit of the slider in 6 zones of sliders 1 to 2.18), the areas
 * from zero up to it (a mark of a hundredth of the largest value 2 px across); a symbol of no
 * size field is 64·s px in area (6 px across at 0.54 in 291 marks of one zone, 8 px unwritten).
 */
const SYMBOL_SPAN = 20.7;
/** The least area of a symbol sized by a field, in px: 2 px across, as Tableau draws a value near zero. */
const SYMBOL_LEAST = 4;
const DEFAULT_SYMBOL_SIZE = 64;
/** The area, in px, of a size field's largest symbol that the fit's margin is calibrated on (20 px across). */
const FIT_SIZED_AREA = 400;

/** A symbol's area in px when no field sizes it. */
function symbolArea(layer: MapLayer): number {
  return typeof layer.size === 'number' ? layer.size : DEFAULT_SYMBOL_SIZE * (layer.markSize ?? 1);
}

/** The areas, in px, a size field's symbols run over: from zero to the slider's largest. */
function sizeRange(layer: MapLayer): [number, number] {
  const across = SYMBOL_SPAN * (layer.markSize ?? 1);
  return [SYMBOL_LEAST, Math.max(SYMBOL_LEAST, across * across)];
}

/**
 * The width of Tableau's halo outside a symbol, in px: a pale ring 1 to 2 px wide round each mark
 * in its marks renders of 9 symbol map zones (`docs/spikes/maps.md`, round 19). Drawn as a stroke
 * twice as wide centred on a circle the mark's size, under the mark, so the mark keeps its size.
 */
const HALO_WIDTH = 1.5;
/** Name prefix of a layer's halo unit: a helper the probe does not report as marks (`KEEPER_MARK`). */
const HALO_UNIT = `${KEEPER_MARK}_halo_`;
/** A line's width by a field, in px: the chart grammar's range for lines. */
const LINE_WIDTH_RANGE: readonly [number, number] = [1, 8];
/** A line's width the workbook gives no size: the chart grammar's (Tableau draws such lines 2 to 3.5 px wide). */
const DEFAULT_LINE_WIDTH = 2.6;
/** The margin around the fitted marks, as a share of the smaller side; none round a saved extent. */
const MARGIN = 0.06;
/** A drawn row is selected, or nothing is: the signal holds the selected rows' indexes in the query's rows. */
const SELECT_TEST = `length(${SELECTED_SIGNAL}) == 0 || indexof(${SELECTED_SIGNAL}, datum['${MAP_ROW}']) >= 0`;

/** Opacity `base`, dimmed for the rows a selection leaves out, as a `Chart` dims them. */
function selectableOpacity(base: number): Record<string, unknown> {
  return { condition: { test: SELECT_TEST, value: base }, value: base * DIM_FACTOR };
}

/** The mark's colour value and size value a label row carries, for its colour and placement. */
const LABEL_COLOR = '__rfm_map_label_color';
const LABEL_SIZE = '__rfm_map_label_size';
/** Tableau's automatic label colour off the mark, and on a mark too light for white. */
const LABEL_DARK = '#000000';
const LABEL_LIGHT = '#ffffff';
/**
 * On its mark, Tableau's automatic label is white on a mark whose relative luminance is below this,
 * black otherwise: measured on one map's ten circles of one ramp, where it switches between 0.258
 * and 0.267 (`docs/spikes/maps.md`, "Labels on a map's marks").
 */
const LABEL_CONTRAST = 0.262;
/** The gap between a symbol and the label below it, in px. */
const LABEL_GAP = 3;

/** Relative luminance (WCAG's, as Vega's `luminance`) of a `#rrggbb` colour; `null` for any other. */
function luminance(color: string): number | null {
  const m = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(color);
  if (!m) return null;
  const lin = (h: string | undefined): number => {
    const v = parseInt(h ?? '0', 16) / 255;
    return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * lin(m[1]) + 0.7152 * lin(m[2]) + 0.0722 * lin(m[3]);
}

/**
 * A map label's colour, as Tableau's automatic colour gives it unless the worksheet sets one: off
 * its mark (below a symbol) `dark`; on its mark (a centred symbol's, an area's) white on a dark mark
 * and `dark` on a light one, by the mark's own colour (its `scale` when the colour is a field's).
 * `dark` is black, or the worksheet's text colour when it sets one.
 */
function labelColor(layer: MapLayer, below: boolean, scale: string | null, dark: string): Record<string, unknown> {
  const set = layer.labelStyle?.color;
  if (set !== undefined) return { value: set };
  if (below) return { value: dark };
  if (scale === null) {
    const fill = typeof layer.color === 'string' ? layer.color : DEFAULT_COLOR;
    const l = luminance(fill);
    return { value: l !== null && l < LABEL_CONTRAST ? LABEL_LIGHT : dark };
  }
  return {
    condition: { test: `luminance(scale('${scale}', datum['${LABEL_COLOR}'])) < ${LABEL_CONTRAST}`, value: LABEL_LIGHT },
    value: dark,
  };
}

/**
 * A text mark's colour: the worksheet's label colour when it sets one, else the mark's own (its
 * colour field's, or the colour it sets), else `dark`. The text is the mark, so no contrast rule.
 */
function textColor(layer: MapLayer, rows: readonly Row[], dark: string): Record<string, unknown> {
  const set = layer.labelStyle?.color;
  if (set !== undefined) return { value: set };
  if (typeof layer.color === 'string') return { value: layer.color };
  const encoding = rows.length > 0 ? colorEncoding(layer.color, rows) : undefined;
  return encoding ? { ...encoding, field: LABEL_COLOR } : { value: dark };
}

/** How far below a symbol's centre its label starts: the symbol's radius (by its `scale` when sized by a field) and a gap. Vega draws a circle of size s with diameter √s. */
function belowOffset(layer: MapLayer, scale: string | null): number | { expr: string } {
  if (scale === null) {
    return Math.sqrt(symbolArea(layer)) / 2 + LABEL_GAP;
  }
  return { expr: `sqrt(max(0, scale('${scale}', datum['${LABEL_SIZE}']))) / 2 + ${LABEL_GAP}` };
}

/**
 * The extra margin round a fitted map of symbols only: its largest symbol's radius at the slider's
 * unwritten place, in whole px (a size field's largest {@link FIT_SIZED_AREA}). Tableau's margin
 * round fitted points is a share of the view plus about a mark's radius (`docs/spikes/maps.md`,
 * "The fit's margin"), and does not grow with the slider (round 19: a slider of 3.9 padded by its
 * radius moved a zone's extent 0.34 zoom levels from Tableau's); a map with an area or a line fits
 * by their outlines and takes none.
 */
function symbolPad(layers: readonly MapLayer[]): number {
  let radius = 0;
  for (const layer of layers) {
    // A text mark, or an invisible symbol, pads as a symbol of its size would (an assumption, unmeasured).
    if (layer.kind !== undefined && layer.kind !== 'symbol' && layer.kind !== 'text') return 0;
    const size =
      typeof layer.size === 'number' ? layer.size : layer.size === undefined ? DEFAULT_SYMBOL_SIZE : FIT_SIZED_AREA;
    radius = Math.max(radius, Math.sqrt(size) / 2);
  }
  return Math.ceil(radius);
}

/**
 * The fields a selected mark reports, as a `Chart` reports a mark's dimensions: `selectBy` when
 * given, else the member, the fields on Detail and a discrete color field.
 */
export function mapSelectionFields(desc: Pick<MapLayer, 'location' | 'detail' | 'color'> & { readonly selectBy?: readonly Field[] | undefined }): string[] {
  if (desc.selectBy) return desc.selectBy.map((f) => f.name);
  const out: string[] = [];
  const add = (name: string | undefined): void => {
    if (name !== undefined && !out.includes(name)) out.push(name);
  };
  add(desc.location?.name);
  for (const d of desc.detail ?? []) add(d.field.name);
  const color = desc.color;
  if (color !== undefined && typeof color !== 'string') {
    const use = isUse(color) ? color : color.use;
    if (use.kind === 'discrete') add(use.field.name);
  }
  return out;
}

/**
 * The fields a layer's drawn mark reports to the probe's evidence, so that a hovered tooltip of
 * Tableau's can be tied to it by values: the member, the fields on Detail, color, size, tooltip and
 * label, in that order. Never the coordinates, area id or geometry that only place the mark (they
 * never equal Tableau's values), unless the layer also shows one of them.
 */
export function mapMarkFields(layer: MapLayer): string[] {
  const out: string[] = [];
  const add = (name: string | undefined): void => {
    if (name !== undefined && !out.includes(name)) out.push(name);
  };
  const addTemplate = (t: Template | undefined): void => {
    for (const p of t?.parts ?? []) if (isTemplateValue(p)) add(p.field.name);
  };
  add(layer.location?.name);
  for (const d of layer.detail ?? []) add(d.field.name);
  const color = layer.color;
  if (color !== undefined && typeof color !== 'string') add((isUse(color) ? color : color.use).field.name);
  if (layer.size !== undefined && typeof layer.size !== 'number') add(layer.size.field.name);
  for (const t of layer.tooltip ?? []) add(t.field.name);
  addTemplate(layer.tooltipText);
  const label = layer.label;
  if (isTemplate(label)) addTemplate(label);
  else if (label !== undefined) for (const u of Array.isArray(label) ? label : [label]) add((u as FieldUse).field.name);
  addTemplate(layer.labelText);
  return out;
}

/** A row's values of `fields`, as the evidence reports a mark's: dates as ISO text, absent fields left out. */
export function mapMarkValues(row: Row, fields: readonly string[]): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const f of fields) {
    if (!(f in row)) continue;
    const v = row[f];
    out[f] = v instanceof Date ? v.toISOString() : v;
  }
  return out;
}

/** A field name as a Vega-Lite field: dots, brackets and backslashes escaped. */
function vlField(name: string): string {
  return name.replace(/[.[\]\\]/g, (c) => `\\${c}`);
}

/** The match key of a member, as the gazetteer writes its keys: trimmed and lower-cased. */
export function matchKey(value: unknown): string {
  return plainText(value).trim().toLowerCase();
}

/** Outlines from the text of one of the library's `geo` files, as an app imports it (`?raw`). */
export function parseGeography(text: string): MapGeography {
  return JSON.parse(text) as MapGeography;
}

/** Border lines from the text of one of the library's `geo/borders` files, as an app imports it (`?raw`). */
export function parseLines(text: string): MapLines {
  return JSON.parse(text) as MapLines;
}

interface FeatureIndex {
  readonly byId: ReadonlyMap<string, MapFeature>;
  /** `null`: several outlines share the key, so the member is ambiguous and is not drawn. */
  readonly byKey: ReadonlyMap<string, MapFeature | null>;
  /** The joined outlines of territories, by their value, as they are first drawn. */
  readonly joined: Map<string, MapFeature | undefined>;
}

// Keep conflicts off FeatureIndex, which is reachable through the kit's public exports.
const featureConflicts = new WeakMap<FeatureIndex, { ids: ReadonlySet<string>; keys: ReadonlySet<string> }>();

function outlineKey(geometry: unknown): string {
  if (geometry && typeof geometry === 'object' && 'type' in geometry && 'coordinates' in geometry) {
    return JSON.stringify([geometry.type, geometry.coordinates]);
  }
  return JSON.stringify(geometry ?? null);
}

function hasGeometry(feature: MapFeature): boolean {
  const g = feature.geometry;
  return g !== null && typeof g === 'object' && 'type' in g &&
    (('coordinates' in g && Array.isArray(g.coordinates) && g.coordinates.length > 0) ||
      ('geometries' in g && Array.isArray(g.geometries) && g.geometries.length > 0));
}

export function indexFeatures(geographies: readonly MapGeography[]): FeatureIndex {
  const byId = new Map<string, MapFeature>();
  const idsByKey = new Map<string, Set<string>>();
  const ids = new Set<string>();
  for (const g of geographies) {
    for (const f of g.features) {
      const first = byId.get(f.id);
      if (!first) byId.set(f.id, f);
      else if (first !== f && !ids.has(f.id) && outlineKey(first.geometry) !== outlineKey(f.geometry)) ids.add(f.id);
      for (const k of f.properties.keys) {
        const owners = idsByKey.get(k) ?? new Set<string>();
        owners.add(f.id);
        idsByKey.set(k, owners);
      }
    }
  }
  const byKey = new Map<string, MapFeature | null>();
  const keys = new Set<string>();
  for (const [key, owners] of idsByKey) {
    const id = owners.size === 1 ? owners.values().next().value : undefined;
    if (id !== undefined && ids.has(id)) keys.add(key);
    byKey.set(key, id === undefined || ids.has(id) ? null : byId.get(id) ?? null);
  }
  for (const id of ids) byId.delete(id);
  const index = { byId, byKey, joined: new Map<string, MapFeature | undefined>() };
  if (ids.size) featureConflicts.set(index, { ids, keys });
  return index;
}

type OutlineOmission =
  | 'Ambiguous place name'
  | 'No matching outline'
  | 'No outline for this place'
  | 'Conflicting outlines for this place';

/**
 * The outline of a row: by area id, else by the member's match key when exactly one outline has
 * it. An area value of several ids (a custom territory's members, `US-WA|US-OR`) is one outline,
 * their union.
 */
export function featureOf(row: Row, desc: Pick<MapLayer, 'area' | 'location'>, idx: FeatureIndex): MapFeature | undefined {
  const result = outlineOf(row, desc, idx);
  return typeof result === 'string' ? undefined : result;
}

function outlineOf(
  row: Row, desc: Pick<MapLayer, 'area' | 'location'>, idx: FeatureIndex,
  onMissingBoundaries?: (names: string) => void,
): MapFeature | OutlineOmission {
  const area = desc.area ? row[desc.area.name] : undefined;
  const conflict = featureConflicts.get(idx);
  if (typeof area === 'string' && area !== '') {
    const ids = area.split(AREA_SEPARATOR);
    if (ids.some((id) => conflict?.ids.has(id))) return 'Conflicting outlines for this place';
    const members = ids.map((id) => idx.byId.get(id));
    if (ids.length > 1) {
      if (!idx.joined.has(area)) idx.joined.set(area, joinFeatures(area, members));
      const union = idx.joined.get(area);
      if (union && onMissingBoundaries) {
        const missing = new Set(members.flatMap((f) => f && !hasGeometry(f) ? [f.properties.name] : []));
        if (missing.size) onMissingBoundaries([...missing].join(', '));
      }
      return union ?? 'No outline for this place';
    }
    return members[0] ?? 'No outline for this place';
  }
  if (!desc.location) return 'No matching outline';
  const value = row[desc.location.name];
  if (value === null || value === undefined) return 'No matching outline';
  const key = matchKey(value);
  if (conflict?.keys.has(key)) return 'Conflicting outlines for this place';
  const feature = idx.byKey.get(key);
  if (feature === null) return 'Ambiguous place name';
  return feature ?? 'No matching outline';
}

function isUse(value: FieldUse | ColorScale): value is FieldUse {
  return 'field' in value && 'kind' in value;
}

function colorEncoding(color: MapLayer['color'], rows: readonly Row[]): Record<string, unknown> | undefined {
  if (color === undefined || typeof color === 'string') return undefined;
  const use = isUse(color) ? color : color.use;
  const base = {
    field: vlField(use.field.name),
    title: use.field.title,
    legend: null,
  };
  if (isUse(color)) {
    return use.kind === 'discrete'
      ? { ...base, type: 'nominal', scale: { range: [...TABLEAU_10] } }
      : {
          ...base,
          type: 'quantitative',
          scale: {
            type: 'linear',
            range: [...DEFAULT_SEQUENTIAL],
            zero: false,
          },
        };
  }
  // A scale resolves against the rows drawn, as the chart grammar's does: assignments, member order, steps.
  const resolved = resolveScale(color, rows);
  const type = resolved.kind === 'continuous' ? 'quantitative' : use.field.type === 'string' ? 'nominal' : 'ordinal';
  return { ...base, type, scale: { ...resolved.vegaLite } };
}
/**
 * The map's grammar as a `Chart` of circle layers over latitude and longitude would declare it
 * (one per map layer, each drawing its own grain), with the mark renamed as Tableau names it: the
 * probe's description, and each layer's tooltip template, labels and path order.
 */
function describeMap(
  desc: MapDescription,
  rows: readonly Row[],
  width: number,
  height: number,
): {
  structure: ProbeGrammar | null;
  tooltips: (Template | null)[];
  labels: ReadonlyMap<number, string>[];
  paths: ReadonlyMap<number, number>[];
} {
  const layers = mapLayers(desc);
  const grain = desc.layers ? desc.grain : undefined;
  try {
    const compiled = compileGrammar(
      {
        id: 'map',
        rows: desc.latitude ? [desc.latitude.continuous] : [],
        columns: desc.longitude ? [desc.longitude.continuous] : [],
        ...(grain ? { grain } : {}),
        layers: layers.map((l) => ({
          mark: l.kind === 'path' ? ('line' as const) : ('circle' as const),
          color: l.color,
          size: l.kind === 'filled' ? undefined : l.size,
          label: l.label,
          labelText: l.labelText,
          labelStyle: l.labelStyle,
          tooltip: l.tooltip,
          tooltipText: l.tooltipText,
          detail: l.detail,
          ...(l.kind === 'path' && l.path ? { path: l.path } : {}),
          ...(grain ? { grain: l.grain } : {}),
        })),
      },
      rows,
      { width, height },
    );
    const structure = compiled.structure;
    // Tableau names the mark of areas and of lines alike: `map`; a blank custom shape is its shape mark.
    const markOf = (i: number): string => {
      const l = layers[i];
      if (l?.kind === 'text') return 'text';
      if (l?.kind === 'path') return 'line';
      if (l?.kind === undefined || l.kind === 'symbol') return l?.shape === 'none' ? 'shape' : 'circle';
      return 'map';
    };
    // The marks card lists the geometry; the drawn marks do not carry it (the outlines are the library's, a line's its row's).
    const geometryOf = (i: number): GrammarBinding[] => {
      const g = layers[i]?.geometry;
      return g ? [{ channel: 'geometry', field: g.name, kind: 'discrete' }] : [];
    };
    // The label text of each query row, as the chart's grammar renders it (formatted as a `Layer`'s label is).
    const labels = layers.map((l, i) => {
      const out = new Map<number, string>();
      if (!structure.layers[i]?.label) return out;
      for (const r of compiled.data[DATASET]) {
        if (grain && r[grain.name] !== l.grain) continue;
        const index = r[ROW_FIELD];
        const text = r[`__rfm_label_${i}`];
        if (typeof index === 'number' && typeof text === 'string' && text !== '') out.set(index, text);
      }
      return out;
    });
    // The rank of each query row on its line, as the chart's grammar orders a line's points by its path.
    const paths = layers.map((l, i) => {
      const out = new Map<number, number>();
      if (l.kind !== 'path' || !l.path) return out;
      for (const r of compiled.data[DATASET]) {
        if (grain && r[grain.name] !== l.grain) continue;
        const index = r[ROW_FIELD];
        const rank = r[`__rfm_path_${i}`];
        if (typeof index === 'number' && typeof rank === 'number' && Number.isFinite(rank)) out.set(index, rank);
      }
      return out;
    });
    // A dual axis of a coordinate: the shelf lists it twice, as Tableau's description does.
    const dual = desc.dualAxis;
    const twice = (shelf: GrammarShelfField[]): GrammarShelfField[] =>
      shelf.flatMap((f) =>
        (['primary', 'secondary'] as const).map((axis) => ({ ...f, dualAxis: { axis, synchronized: dual?.synchronized ?? false } })),
      );
    return {
      structure: {
        ...structure,
        rows: dual?.shelf === 'rows' ? twice(structure.rows) : structure.rows,
        columns: dual?.shelf === 'columns' ? twice(structure.columns) : structure.columns,
        layers: structure.layers.map((l, i) => ({ ...l, mark: markOf(i), encodings: [...l.encodings, ...geometryOf(i)] })),
        panes: structure.panes.map((p) => ({
          ...p,
          marks: p.marks.map((m) => ({ ...m, mark: markOf(m.layer) })),
        })),
      },
      tooltips: layers.map((_, i) => compiled.tooltips[i] ?? null),
      labels,
      paths,
    };
  } catch {
    return { structure: null, tooltips: layers.map(() => null), labels: layers.map(() => new Map()), paths: layers.map(() => new Map()) };
  }
}

/** The tooltip text of a row: one `Title: value` line per field, formatted as the field is. */
export function mapTooltipText(row: Row, uses: readonly FieldUse[]): string {
  return uses
    .map((u) => {
      const value = row[u.field.name];
      return `${u.field.title}: ${u.field.format ? formatWith(u.field.format.id, value) : plainText(value)}`;
    })
    .join('\n');
}

/** What the projection fits: the saved extent, else the drawn outlines (with the lines and points, when there are lines), else the drawn lines and points. */
function fitTarget(
  desc: MapDescription,
  points: readonly (readonly [number, number])[],
  features: readonly MapFeature[],
  lines: readonly LineFeature[],
): unknown {
  if (desc.extent) {
    const [w, s, e, n] = desc.extent;
    return {
      type: 'Feature',
      properties: {},
      geometry: {
        type: 'MultiPoint',
        coordinates: [
          [w, s],
          [e, n],
        ],
      },
    };
  }
  if (lines.length > 0) {
    const atPoints = points.length > 0 ? [{ type: 'Feature', properties: {}, geometry: { type: 'MultiPoint', coordinates: points } }] : [];
    return { type: 'FeatureCollection', features: [...features, ...lines, ...atPoints] };
  }
  if (features.length > 0) return { type: 'FeatureCollection', features };
  if (points.length > 0)
    return {
      type: 'Feature',
      properties: {},
      geometry: { type: 'MultiPoint', coordinates: points },
    };
  return null;
}

/**
 * The longitude the projection centres when the marks (or the saved extent) cross the
 * antimeridian, as Alaska's islands do; `null` when they do not, so other maps project unrotated.
 * The marks' arc is the circle less its widest gap, at one-degree resolution.
 */
function wrapCentre(desc: Pick<MapDescription, 'extent'>, points: readonly (readonly [number, number])[], features: readonly Shaped[]): number | null {
  if (desc.extent) {
    const [w, , e] = desc.extent;
    return e >= w ? null : normalLon(w + (e + 360 - w) / 2);
  }
  const { best, bestEnd } = widestGap(points, features);
  if (best === 0 || best === 360) return null;
  const start = (bestEnd + 1) % 360;
  const length = 360 - best;
  if (start + length <= 360) return null;
  return normalLon(start + length / 2 - 180);
}

/** The widest run of one-degree bins of longitude that no point or outline occupies (`best` bins, ending at bin `bestEnd`). */
function widestGap(points: readonly (readonly [number, number])[], features: readonly Shaped[]): { best: number; bestEnd: number } {
  const occupied = new Uint8Array(360);
  const visit = (c: unknown): void => {
    if (!Array.isArray(c)) return;
    if (typeof c[0] === 'number') {
      const bin = Math.floor(normalLon(c[0]) + 180);
      occupied[Math.min(359, Math.max(0, bin))] = 1;
      return;
    }
    for (const x of c) visit(x);
  };
  for (const p of points) visit(p);
  for (const f of features) visit((f.geometry as { coordinates?: unknown } | null)?.coordinates);
  let best = 0;
  let bestEnd = -1;
  let run = 0;
  for (let i = 0; i < 720; i++) {
    if (occupied[i % 360] === 0) {
      run += 1;
      if (run > best && run <= 360) {
        best = run;
        bestEnd = i % 360;
      }
    } else run = 0;
  }
  return { best, bestEnd };
}

function normalLon(lon: number): number {
  return ((((lon + 180) % 360) + 360) % 360) - 180;
}

/** The longitude span the view fits, in degrees: the saved extent's, else the drawn points'; `null` for outlines alone. */
function fitSpan(desc: MapDescription, points: readonly (readonly [number, number])[]): number | null {
  if (desc.extent) {
    const [w, , e] = desc.extent;
    return e >= w ? e - w : e + 360 - w;
  }
  if (points.length === 0) return null;
  const lons = points.map((p) => p[0]);
  return Math.max(...lons) - Math.min(...lons);
}

/** The longitude span the view fits, in degrees: the saved extent's, else the drawn points' and outlines'; `Infinity` for nothing drawn. */
function viewSpan(desc: MapDescription, points: readonly (readonly [number, number])[], features: readonly Shaped[]): number {
  if (desc.extent || features.length === 0) return fitSpan(desc, points) ?? Infinity;
  const { best } = widestGap(points, features);
  return best === 360 ? Infinity : 360 - best;
}

/** `color` washed out toward white by `washout` (0 to 1), linearly in each channel. */
export function washedOut(color: string, washout: number): string {
  if (washout <= 0) return color;
  const w = Math.min(1, washout);
  const channel = (i: number): string => {
    const c = Number.parseInt(color.slice(1 + 2 * i, 3 + 2 * i), 16);
    return Math.round(c + (255 - c) * w)
      .toString(16)
      .padStart(2, '0');
  };
  return `#${channel(0)}${channel(1)}${channel(2)}`;
}

/**
 * The land view under the marks: `background` in the library's default look, or, with a basemap,
 * the style's sea behind the land, the land, and the border lines (a country's regions' only when
 * the view spans less than {@link STATE_BORDER_SPAN} degrees). `null`: a basemap washed out fully.
 */
function landView(desc: MapDescription, background: MapGeography, frame: Record<string, unknown>, span: number): CompiledMap['land'] {
  const shape = { shape: { field: SHAPE, type: 'geojson' } };
  const landData = { rfm_map_land: background.features.map((f) => ({ [SHAPE]: f })) };
  const basemap = desc.basemap;
  if (!basemap) {
    return {
      spec: {
        ...frame,
        layer: [
          { name: 'rfm_map_land', data: { name: 'rfm_map_land' }, mark: { type: 'geoshape', fill: LAND, stroke: BORDER, strokeWidth: 0.5 }, encoding: shape },
        ],
      },
      data: landData,
    };
  }
  const washout = basemap.washout ?? 0;
  if (washout >= 1) return null;
  const palette = BASEMAP_COLORS[basemap.style];
  const color = (c: string): string => washedOut(c, washout);
  const lines = (level: 'country' | 'state'): Row[] =>
    (desc.borders ?? []).flatMap((file) => file.features.filter((f) => f.properties.level === level).map((f) => ({ [SHAPE]: f })));
  const countries = lines('country');
  const states = span < STATE_BORDER_SPAN ? lines('state') : [];
  const data: Record<string, Row[]> = { ...landData };
  // The land is stroked in its own colour, so that the seams between its outlines do not show.
  const layer: Record<string, unknown>[] = [
    {
      name: 'rfm_map_land',
      data: { name: 'rfm_map_land' },
      mark: { type: 'geoshape', fill: color(palette.land), stroke: color(palette.land), strokeWidth: 0.5 },
      encoding: shape,
    },
  ];
  if (states.length > 0) {
    data['rfm_map_states'] = states;
    layer.push({
      name: 'rfm_map_states',
      data: { name: 'rfm_map_states' },
      mark: { type: 'geoshape', filled: false, stroke: color(palette.state), strokeWidth: 0.5 },
      encoding: shape,
    });
  }
  if (countries.length > 0) {
    data['rfm_map_countries'] = countries;
    layer.push({
      name: 'rfm_map_countries',
      data: { name: 'rfm_map_countries' },
      mark: { type: 'geoshape', filled: false, stroke: color(palette.country), strokeWidth: 0.8 },
      encoding: shape,
    });
  }
  return { spec: { ...frame, background: color(basemap.water === false ? palette.noWater : palette.water), layer }, data };
}

/** Compiles a map to a Vega-Lite spec of `width` by `height` px. */
export function compileMap(desc: MapDescription, rows: readonly Row[], width: number, height: number): CompiledMap {
  return compileMapForView(desc, rows, width, height);
}

export interface FillOmission {
  readonly layer: number;
  readonly row: number;
  readonly place: string;
  readonly reason: OutlineOmission | 'No boundary to draw' | `No boundary for ${string}`
    | 'Missing or invalid colour value' | `Missing or invalid colour value; no boundary for ${string}`;
}

/** Compiles the map and, for the chart's own disclosure, accounts for omitted fill rows. */
export function compileMapForView(desc: MapDescription, rows: readonly Row[], width: number, height: number, omissions?: FillOmission[]): CompiledMap {
  const described = describeMap(desc, rows, width, height);
  const several = desc.layers !== undefined;
  const grain = several ? desc.grain : undefined;
  const units: Record<string, unknown>[] = [];
  const labelUnits: Record<string, unknown>[] = [];
  const judged: string[] = [];
  const data: Record<string, Row[]> = {};
  const points: [number, number][] = [];
  const features: MapFeature[] = [];
  const lines: LineFeature[] = [];
  const drawn: Row[] = [];
  const labelled: Row[] = [];
  // The rows some layer is to draw, and those one did: the rest are Tableau's "N unknown".
  const owned = new Set<number>();
  const placed = new Set<number>();
  const lat = desc.latitude?.name;
  const lon = desc.longitude?.name;

  mapLayers(desc).forEach((layer, li) => {
    const template = described.tooltips[li] ?? null;
    const tooltipOf = (row: Row): string => (template ? renderTemplate(template, row) : '');
    const ranks = described.paths[li] ?? new Map<number, number>();
    const unit = several ? `${LAYER_MARK}${li}_0` : MAP_UNIT;
    const tag = several ? { [MAP_LAYER]: li } : {};
    // On a map of several layers the rows are one dataset; each layer's unit keeps its own.
    const own = several ? { transform: [{ filter: `datum['${MAP_LAYER}'] === ${li}` }] } : {};
    // Without a grain column every layer sees every row: a coarser layer then draws each of its
    // members once (its first row), not once per finer row stacked on itself.
    const seen = several && !grain ? new Set<string>() : undefined;
    const keyFields = [layer.location, ...(layer.detail ?? []).map((d) => d.field)].filter((f): f is Field => f !== undefined);
    const mine = (row: Row): boolean => {
      if (grain) return row[grain.name] === layer.grain;
      if (!seen) return true;
      // A row with no member of this layer's place, or no line, is another layer's row.
      if (layer.location && (row[layer.location.name] ?? null) === null) return false;
      if (layer.kind === 'line' && layer.geometry && (row[layer.geometry.name] ?? null) === null) return false;
      if (keyFields.length === 0) return true;
      const key = JSON.stringify(keyFields.map((f) => row[f.name] ?? null));
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    };
    const layerRows: Row[] = [];
    const colored = layer.color !== undefined && typeof layer.color !== 'string';
    const fixed = colored ? {} : { fill: typeof layer.color === 'string' ? layer.color : DEFAULT_COLOR };
    // The chart draws its own tooltip box from the row's text; the channel tells Vega which marks have one.
    const tip = template ? { tooltip: { field: MAP_TOOLTIP, type: 'nominal' } } : {};

    if (layer.kind === 'line') {
      const geometry = layer.geometry?.name;
      rows.forEach((row, i) => {
        if (!mine(row)) return;
        owned.add(i);
        const shape = geometry === undefined ? null : parseSpatial(row[geometry]);
        if (!shape) return;
        placed.add(i);
        const feature: LineFeature = { type: 'Feature', properties: {}, geometry: shape };
        lines.push(feature);
        layerRows.push({ ...row, [SHAPE]: feature, [MAP_ROW]: i, [MAP_TOOLTIP]: tooltipOf(row), ...tag });
      });
      const width =
        layer.size === undefined || typeof layer.size === 'number' || layerRows.length === 0
          ? { value: typeof layer.size === 'number' ? layer.size : DEFAULT_LINE_WIDTH }
          : { field: vlField(layer.size.field.name), type: 'quantitative', scale: { zero: true, range: [...LINE_WIDTH_RANGE] }, legend: null };
      units.push({
        name: unit,
        data: { name: 'rfm_map_rows' },
        ...own,
        mark: {
          type: 'geoshape',
          filled: false,
          strokeCap: 'round',
          ...(colored ? {} : { stroke: typeof layer.color === 'string' ? layer.color : DEFAULT_COLOR }),
        },
        encoding: {
          shape: { field: SHAPE, type: 'geojson' },
          strokeWidth: width,
          opacity: selectableOpacity(layer.opacity ?? 1),
          ...(colored && layerRows.length > 0 ? { color: colorEncoding(layer.color, layerRows) } : {}),
          ...tip,
        },
      });
    } else if (layer.kind === 'filled') {
      const idx = indexFeatures(layer.areas ?? []);
      const missingBoundaries = omissions ? new Map<number, string>() : undefined;
      const omit = (row: Row, i: number, reason: FillOmission['reason']): void => {
        const place = plainText(layer.location ? row[layer.location.name] : null).trim() || '(Blank place)';
        omissions?.push({ layer: li, row: i, place, reason });
      };
      rows.forEach((row, i) => {
        if (!mine(row)) return;
        owned.add(i);
        const feature = outlineOf(row, layer, idx, missingBoundaries && ((names) => missingBoundaries.set(i, names)));
        if (typeof feature === 'string') {
          if (omissions) omit(row, i, feature);
          return;
        }
        placed.add(i);
        if (!hasGeometry(feature)) {
          const names = missingBoundaries?.get(i);
          if (omissions) omit(row, i, names ? `No boundary for ${names}` : 'No boundary to draw');
          return;
        }
        features.push(feature);
        layerRows.push({
          ...row,
          [SHAPE]: feature,
          [MAP_ROW]: i,
          [MAP_TOOLTIP]: tooltipOf(row),
          ...tag,
        });
      });
      const color = colored && layerRows.length > 0 ? colorEncoding(layer.color, layerRows) : undefined;
      if (omissions) {
        const field = color?.type === 'quantitative' && layer.color && typeof layer.color !== 'string'
          ? (isUse(layer.color) ? layer.color : layer.color.use).field.name : undefined;
        // Account for Vega-Lite's quantitative validity filter without changing its input or scale.
        for (const row of layerRows) {
          const index = row[MAP_ROW];
          if (typeof index !== 'number') continue;
          const names = missingBoundaries?.get(index);
          const value = field === undefined ? undefined : row[field];
          if (field !== undefined && (value === null || value === undefined || !Number.isFinite(Number(value)))) {
            omit(row, index, names ? `Missing or invalid colour value; no boundary for ${names}` : 'Missing or invalid colour value');
          } else if (names) {
            omit(row, index, `No boundary for ${names}`);
          }
        }
      }
      units.push({
        name: unit,
        data: { name: 'rfm_map_rows' },
        ...own,
        mark: {
          type: 'geoshape',
          ...(layer.outline === 'none' ? { strokeWidth: 0 } : { stroke: layer.outline ?? AREA_OUTLINE, strokeWidth: 1 }),
          ...fixed,
        },
        encoding: {
          shape: { field: SHAPE, type: 'geojson' },
          fillOpacity: selectableOpacity(layer.opacity ?? AREA_OPACITY),
          strokeOpacity: selectableOpacity(1),
          ...(color ? { color } : {}),
          ...tip,
        },
      });
    } else {
      rows.forEach((row, i) => {
        if (!mine(row)) return;
        owned.add(i);
        const y = lat === undefined ? null : row[lat];
        const x = lon === undefined ? null : row[lon];
        if (typeof x !== 'number' || typeof y !== 'number' || !Number.isFinite(x) || !Number.isFinite(y)) return;
        placed.add(i);
        points.push([x, y]);
        const order = layer.kind === 'path' ? { [PATH_ORDER]: ranks.get(i) ?? x } : {};
        layerRows.push({ ...row, [MAP_ROW]: i, [MAP_TOOLTIP]: tooltipOf(row), ...order, ...tag });
      });
      const size =
        layer.size === undefined || typeof layer.size === 'number' || layerRows.length === 0
          ? { value: symbolArea(layer) }
          : {
              field: vlField(layer.size.field.name),
              type: 'quantitative',
              // Area from zero, as Tableau sizes marks by a measure, up to its slider's largest.
              scale: { range: sizeRange(layer), zero: true },
              legend: null,
            };
      const position = {
        longitude: { field: vlField(lon ?? MAP_ROW), type: 'quantitative' },
        latitude: { field: vlField(lat ?? MAP_ROW), type: 'quantitative' },
      };
      // Text, a blank shape and a line's points paint no symbol: a transparent hit area of the
      // symbol's size keeps a pointer's tooltip and the probe's mark, and paints no pixel.
      const invisible = layer.kind === 'text' || layer.kind === 'path' || layer.shape === 'none';
      if (layer.kind === 'path') {
        // Tableau's line on a map: straight between its points in the projection, a line per
        // colour and detail member, through the points in path order (a chart's line rule).
        const width =
          layer.size === undefined || typeof layer.size === 'number' || layerRows.length === 0
            ? { value: layer.lineWidth ?? (typeof layer.size === 'number' ? layer.size : DEFAULT_LINE_WIDTH) }
            : { field: vlField(layer.size.field.name), type: 'quantitative', scale: { zero: true, range: [...LINE_WIDTH_RANGE] }, legend: null };
        // The chart grammar's line rule: a measure on Detail (aggregated to the marks' level of
        // detail), Measure Names and the Path's own field split no line.
        const detail = (layer.detail ?? [])
          .filter(
            (d) =>
              d.field.role !== 'measure' &&
              d.field.measureValues?.names !== d.field &&
              d.field.name !== layer.path?.field.name,
          )
          .map((d) => ({ field: vlField(d.field.name), type: 'nominal' }));
        units.push({
          name: `${unit}_line`,
          data: { name: 'rfm_map_rows' },
          ...own,
          mark: {
            type: 'line',
            strokeCap: 'round',
            strokeJoin: 'round',
            aria: false,
            tooltip: null,
            ...(colored ? {} : { stroke: typeof layer.color === 'string' ? layer.color : DEFAULT_COLOR }),
          },
          encoding: {
            ...position,
            order: { field: PATH_ORDER, type: 'quantitative' },
            strokeWidth: width,
            opacity: selectableOpacity(layer.opacity ?? 1),
            ...(colored && layerRows.length > 0 ? { color: colorEncoding(layer.color, layerRows) } : {}),
            ...(detail.length > 0 ? { detail } : {}),
          },
        });
        if (layer.markers) {
          // Markers at the points (Tableau's markers set to all), about twice the line's width.
          const across = 'value' in width ? 2 * width.value + 2 : 2 * DEFAULT_LINE_WIDTH + 2;
          units.push({
            name: `${unit}_point`,
            data: { name: 'rfm_map_rows' },
            ...own,
            mark: { type: 'circle', aria: false, tooltip: null, ...fixed },
            encoding: {
              ...position,
              size: { value: across * across },
              opacity: selectableOpacity(layer.opacity ?? 1),
              ...(colored && layerRows.length > 0 ? { color: colorEncoding(layer.color, layerRows) } : {}),
            },
          });
        }
      }
      if (invisible) {
        // A blank shape's or a text's mark is what Tableau draws for it, its label: the probe judges it so.
        if (layer.kind !== 'path') judged.push(`${unit}_marks`);
        units.push({
          name: unit,
          data: { name: 'rfm_map_rows' },
          ...own,
          mark: { type: 'circle', fill: 'transparent', strokeWidth: 0 },
          encoding: { ...position, size: layer.kind === 'path' ? { value: DEFAULT_SYMBOL_SIZE } : size, ...tip },
        });
      } else {
        if (layer.halo !== undefined) {
          // Tableau's halo: a ring outside the mark, under every mark of the layer, so that a
          // neighbour's fill covers it where marks overlap. Not a mark of its own: no tooltip.
          units.push({
            name: `${HALO_UNIT}${li}`,
            data: { name: 'rfm_map_rows' },
            ...own,
            mark: { type: 'circle', filled: false, stroke: layer.halo, strokeWidth: 2 * HALO_WIDTH, aria: false, tooltip: null },
            encoding: { ...position, size, opacity: selectableOpacity(1) },
          });
        }
        units.push({
          name: unit,
          data: { name: 'rfm_map_rows' },
          ...own,
          mark: {
            // Tableau's circles go from their fill to the map, or to the halo (`halo`) or the
            // border the worksheet sets (`docs/spikes/maps.md`, "Pale tints" and round 19).
            type: 'circle',
            ...(layer.outline === undefined || layer.outline === 'none' ? {} : { stroke: layer.outline, strokeWidth: 1 }),
            ...fixed,
          },
          encoding: {
            ...position,
            size,
            opacity: selectableOpacity(layer.opacity ?? 1),
            ...(colored && layerRows.length > 0 ? { color: colorEncoding(layer.color, layerRows) } : {}),
            ...tip,
          },
        });
      }
    }
    drawn.push(...layerRows);

    // Labels: text at each drawn row's coordinates, in the marks' view under the name a chart gives
    // its label marks (`…_label`), so the probe and the oracle read them as a chart's mark labels.
    const labels = described.labels[li] ?? new Map<number, string>();
    let labelledHere = 0;
    // A symbol's label goes below it unless the worksheet centres it; an area's is on the area.
    const below = layer.kind === 'symbol' && desc.labelPosition !== 'mark';
    const colorUse = layer.color === undefined || typeof layer.color === 'string' ? undefined : isUse(layer.color) ? layer.color : layer.color.use;
    const colorField = colorUse?.field.name;
    const sizeField = layer.kind === 'symbol' && layer.size !== undefined && typeof layer.size !== 'number' ? layer.size.field.name : undefined;
    // The scale a layer's channel resolves to: shared on a map of one layer, the unit's own on several.
    const scaleOf = (channel: string): string => (several ? `${unit}_${channel}` : channel);
    for (const row of layerRows) {
      const index = row[MAP_ROW] as number;
      const text = labels.get(index);
      let y = lat === undefined ? null : row[lat];
      let x = lon === undefined ? null : row[lon];
      // A territory with no coordinates of its own is labelled at its joined outline's centroid,
      // where Tableau places it (`docs/spikes/maps.md`, "Geometry gathered above its role").
      const shape = row[SHAPE] as MapFeature | undefined;
      if ((typeof x !== 'number' || typeof y !== 'number') && layer.kind === 'filled' && shape?.id.includes(AREA_SEPARATOR)) {
        const centre = ringsCentroid(joinedRings([shape.geometry]));
        if (centre) [x, y] = centre;
      }
      if (text === undefined || typeof x !== 'number' || typeof y !== 'number' || !Number.isFinite(x) || !Number.isFinite(y)) continue;
      labelled.push({
        [LABEL_LON]: x,
        [LABEL_LAT]: y,
        [LABEL_TEXT]: text,
        [MAP_ROW]: index,
        ...(colorField === undefined ? {} : { [LABEL_COLOR]: row[colorField] ?? null }),
        ...(sizeField === undefined ? {} : { [LABEL_SIZE]: row[sizeField] ?? null }),
        ...tag,
      });
      labelledHere += 1;
    }
    if (labelledHere > 0 && layer.labelStyle?.visible !== false) {
      labelUnits.push({
        name: `${unit}_label`,
        data: { name: 'rfm_map_labels' },
        ...own,
        mark: {
          type: 'text',
          lineBreak: '\n',
          fontSize: layer.labelStyle?.fontSize === undefined ? 11 : layer.labelStyle.fontSize * PT_TO_PX,
          ...(layer.labelStyle?.fontWeight ? { fontWeight: layer.labelStyle.fontWeight } : {}),
          align: 'center',
          ...(below ? { baseline: 'top', dy: belowOffset(layer, sizeField === undefined ? null : scaleOf('size')) } : { baseline: 'middle' }),
        },
        encoding: {
          longitude: { field: LABEL_LON, type: 'quantitative' },
          latitude: { field: LABEL_LAT, type: 'quantitative' },
          text: { field: LABEL_TEXT, type: 'nominal' },
          color:
            layer.kind === 'text'
              ? textColor(layer, layerRows, desc.labelInk ?? LABEL_DARK)
              : labelColor(layer, below, colorField === undefined ? null : scaleOf('color'), desc.labelInk ?? LABEL_DARK),
          opacity: selectableOpacity(1),
        },
      });
    }
  });
  omissions?.sort((a, b) => a.layer - b.layer || a.row - b.row);
  data['rfm_map_rows'] = drawn;
  if (labelUnits.length > 0) data['rfm_map_labels'] = labelled;
  const layers = [...units, ...labelUnits];
  // Tableau shows a saved view's fixed axes exactly: the limiting side spans them edge to edge.
  const margin = desc.extent ? 0 : Math.round(Math.min(width, height) * MARGIN) + symbolPad(mapLayers(desc));
  const fit = fitTarget(desc, points, features, lines);
  const centre = wrapCentre(desc, points, [...features, ...lines]);
  // The land and the marks share this frame, so the two views project alike and lie on each other.
  const frame: Record<string, unknown> = {
    $schema: 'https://vega.github.io/schema/vega-lite/v6.json',
    width: Math.max(10, width - 2 * margin),
    height: Math.max(10, height - 2 * margin),
    padding: margin,
    autosize: { type: 'none' },
    background: null,
    config: { view: { stroke: null } },
    projection: { type: 'mercator', ...(centre === null ? {} : { rotate: [-centre, 0, 0] }), ...(fit === null ? {} : { fit }) },
  };
  const land = desc.background ? landView(desc, desc.background, frame, viewSpan(desc, points, [...features, ...lines])) : null;
  return {
    spec: {
      ...frame,
      params: [{ name: SELECTED_SIGNAL, value: [] }],
      layer: layers,
      // Each layer has its own colour and size, as each marks card of Tableau's map has its own legend.
      ...(several ? { resolve: { scale: { color: 'independent', size: 'independent' } } } : {}),
    },
    data,
    land,
    placed: drawn.length,
    unplaced: owned.size - placed.size,
    structure: described.structure,
    tooltip: described.tooltips[0] ?? null,
    tooltips: described.tooltips,
    streetScale: desc.streets === true && (desc.extent !== undefined || features.length === 0) && (fitSpan(desc, points) ?? Infinity) < STREET_SPAN,
    judgedByLabel: { marks: judged, row: MAP_ROW },
  };
}
