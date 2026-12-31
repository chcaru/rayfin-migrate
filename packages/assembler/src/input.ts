// The assembly input (`rfm_ir::app::AppInput`, version 23), as far as the assembler reads it. The JSON
// Schema snapshot in `crates/ir/tests/snapshots/app_schema__app_input.snap` is the full contract; the
// plans it embeds are carried through untyped except for the parts read here.

/** Version of the assembly input this assembler reads. */
export const APP_INPUT_VERSION = 23;

export interface AppInput {
  readonly version: number;
  readonly workbook: string;
  readonly app: AppIdentity;
  /** The workbook's locale (`en_GB`); absent, `en_US`. */
  readonly locale?: string;
  readonly dashboards: readonly DashboardModule[];
  readonly sheets: readonly SheetModule[];
  /** The inputs the query modules read: parameters (`state/parameters.ts`), the clock (the kit's), filters (`state/filters.ts`). */
  readonly inputs?: readonly AppParameter[];
  /** The workbook's filter and parameter actions as the drawn charts answer them (`state/actions.ts`). */
  readonly actions?: readonly AppAction[];
  /** Each chart whose selection the actions read: its `onSelect` in `state/actions.ts`. */
  readonly selections?: readonly AppSelection[];
  readonly queries: readonly QueryModule[];
  /** The queries that list the members of filter controls. */
  readonly domains?: readonly AppDomain[];
  /** Queries that answer several sheets of one dashboard together. */
  readonly fused?: readonly AppFusedQuery[];
  /** What each dashboard sends together: the app's default path to the model. */
  readonly requests?: readonly AppRequest[];
  readonly scales?: readonly ScaleModule[];
  readonly assets?: readonly AppAsset[];
  readonly fixtures?: readonly Fixture[];
  readonly diagnostics: readonly Diagnostic[];
}

export interface AppIdentity {
  readonly title: string;
  readonly package: string;
  readonly connector: string;
  readonly envPrefix: string;
}

export interface Diagnostic {
  readonly code: string;
  readonly severity: string;
  readonly support?: string;
  readonly node?: string;
  readonly message: string;
}

export interface Rect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface Edges {
  readonly top: number;
  readonly right: number;
  readonly bottom: number;
  readonly left: number;
}

export interface Border {
  readonly style: string;
  readonly width: number;
  readonly color?: string;
}

export interface DashboardModule {
  readonly id: string;
  readonly name: string;
  readonly component: string;
  readonly file: string;
  readonly domId: string;
  /** The layout plan, including whether the page is a dashboard or a worksheet's own tab. */
  readonly plan?: { readonly page?: 'worksheet'; readonly size: { readonly width: number; readonly height: number } };
  readonly page?: PageSpec;
  readonly zones: readonly ZoneModule[];
  readonly toggles?: readonly ToggleState[];
  /** Selectable chart DOM IDs that share an unplanned on-select filter action. */
  readonly coSources?: readonly (readonly string[])[];
  readonly omissions?: readonly Blocker[];
}

/** What a page is and the size it draws at, without a layout plan. */
export interface PageSpec {
  readonly kind?: 'dashboard' | 'worksheet';
  readonly size: { readonly width: number; readonly height: number };
}

/** A page has neither or both of the permitted sources of its kind and size. */
export class PageShapeError extends Error {
  constructor(page: string, both: boolean) {
    super(`page ${JSON.stringify(page)} has ${both ? 'both a layout plan and a page descriptor' : 'neither a layout plan nor a page descriptor'}`);
    this.name = 'PageShapeError';
  }
}

/** Whether a page is a worksheet's own tab rather than a dashboard. */
export function isTab(page: DashboardModule): boolean {
  return pageSpec(page).kind === 'worksheet';
}

/** The page's kind and size, from exactly one of its plan and its page descriptor. */
export function pageSpec(dashboard: DashboardModule): Required<PageSpec> {
  const plan = dashboard.plan ?? undefined;
  const page = dashboard.page ?? undefined;
  if (plan !== undefined && page === undefined) return { kind: plan.page ?? 'dashboard', size: plan.size };
  if (page !== undefined && plan === undefined) return { kind: page.kind ?? 'dashboard', size: page.size };
  throw new PageShapeError(dashboard.name, plan !== undefined);
}

/** Whether some zones are shown: the page's own state, switched by a button, or a test of a parameter's value. */
export interface ToggleState {
  readonly name: string;
  readonly button?: string;
  /** The parameter's key in the app's inputs, and the values that show the zones. */
  readonly follows?: { readonly input: string; readonly values: readonly Literal[] };
  readonly initiallyShown: boolean;
}

export interface ZoneModule {
  readonly zone: string;
  readonly zoneId?: number;
  readonly domId: string;
  readonly rect: Rect;
  readonly frame: ZoneFrame;
  readonly content: ZoneRender;
  /** The toggle state that shows the zone; absent: always drawn. */
  readonly shownBy?: string;
}

export interface ZoneFrame {
  readonly margin: Edges;
  readonly border?: Border;
  readonly padding: Edges;
  readonly background?: string;
}

export type ZoneRender =
  | { readonly kind: 'frame' }
  /** `untitled`: the zone hides the title the sheet draws, which another zone shows. `standard`: the zone places the sheet with Tableau's Standard fit, and its columns of one discrete field take Tableau's fixed width. */
  | { readonly kind: 'sheet'; readonly sheet: string; readonly untitled?: boolean; readonly standard?: boolean }
  | { readonly kind: 'text'; readonly paragraphs: readonly Paragraph[] }
  | { readonly kind: 'image'; readonly asset: string; readonly fit: 'fit' | 'stretch' | 'none'; readonly center: boolean }
  | { readonly kind: 'legend'; readonly channel: 'color' | 'size' | 'shape'; readonly scale: string; readonly untitled?: boolean; readonly title?: readonly Paragraph[] }
  | { readonly kind: 'fieldLegend'; readonly channel: 'size' | 'shape'; readonly sheet: string; readonly field: string; readonly untitled?: boolean; readonly title?: readonly Paragraph[] }
  | { readonly kind: 'navigationButton'; readonly dashboard: string; readonly face: ButtonFace }
  | { readonly kind: 'showHideButton'; readonly toggle: string; readonly whenShown: ButtonFace; readonly whenHidden: ButtonFace }
  | { readonly kind: 'parameterControl'; readonly input: string; readonly mode: ControlMode; readonly aliases?: readonly ValueAlias[]; readonly title?: string; readonly untitled?: boolean }
  | {
      readonly kind: 'filterControl';
      readonly input?: string;
      readonly tableauId?: string;
      readonly title: string;
      readonly mode: ControlMode;
      readonly multiple: boolean;
      readonly shown: FilterShown;
      readonly untitled?: boolean;
      /** Whether the workbook offers member search on this filter control. */
      readonly search: boolean;
      readonly domain?: string;
      readonly measures?: readonly { readonly id: string; readonly label: string }[];
    }
  | { readonly kind: 'placeholder'; readonly construct: Construct; readonly label: string };

export type ControlMode = 'dropdown' | 'list' | 'slider' | 'typeIn';

/** A label Tableau shows for a parameter's value. */
export interface ValueAlias {
  readonly value: Literal;
  readonly label: string;
}

/** What a filter control shows selected in the workbook's saved state. */
export type FilterShown =
  | { readonly kind: 'all' }
  | { readonly kind: 'members'; readonly members: readonly string[]; readonly exclude?: boolean }
  | { readonly kind: 'range'; readonly min?: string; readonly max?: string };

export interface ButtonFace {
  readonly caption?: Run;
  /** The image's file name in `assets`. */
  readonly image?: string;
  readonly tooltip?: string;
}

export interface Paragraph {
  readonly align?: 'left' | 'center' | 'right';
  readonly runs?: readonly Run[];
}

export interface Run {
  readonly text: string;
  readonly bold?: boolean;
  readonly italic?: boolean;
  readonly underline?: boolean;
  readonly fontFamily?: string;
  readonly fontSize?: number;
  readonly color?: string;
  /** The parameter whose current value the run shows, a key of `inputs`; `text` is its saved value. */
  readonly input?: string;
  /** The query field whose value across the sheet's rows the run shows (a worksheet's title). */
  readonly field?: string;
  readonly aliases?: readonly ValueAlias[];
}

export type Construct =
  | 'mark'
  | 'layout'
  | 'measureValues'
  | 'shelves'
  | 'channel'
  | 'scheme'
  | 'colorCombination'
  | 'referenceLine'
  | 'sheet'
  | 'filterControl'
  | 'filterControlDomain'
  | 'parameterControl'
  | 'legend'
  | 'dashboardObject'
  | 'image'
  | 'totals'
  | 'markBudget'
  | 'mapLayer'
  | 'actions'
  | 'zoneVisibility';

export interface SheetModule {
  readonly id: string;
  readonly name: string;
  readonly component: string;
  readonly file: string;
  readonly domId: string;
  readonly query: string;
  readonly plan?: unknown;
  readonly chart?: ChartSpec;
  readonly blockers?: readonly Blocker[];
  /** What the sheet leaves out while drawing the rest. */
  readonly omissions?: readonly Blocker[];
  /** Its rows scroll as Tableau scrolls a table. */
  readonly scrollsRows?: boolean;
  /** The workbook's row height in pixels for a scrolling table. */
  readonly rowHeight?: number;
  /** The grand totals it draws, each with its own query. */
  readonly totals?: readonly SheetTotal[];
}

/** A grand total a sheet draws: the sheet's query less the fields it totals across. */
export interface SheetTotal {
  readonly kind: 'rows' | 'columns' | 'both';
  /** The keys of the sheet's fields it totals across, outermost first. */
  readonly across: readonly string[];
  /** The header text it is written under. */
  readonly label: string;
  readonly query: QueryModule;
}

export interface Blocker {
  readonly construct: Construct;
  readonly detail: string;
}

export interface ChartSpec {
  readonly title?: readonly Paragraph[];
  readonly rows?: readonly ShelfItem[];
  readonly columns?: readonly ShelfItem[];
  readonly layers: readonly LayerSpec[];
  readonly axes?: readonly AxisSpec[];
  readonly headers?: readonly HeaderSpec[];
  readonly references?: readonly ReferenceSpec[];
  readonly dividers?: readonly DividerSpec[];
  readonly measureValues?: MeasureValuesSpec;
  readonly grain?: string;
  /** The fill behind the table: a CSS colour, `transparent` for Tableau's "None". */
  readonly background?: string;
  /** A 1 px line round each pane, a CSS colour (Tableau's clean theme). */
  readonly paneBorder?: string;
  /** Experimental: a geographic map, drawn by the library's `MapChart` (the maps switch). */
  readonly map?: MapSpec;
}

/** A geographic map: the query fields that place its marks and the bundled outlines it draws. */
export interface MapSpec {
  /** `line`: each row's spatial value (`geometry`) stroked, a line the data's coordinates build. */
  readonly kind: 'symbol' | 'filled' | 'line' | 'text' | 'path';
  readonly location?: string;
  readonly latitude?: string;
  readonly longitude?: string;
  /** Tableau's generated geometry: reported to the probe, not drawn from; a `line` map's lines are drawn from it. */
  readonly geometry?: string;
  readonly area?: string;
  /** Outline files under the library's `geo` folder (`countries.json`, `regions/840.json`). */
  readonly areas?: readonly string[];
  readonly background?: string;
  /** West, south, east, north, in degrees. */
  readonly extent?: readonly [number, number, number, number];
  /** Outline files loaded on demand, by the country prefix of an area id (`US` → `regions/840.json`). */
  readonly regions?: Readonly<Record<string, readonly string[]>>;
  /** Tableau's view shows streets at city scale, which the app does not draw. */
  readonly streets?: boolean;
  /** Bundled data the map may be placed by whose licence requires a credit in the map's corner. */
  readonly credits?: readonly MapCredit[];
  /**
   * A layer per chart layer, in the chart's order, when the map draws several (or its query returns
   * several grains): each places its marks by its own fields, and the map's own are its finest's.
   */
  readonly layers?: readonly MapLayerSpec[];
  /** Tableau's background map, drawn from the bundled outlines; absent: `background` in the library's default look. */
  readonly basemap?: MapBasemapSpec;
  /** The view's coordinate on a dual axis, which the probe lists twice as Tableau's description does. */
  readonly dualAxis?: { readonly shelf: 'rows' | 'columns'; readonly synchronized: boolean };
  /** On the author's coordinates: Tableau frames the map's pane with a 1 px grey line. */
  readonly framed?: boolean;
  /** The worksheet centres its labels vertically: a symbol's label is drawn on the mark, not below it. */
  readonly labelsOnMarks?: boolean;
  /** The worksheet's text colour, when not black: Tableau's automatic labels use it where they would be black. */
  readonly labelInk?: string;
  /** The line round a filled map's areas the worksheet sets: its colour, or `none` with the border off. Absent: the library's automatic grey. */
  readonly outline?: string;
  /** The worksheet writes its marks fully opaque, which a layer's opacity does not say apart from none written (the library draws areas at 80% by default). */
  readonly opaque?: boolean;
  /** The halo round a symbol map's marks over its background map: its colour. Absent: none. */
  readonly halo?: string;
  /** Tableau's mark size slider for a symbol map's marks, as the worksheet writes it. Absent: none written. */
  readonly markSize?: number;
  /** The shape of the symbols, where not a circle: `none` draws nothing but keeps labels and tooltips. */
  readonly shape?: 'none';
}

/** A map's basemap: its style, washout, water and the border line files under the library's `geo` folder. */
export interface MapBasemapSpec {
  readonly style: 'light' | 'normal' | 'dark' | 'streets';
  readonly washout?: number;
  readonly water: boolean;
  /** `borders.json` (between countries), `borders/840.json` (between a country's regions). */
  readonly borders?: readonly string[];
}

/** Bundled data a map may be placed by whose licence requires a credit: GeoNames (CC BY 4.0). */
export type MapCredit = 'geonames';

/** How one layer of a map places its marks; its color, size and tooltip are its chart layer's. */
export interface MapLayerSpec {
  readonly kind: 'symbol' | 'filled' | 'line' | 'text' | 'path';
  readonly location?: string;
  readonly geometry?: string;
  readonly area?: string;
  readonly areas?: readonly string[];
  /** As {@link MapSpec.outline}. */
  readonly outline?: string;
  /** The worksheet writes its marks fully opaque, which a layer's opacity does not say apart from none written (the library draws areas at 80% by default). */
  readonly opaque?: boolean;
  /** As {@link MapSpec.halo}. */
  readonly halo?: string;
  /** As {@link MapSpec.markSize}. */
  readonly markSize?: number;
  /** The shape of the symbols, where not a circle: `none` draws nothing but keeps labels and tooltips. */
  readonly shape?: 'none';
}

export interface MeasureValuesSpec {
  readonly names: string;
  /** Absent for Measure Names without Measure Values: each layer's marks named by its measure. */
  readonly values?: string;
  readonly members: readonly MeasureMemberSpec[];
}

export interface MeasureMemberSpec {
  readonly key: string;
  readonly instance: string;
  readonly title: string;
  readonly tableauFormat?: string;
}

export type ReferenceScope = 'table' | 'pane' | 'cell';

export type ReferenceSpec =
  | { readonly kind: 'line'; readonly axis: string; readonly scope: ReferenceScope; readonly value: ReferenceValueSpec; readonly line?: LineStyleSpec; readonly plan: string }
  | {
      readonly kind: 'band';
      readonly axis: string;
      readonly scope: ReferenceScope;
      readonly from: ReferenceValueSpec;
      readonly to: ReferenceValueSpec;
      readonly fill?: string;
      readonly fillOpacity?: number;
      readonly edges?: LineStyleSpec;
      readonly plan: readonly [string, string];
    };

export type ReferenceValueSpec =
  | { readonly kind: 'constant'; readonly value: number }
  | { readonly kind: 'aggregate'; readonly function: 'average' | 'median' | 'minimum' | 'maximum' | 'sum'; readonly field: string }
  | { readonly kind: 'parameter'; readonly input: string };

export interface LineStyleSpec {
  readonly color?: string;
  readonly opacity?: number;
  readonly width?: number;
  readonly pattern?: 'solid' | 'dashed' | 'dotted';
}

export interface FieldUseSpec {
  readonly field: string;
  readonly continuous: boolean;
}

/** The style of a piece of mark text; absent properties take the base style. */
export interface MarkTextStyle {
  readonly bold?: boolean;
  readonly italic?: boolean;
  readonly underline?: boolean;
  readonly fontFamily?: string;
  /** In points. */
  readonly fontSize?: number;
  readonly color?: string;
  readonly align?: 'left' | 'center' | 'right';
}

/**
 * Literal text, a field's value for the mark, or a parameter's current value as its control shows
 * it; with its style where the app draws one (tooltips).
 */
export type MarkTextPart =
  | { readonly kind: 'text'; readonly text: string; readonly style?: MarkTextStyle }
  | ({
      readonly kind: 'field';
      /** The format the text writes it in, as Tableau writes formats, when not the field's own (a tooltip's cell format). */
      readonly format?: string;
      readonly style?: MarkTextStyle;
    } & FieldUseSpec)
  | { readonly kind: 'parameter'; readonly input: string; readonly aliases?: readonly ValueAlias[]; readonly style?: MarkTextStyle };

export type ShelfItem =
  | { readonly kind: 'discrete'; readonly field: string }
  | { readonly kind: 'continuous'; readonly field: string }
  | { readonly kind: 'dualAxis'; readonly primary: string; readonly secondary: string; readonly synchronized: boolean };

export interface LayerSpec {
  readonly planLayer: number;
  readonly mark: string;
  readonly measure?: string;
  readonly color?: ColorSpec;
  readonly size?: FieldUseSpec;
  readonly shape?: FieldUseSpec;
  readonly label?: readonly FieldUseSpec[];
  readonly labelsHidden?: boolean;
  readonly labelText?: readonly MarkTextPart[];
  /** The colour labels are drawn in, when the workbook sets one. */
  readonly labelColor?: string;
  readonly labelFontSize?: number;
  readonly labelFontFamily?: string;
  readonly labelBold?: boolean;
  /** Which marks a shown label is drawn on; absent where every mark is labelled. */
  readonly labelMarks?: LabelMarksSpec;
  /** The side of a circle or shape its label stands on; absent for the library's own place. */
  readonly labelSide?: 'left' | 'center' | 'right';
  readonly tooltip?: readonly FieldUseSpec[];
  readonly tooltipText?: readonly MarkTextPart[];
  readonly detail?: readonly FieldUseSpec[];
  readonly path?: FieldUseSpec;
  readonly angle?: FieldUseSpec;
  readonly stack?: 'on' | 'off';
  readonly opacity?: number;
  /** The marks are one custom image with no visible pixel: nothing is painted for them. */
  readonly blankShape?: boolean;
  readonly grain?: number;
  /** A line's width in pixels, from Tableau's mark size. */
  readonly lineWidth?: number;
  /** The share of its band a bar or a Gantt tick fills, or a circle's diameter as a share of its band, from Tableau's mark size. */
  readonly band?: number;
  /** A pie's diameter as a share of its cell's shorter side, from Tableau's mark size. */
  readonly pieDiameter?: number;
  /** A line draws a marker at each point. */
  readonly markers?: boolean;
  /** The colour of a border round each mark. */
  readonly border?: string;
}

export type LabelMarksSpec =
  | { readonly mode: 'lineEnds'; readonly first: boolean; readonly last: boolean }
  | {
      readonly mode: 'range';
      readonly min: boolean;
      readonly max: boolean;
      readonly scope: 'pane' | 'cell' | 'table';
      readonly field?: FieldUseSpec;
    };

export type ColorSpec =
  | { readonly kind: 'fixed'; readonly color: string }
  | { readonly kind: 'field'; readonly field: string; readonly continuous: boolean }
  | { readonly kind: 'categorical'; readonly scale: string }
  | { readonly kind: 'ramp'; readonly scale: string };

export interface AxisSpec {
  readonly field: string;
  readonly title?: string;
  readonly untitled?: boolean;
  readonly hidden?: boolean;
  readonly min?: AxisBound;
  readonly max?: AxisBound;
  readonly excludeZero?: boolean;
  readonly independent?: boolean;
  readonly reversed?: boolean;
  readonly log?: boolean;
  readonly ticks?: AxisTicks;
  /** The axis's thickness in pixels across its length, title included, where the worksheet stores one. */
  readonly size?: number;
}

/** An axis's major ticks as the worksheet sets them: none, or one every `step` (`unit`s on a date axis). */
export type AxisTicks =
  | { readonly kind: 'none' }
  | { readonly kind: 'fixed'; readonly step: number; readonly origin?: AxisBound; readonly unit?: 'year' | 'quarter' | 'month' | 'week' | 'day' };

export type AxisBound = { readonly kind: 'number'; readonly value: number } | { readonly kind: 'date'; readonly value: string };

export interface HeaderSpec {
  readonly field: string;
  readonly hidden?: boolean;
  readonly order?: readonly Member[];
  /** Members drawn after those the order does not list (Tableau's "all others" placed before them). */
  readonly orderLast?: readonly Member[];
  /** An order the library computes from the rows; never set together with `order`. */
  readonly sort?: HeaderSort;
  /** The height in pixels the worksheet stores for a column header's band. */
  readonly height?: number;
  /** The width in pixels the worksheet stores for a row header's band. */
  readonly width?: number;
}

/** A header's member order computed from the rows: by the members, or by a field's value per member. */
export type HeaderSort =
  | { readonly by: 'member'; readonly direction: SortDirection }
  | {
      readonly by: 'field';
      readonly field: string;
      /** Absent: the sum of a member's rows. */
      readonly aggregate?: 'min' | 'max';
      readonly direction: SortDirection;
      /** Within each member of the headers before it on its shelf. */
      readonly nested?: boolean;
      /** How members with equal values are ordered among themselves; absent: ascending. */
      readonly ties?: SortDirection;
    };

export type SortDirection = 'ascending' | 'descending';

/** The rules a shelf draws between its header cells, at a header level, and at the pane's edges. */
export interface DividerSpec {
  readonly shelf: 'rows' | 'columns';
  readonly level: number;
  readonly edges: 'both' | 'start' | 'end' | 'none';
  readonly color?: string;
  readonly pattern?: 'dashed' | 'dotted';
}

/** A member value as JSON: dates are ISO 8601 strings. */
export type Member = string | number | boolean | null;

export interface ScaleModule {
  readonly name: string;
  readonly file: string;
  readonly sheet: string;
  readonly query: string;
  readonly field: string;
  readonly members?: readonly Member[];
  readonly assign?: Readonly<Record<string, string>>;
  readonly palette?: readonly string[];
  readonly ramp?: Ramp;
  /** Set when the scale colors each combination of several fields: their keys, in order; `field` is the first. */
  readonly combination?: readonly string[];
  /** The legend's title, when the workbook renames it; else the field's. */
  readonly title?: string;
}

/** A continuous color ramp as the workbook defines it. */
export interface Ramp {
  readonly diverging: boolean;
  /** Absent: the library's default ramp. */
  readonly colors?: readonly string[];
  readonly min?: number;
  readonly max?: number;
  readonly center?: number;
  /** Tableau's "Use Full Color Range": each side of the center spans its own distance to its end. */
  readonly fullRange?: boolean;
  readonly steps?: number;
}

export interface QueryModule {
  readonly name: string;
  readonly export: string;
  readonly sheet: string;
  readonly fields: readonly QueryField[];
  /** The query in the workbook's saved state. */
  readonly dax?: string;
  /** The query in every state of the inputs it reads, when it reads any. */
  readonly module?: AppQueryModule;
  /** For a worksheet the data path blocked: what finishing it by hand needs (Markdown), written as `queries/<name>.remainder.md`. */
  readonly remainder?: string;
}

/**
 * The query that lists the members of a filter control: its one field (`member`) is the filtered
 * column; its rows may repeat a member.
 */
export interface AppDomain {
  /** The filter whose members it lists, a key of `inputs`. */
  readonly input: string;
  /** Which values the control lists, as the workbook says. */
  readonly domain?: 'database' | 'relevant' | 'context';
  /** How the data plan formed the query. */
  readonly form: 'database' | 'rows' | 'marks';
  readonly query: QueryModule;
}

/** A value's type. */
export type ScalarType = 'string' | 'integer' | 'real' | 'boolean' | 'date' | 'dateTime';

/**
 * A typed value, as the planner writes it: an integer beyond 2^53 is a `bigint` (see
 * {@link parseAppInput}); a real is its text in the plan's one form.
 */
export type Literal =
  | { readonly kind: 'null' }
  | { readonly kind: 'boolean'; readonly value: boolean }
  | { readonly kind: 'integer'; readonly value: number | bigint }
  | { readonly kind: 'real'; readonly value: string }
  | { readonly kind: 'string'; readonly value: string }
  | { readonly kind: 'date'; readonly value: string }
  | { readonly kind: 'dateTime'; readonly value: string };

export type ParameterDomain =
  | { readonly kind: 'any' }
  | { readonly kind: 'list'; readonly values: readonly Literal[] }
  | { readonly kind: 'range'; readonly min?: Literal; readonly max?: Literal; readonly step?: Literal };

/** An input of the data plan (`rfm_ir::plan::PlanInput`): a parameter, a reading of the clock, or a filter a viewer changes. */
export type PlanInput = ParameterInput | ClockInput | FilterInput;

/** A filter's state, as the plan writes it (`rfm_ir::plan::FilterPredicate`, the kinds a filter input takes). */
export type FilterPredicate =
  | { readonly kind: 'all' }
  | { readonly kind: 'empty' }
  | { readonly kind: 'in'; readonly values: readonly Literal[] }
  | { readonly kind: 'notIn'; readonly values: readonly Literal[] }
  | { readonly kind: 'range'; readonly min?: Literal; readonly max?: Literal; readonly keepNull?: boolean }
  | { readonly kind: 'tuples'; readonly rows: readonly (readonly Literal[])[] };

export type FilterShape = 'members' | 'tuples' | 'range' | 'measureRange';

/** A filter a viewer changes: a filter control (shared by its filter group's sheets) or the filter actions targeting one sheet. `state/filters.ts`. */
export interface FilterInput {
  readonly kind: 'filter';
  readonly id: string;
  readonly caption: string;
  readonly shape: FilterShape;
  /** One per column of a `tuples` shape, one otherwise. */
  readonly valueTypes: readonly ScalarType[];
  readonly source:
    | { readonly kind: 'control'; readonly group?: string; readonly filters: readonly string[]; readonly worksheets: readonly string[] }
    | { readonly kind: 'action'; readonly actions: readonly string[]; readonly worksheet: string };
  readonly default: FilterPredicate;
}

/** A parameter's value: `state/parameters.ts`. */
export interface ParameterInput {
  readonly kind: 'parameter';
  readonly id: string;
  readonly parameter: string;
  readonly caption: string;
  readonly valueType: ScalarType;
  readonly domain: ParameterDomain;
  readonly default: Literal;
  /** What the workbook does not hold of the domain or the value, and what the plan wrote instead (the plan's `Unread`); absent when both are read. */
  readonly unread?: readonly UnreadNote[];
}

/** A note of what a parameter's saved document does not hold: `parameter:fieldDomain`, `parameter:emptyList`, `parameter:fieldDefault`, `parameter:default`. */
export interface UnreadNote {
  readonly construct: string;
  /** The field Tableau reads it from when the workbook opens. */
  readonly field?: string;
  readonly message: string;
}

/** A reading of the clock (`clock:TODAY`, a date; `clock:NOW`, a date-time), which the app reads itself: the kit's `clock`. */
export interface ClockInput {
  readonly kind: 'clock';
  readonly id: string;
  readonly valueType: 'date' | 'dateTime';
  /** The reading the plan was made under; the fixture build pins the clock to it. */
  readonly default: Literal;
  readonly expiry: 'midnight' | 'everyQuery';
  readonly timeZone: string;
}

/** An input of the app under the key `state/parameters.ts` or `state/filters.ts` declares it with (for the clock, `today` or `now`). */
export interface AppParameter {
  readonly key: string;
  readonly input: PlanInput;
  readonly tableauFormat?: string;
  /** For a parameter the workbook opens on a field's value: the query the app reads it with at load, or why it has none. */
  readonly opening?: AppOpening;
}

/** A parameter's opening on a field's value (`rfm_ir::app::AppOpening`). */
export type AppOpening =
  | { readonly kind: 'query'; readonly query: string; readonly dax: string; readonly column: string }
  | { readonly kind: 'refused'; readonly reason: string };

/** What clearing a selection does to a filter action's target. */
export type ActionClearing = 'keepFiltered' | 'showAll' | 'excludeAll';

/** What one pane of a filter action's source carries of its fields: field keys of the sheet's query, or the captions of those it does not carry; `noDimension` when it has no dimension at all. */
export interface AppActionPane {
  readonly pane: number;
  readonly fields?: readonly string[];
  readonly absent?: readonly string[];
  readonly noDimension?: boolean;
}

/** A workbook action as the app answers it on its drawn source charts (`rfm_ir::app::AppAction`). */
export type AppAction =
  | {
      readonly kind: 'filter';
      readonly id: string;
      readonly caption: string;
      readonly export: string;
      readonly sources: readonly { readonly sheet: string; readonly panes?: readonly AppActionPane[] }[];
      readonly targets: readonly {
        readonly filter: string;
        readonly clearing: ActionClearing;
        readonly target: string;
        readonly fields: readonly string[];
        readonly unserved?: boolean;
        readonly sources?: readonly string[];
      }[];
    }
  | {
      readonly kind: 'parameter';
      readonly id: string;
      readonly caption: string;
      readonly export: string;
      readonly sources: readonly {
        readonly sheet: string;
        readonly field: string;
        /** The other parameter actions this one is wired for on the sheet (`parameterDuplicate`). */
        readonly standsFor?: readonly string[];
      }[];
      readonly parameter: string;
      readonly combine: 'attr' | 'sum' | 'min' | 'max' | 'count';
      readonly clearing: { readonly kind: 'keep' } | { readonly kind: 'assign'; readonly value: Literal };
    }
  | {
      readonly kind: 'refused';
      readonly id: string;
      readonly caption: string;
      readonly export: string;
      readonly sources: readonly string[];
      readonly construct: string;
      readonly reason: string;
    }
  | {
      readonly kind: 'highlight';
      readonly id: string;
      readonly caption: string;
      readonly export: string;
      readonly fields: readonly string[];
      readonly sources: readonly { readonly sheet: string; readonly panes?: readonly AppActionPane[] }[];
      readonly targets: readonly { readonly sheet: string; readonly fields: readonly (string | null)[] }[];
    };

/** A chart whose selection the actions read (`rfm_ir::app::AppSelection`). */
export interface AppSelection {
  readonly sheet: string;
  readonly export: string;
  /** The pane each layer of the chart draws, by layer. */
  readonly layerPanes: readonly number[];
  /** The actions it applies, by export. */
  readonly actions: readonly string[];
  /** The selection ends with the click: an action filters the clicked mark away. */
  readonly once?: boolean;
}

export type CompareOp = 'eq' | 'ne' | 'lt' | 'le' | 'gt' | 'ge';

export type InputTest =
  | { readonly kind: 'oneOf'; readonly input: string; readonly values: readonly Literal[] }
  | {
      readonly kind: 'compare';
      readonly input: string;
      readonly op: CompareOp;
      readonly value: Literal;
      readonly outcome: 'true' | 'false' | 'undecided';
    }
  /** Whether a filter's state keeps every row. */
  | { readonly kind: 'keepsAll'; readonly input: string; readonly outcome: boolean }
  /** Whether a filter's state holds a null member. */
  | { readonly kind: 'hasNull'; readonly input: string; readonly outcome: boolean }
  /** Whether a Measure Names input selects no known member. */
  | { readonly kind: 'isEmpty'; readonly input: string; readonly members: readonly string[]; readonly outcome: boolean };

/** How a slot writes its input's value: a literal (a parameter, the clock), or a filter's state as one of the filter forms. */
export type SlotForm =
  | { readonly kind: 'literal' }
  | { readonly kind: 'members'; readonly column: string }
  | { readonly kind: 'tuples'; readonly columns: readonly string[] }
  | { readonly kind: 'range'; readonly column: string; readonly rank?: { readonly column: string; readonly table: string } }
  | { readonly kind: 'measureRange'; readonly column: string }
  | { readonly kind: 'memberCondition'; readonly column: string; readonly members: readonly string[] }
  | { readonly kind: 'rankEnds'; readonly column: string; readonly rank: { readonly column: string; readonly table: string } };

/** A case of a variant: it applies when every test holds. */
export interface VariantCase {
  readonly tests: readonly InputTest[];
}

export type TemplateSegment =
  | { readonly kind: 'text'; readonly text: string }
  | { readonly kind: 'slot'; readonly input: string; readonly form: SlotForm }
  | { readonly kind: 'optional'; readonly when: readonly InputTest[]; readonly segments: readonly TemplateSegment[] };

export interface QueryTemplate {
  readonly segments: readonly TemplateSegment[];
}

/** A query module that reads inputs (`rfm_ir::app::AppQueryModule`): for a state, the first variant whose case holds applies. */
export interface AppQueryModule {
  readonly status: 'complete' | 'partial';
  readonly inputs: readonly { readonly input: string; readonly effect: 'literal' | 'column' | 'shape' }[];
  readonly variants: readonly AppVariant[];
}

export type AppVariant =
  | {
      readonly status: 'served';
      /** Any of these cases; absent for every state. */
      readonly when?: readonly VariantCase[];
      readonly template: QueryTemplate;
      /** Result columns by field key, where they are not the field's `column`. */
      readonly columns?: Readonly<Record<string, string>>;
    }
  | { readonly status: 'empty'; readonly when?: readonly VariantCase[] }
  | {
      readonly status: 'unserved';
      /** The case; absent for every state no earlier variant serves. */
      readonly when?: VariantCase;
      readonly check: string;
      readonly constructs: readonly string[];
    };

/** A fused query module (`rfm_ir::app::AppFusedQuery`): one query that answers several sheets of a dashboard. */
export interface AppFusedQuery {
  readonly name: string;
  readonly export: string;
  readonly dashboard: string;
  /** Its members' query modules, in the plan's order. */
  readonly members: readonly string[];
  readonly inputs?: readonly { readonly input: string; readonly effect: 'literal' | 'column' | 'shape' }[];
  readonly variants: readonly AppFusedVariant[];
}

export type AppFusedVariant =
  | {
      readonly status: 'fused';
      /** Any of these cases; absent for every state. */
      readonly when?: readonly VariantCase[];
      readonly template: QueryTemplate;
      readonly members: readonly AppFusedMember[];
    }
  | {
      readonly status: 'unfused';
      /** Any of these cases; absent for every state no earlier variant serves. */
      readonly when?: readonly VariantCase[];
    };

/** Where a member's rows and columns are in a fused result. */
export interface AppFusedMember {
  readonly query: string;
  readonly grain?: number;
  /** Each result column of its own query, in its order, and the fused column that holds it (names without brackets). */
  readonly columns: readonly { readonly member: string; readonly fused: string }[];
}

/** A request module (`rfm_ir::app::AppRequest`): what one dashboard sends together. */
export interface AppRequest {
  readonly name: string;
  readonly export: string;
  readonly dashboard: string;
  readonly issuers: readonly ({ readonly kind: 'query'; readonly query: string } | { readonly kind: 'fused'; readonly fused: string })[];
}
export type FieldType = 'string' | 'number' | 'date';

export interface QueryField {
  readonly key: string;
  readonly instance: string;
  readonly tableauId: string;
  readonly column: string;
  readonly type: FieldType;
  readonly role: 'dimension' | 'measure';
  readonly title: string;
  readonly tableauFormat?: string;
  /** Optional precision for the field's numeric pattern. */
  readonly tableauFormatPrecision?: 'whole' | 'fixed' | 'double';
  /** The default format of the field's column on its data source: what Tableau's summary data is written in. */
  readonly columnFormat?: string;
  /** The truncation a custom date bin of the field's column stands for, as an instance prefix (`twk`). */
  readonly dateBin?: string;
  /** Its numbers are real (Tableau's float), not integers: whole values keep the automatic format's decimals. */
  readonly real?: boolean;
  /** Its dates carry a time of day (Tableau's `datetime`): an untruncated one is written with its time. */
  readonly dateTime?: boolean;
  /** What Tableau shows for members of the field's column instead of the member (the column's aliases). */
  readonly aliases?: readonly MemberAlias[];
  /** `tableauFormat` is the one Tableau chooses for the view, not the workbook's: an axis keeps its automatic labels. */
  readonly automaticFormat?: boolean;
}

/** A member's alias: the member by the library's member key (text; a number as digits; a date's ISO timestamp; null as empty), and its label. */
export interface MemberAlias {
  readonly member: string;
  readonly label: string;
}

export interface AppAsset {
  readonly file: string;
  readonly name: string;
  readonly source: string;
  readonly base64: string;
}

/**
 * Tableau's rows of a query. When they are not known, `missing` says why and `rows` is empty; a
 * fixture without `missing` and without rows is a worksheet Tableau showed with no data.
 */
export interface Fixture {
  readonly query: string;
  /** The captured scenario whose rows these are; absent for the dashboard as it opens. */
  readonly scenario?: string;
  /** For a query that reads inputs: the text these rows answer (the planner's query in the fixture's state). */
  readonly dax?: string;
  readonly columns: readonly string[];
  readonly rows: readonly (readonly unknown[])[];
  readonly missing?: Unknown;
  /** Columns the captured rows do not carry: their values are null and say nothing. */
  readonly missingColumns?: readonly string[];
}

/** Why something Tableau showed is not known. */
export interface Unknown {
  readonly reason: string;
  readonly message: string;
}

/** Parses an assembly input and checks its version and page shapes. */
export function parseAppInput(json: string): AppInput {
  // An integer that is not a safe `number` is read as a `bigint` from its source text, so that a
  // parameter's 64-bit value keeps every digit (the reviver's third argument is in Node 22 and later).
  const reviver = (_key: string, value: unknown, context?: { readonly source?: string }): unknown =>
    typeof value === 'number' && !Number.isSafeInteger(value) && context?.source !== undefined && /^-?\d+$/.test(context.source)
      ? BigInt(context.source)
      : value;
  const value: unknown = JSON.parse(json, reviver);
  if (typeof value !== 'object' || value === null || !('version' in value)) {
    throw new Error('not an assembly input: no version');
  }
  if (value.version !== APP_INPUT_VERSION) {
    throw new Error(`assembly input version ${String(value.version)} is not supported (expected ${APP_INPUT_VERSION})`);
  }
  const input = value as AppInput;
  for (const page of input.dashboards) pageSpec(page);
  return input;
}
