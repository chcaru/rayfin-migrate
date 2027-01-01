// Sheet modules: `src/sheets/<Component>.tsx`, one component per worksheet, drawing the worksheet's
// query with a composite, the chart grammar, or a placeholder; and shared scale modules.

import { attr, doc, Imports, key, literal, num, relative, str, templateText } from './code.js';
import type {
  AppParameter,
  AppSelection,
  AxisBound,
  AxisSpec,
  Blocker,
  ChartSpec,
  DividerSpec,
  ColorSpec,
  Construct,
  FieldUseSpec,
  HeaderSort,
  HeaderSpec,
  LabelMarksSpec,
  LayerSpec,
  LineStyleSpec,
  MapLayerSpec,
  MapSpec,
  MarkTextPart,
  MarkTextStyle,
  MeasureValuesSpec,
  Member,
  Paragraph,
  QueryField,
  QueryModule,
  ReferenceSpec,
  ReferenceValueSpec,
  ScaleModule,
  SheetModule,
  SheetTotal,
  ShelfItem,
} from './input.js';
import { defaultTooltipFields, type KpiMatch, type SheetRendering } from './select.js';
import { formatCode, formatOf } from './formats.js';
import { layerTooltipText, MAP_CREDITS, REGIONS_EXPORT, REGIONS_MODULE } from './geo.js';
import { measureNamesMembers, type MeasureNamesBinding } from './measureNames.js';
import { labelHooks, labelName, labelNames, paragraphs, plainText } from './text.js';
import { VALUE_CARD_SUMMARY, valueCard } from './valueCard.js';

const KIT = '@rayfin-migrate/kit';

/** The library's divider color, which a generated `Divider` does not restate. */
const DIVIDER_COLOR = '#cbcbcb';

/** Default table row height in pixels, from the kit's `DEFAULT_ROW_HEIGHT`. */
const DEFAULT_ROW_HEIGHT = 20;

/** What a chart drawn without a reference line says; the sheet's omissions name the line and why. */
const REFERENCE_LEFT_OUT = 'A line, band or label is missing; the scale may differ.';

/** What a map layer of each kind draws, in a sheet's summary. */
const MAP_MARKS: Readonly<Record<MapSpec['kind'], string>> = {
  symbol: 'symbols',
  filled: 'filled areas',
  line: 'lines',
  text: 'text',
  path: 'lines in path order',
};

/** A line of an axis as the worksheet formats it (`rfm_ir::visual::LineFormat`). */
type AxisLine =
  | { readonly kind: 'hidden' }
  | { readonly kind: 'drawn'; readonly color?: string; readonly pattern?: 'dashed' | 'dotted'; readonly width?: number };

/** The lines of an axis (`rfm_ir::visual::AxisLines`); not yet declared by `input.ts`. */
interface AxisLines {
  readonly ruler?: AxisLine;
  readonly ticks?: AxisLine;
  readonly grid?: AxisLine;
  readonly zero?: AxisLine;
}

/** A header's field label (`rfm_ir::app::HeaderSpec`); not yet declared by `input.ts`. */
interface HeaderLabel {
  readonly fieldLabel?: string;
  readonly fieldLabelHidden?: boolean;
}

/** Identifiers a sheet module may declare or import besides its field names. */
const MODULE_NAMES = [
  'Axis',
  'Chart',
  'Divider',
  'Header',
  'KpiCard',
  'Layer',
  'ReactElement',
  'ReferenceBand',
  'ReferenceLine',
  'ScrollingTable',
  'SheetStatus',
  'Unsupported',
  'ValueCard',
  'average',
  'baseStyle',
  'colorScale',
  'combine',
  'defaultTooltip',
  'dualAxis',
  'formats',
  'maximum',
  'measures',
  'median',
  'minimum',
  'row',
  'state',
  'sum',
  'tableauDateFormat',
  'tableauFormat',
  'text',
  'textStyle',
  'unpivotedMeasures',
  'useQuery',
  'withFormat',
];

/** What a construct is called where a reader sees it. */
export const CONSTRUCT_NAMES: Readonly<Record<Construct, string>> = {
  mark: 'Mark type',
  layout: 'Layout',
  measureValues: 'Measure Values',
  shelves: 'Shelf layout',
  channel: 'Channel',
  scheme: 'Color scheme',
  colorCombination: 'Color by several fields',
  referenceLine: 'Reference line',
  sheet: 'Worksheet',
  filterControl: 'Filter control',
  filterControlDomain: 'Filter control members',
  parameterControl: 'Parameter control',
  legend: 'Legend',
  dashboardObject: 'Dashboard object',
  image: 'Image',
  totals: 'Totals',
  markBudget: 'Mark budget',
  mapLayer: 'Map layer',
  actions: 'Action',
  zoneVisibility: 'Zone visibility',
};

/** The reason a placeholder gives for one construct it is blocked on or leaves out. */
export function reason(blocker: Blocker): string {
  return `${CONSTRUCT_NAMES[blocker.construct]}: ${blocker.detail}`;
}

/** A member value as an expression: dates as `Date`s, everything else as its literal. */
export function memberLiteral(value: Member, type: string): string {
  return type === 'date' && typeof value === 'string' ? dateLiteral(value) : literal(value);
}

const ISO = /^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,3}))?)?)?(Z|[+-]00:?00)?$/;

/** An ISO date or timestamp (UTC, as the query reports unzoned values) as a `Date` expression. */
function dateLiteral(value: string): string {
  const parts = ISO.exec(value);
  if (parts === null) return `new Date(${str(value)})`;
  const [, y, mo, d, h, mi, s, ms] = parts;
  const fields = [Number(y), Number(mo) - 1, Number(d), Number(h ?? 0), Number(mi ?? 0), Number(s ?? 0), Number((ms ?? '0').padEnd(3, '0'))];
  while (fields.length > 3 && fields[fields.length - 1] === 0) fields.pop();
  return `new Date(Date.UTC(${fields.join(', ')}))`;
}

/** The fields of one module's query: local names, and which of them the module uses. */
class FieldNames {
  private readonly names = new Map<string, string>();
  private readonly used = new Set<string>();

  private readonly all: Set<string>;

  constructor(
    private readonly query: QueryModule,
    taken: ReadonlySet<string>,
  ) {
    const all = new Set(taken);
    for (const field of query.fields) {
      let name = /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(field.key) ? field.key : `field${this.names.size}`;
      if (all.has(name)) name = `${name}Field`;
      for (let n = 2; all.has(name); n += 1) name = `${field.key}Field${n}`;
      all.add(name);
      this.names.set(field.key, name);
    }
    this.all = all;
  }

  /** Whether a module-level name is already in use: a field's local name or one of the module's own. */
  taken(name: string): boolean {
    return this.all.has(name);
  }

  field(fieldKey: string): QueryField {
    const field = this.query.fields.find((f) => f.key === fieldKey);
    if (field === undefined) throw new Error(`query ${this.query.name} has no field ${fieldKey}`);
    return field;
  }

  /** The local name of a field, marking it used. */
  ref(fieldKey: string): string {
    const name = this.names.get(fieldKey);
    if (name === undefined) throw new Error(`query ${this.query.name} has no field ${fieldKey}`);
    this.used.add(fieldKey);
    return name;
  }

  use(use: FieldUseSpec): string {
    return `${this.ref(use.field)}.${use.continuous ? 'continuous' : 'discrete'}`;
  }

  uses(uses: readonly FieldUseSpec[]): string {
    const [only] = uses;
    return uses.length === 1 && only !== undefined ? this.use(only) : `[${uses.map((u) => this.use(u)).join(', ')}]`;
  }

  /** `const { a, b: bField } = query.fields;` for the fields used, in query order. */
  declaration(): string {
    const parts = this.query.fields
      .filter((f) => this.used.has(f.key))
      .map((f) => {
        const name = this.names.get(f.key) ?? f.key;
        return name === f.key ? name : `${key(f.key)}: ${name}`;
      });
    return parts.length === 0 ? '' : `const { ${parts.join(', ')} } = ${this.query.export}.fields;`;
  }
}

/**
 * Whether a sheet drawn as `rendering` draws the grand totals its input carries: a chart of the
 * grammar, as a table of headers is, and not a map, a KPI card or a value card.
 */
export function drawsTotals(rendering: SheetRendering): boolean {
  return rendering.layer !== 'placeholder' && !('kpi' in rendering) && !('valueCard' in rendering) && rendering.chart.map === undefined;
}

/** Emits one sheet module and the scales declared with it. */
export function sheetModule(
  sheet: SheetModule,
  query: QueryModule | undefined,
  rendering: SheetRendering,
  scales: readonly ScaleModule[],
  inputs: readonly AppParameter[] = [],
  untitled = false,
  standard = false,
  selection?: AppSelection,
  highlighted = false,
  measureNames?: MeasureNamesBinding,
): string {
  if (rendering.layer === 'placeholder' || query === undefined) {
    const blockers = rendering.layer === 'placeholder' ? rendering.blockers : [];
    return placeholderSheet(sheet, [...blockers, ...(sheet.omissions ?? [])]);
  }
  if (highlighted && 'kpi' in rendering) throw new Error(`${sheet.name}: a highlight target drawn as a KPI card`);
  if (highlighted && rendering.chart.map !== undefined) throw new Error(`${sheet.name}: a highlight target drawn as a map`);
  const imports = new Imports().type('react', 'ReactElement');
  imports.value(KIT, 'useQuery');
  if (highlighted) imports.value(KIT, 'useHighlight');
  const selectable = selection !== undefined && !('kpi' in rendering);
  if (selectable) {
    imports.value(KIT, 'useSelectOn');
    imports.value(relative(sheet.file, 'state/actions'), selection.export);
  }
  imports.value(relative(sheet.file, `queries/${query.name}`), query.export);
  imports.value(relative(sheet.file, 'sheets/SheetStatus'), 'SheetStatus');
  const totals = drawsTotals(rendering) ? (sheet.totals ?? []) : [];
  for (const total of totals) imports.value(relative(sheet.file, `queries/${total.query.name}`), total.query.export);
  const local = scales.filter((s) => s.file === sheet.file);
  const titles = [...(rendering.chart.title === undefined ? [] : [rendering.chart.title]), ...markTextParameters(rendering.chart.layers)];
  const mv = rendering.chart.measureValues;
  // The kit's `measureNames`, imported for Measure Names alone, takes that name from the fields.
  const kitNames = mv !== undefined && mv.values === undefined ? ['measureNames'] : [];
  const taken = new Set([...MODULE_NAMES, ...kitNames, sheet.component, query.export, ...local.map((s) => s.name), ...labelNames(titles)]);
  const references = referenceInputs(rendering.chart);
  if (references.length > 0) for (const name of ['parameters', 'useInput', 'inputReference', ...references.map(referenceName)]) taken.add(name);
  if (selectable) {
    for (const name of ['selected', 'onSelect', 'useSelectOn', selection.export]) taken.add(name);
  }
  if (highlighted) {
    taken.add('highlight');
    taken.add('useHighlight');
  }
  for (const total of totals) for (const name of [total.query.export, totalState(total)]) taken.add(name);
  if (measureNames !== undefined) for (const name of ['filters', 'keptMeasureNames', 'useKeptMeasureNames']) taken.add(name);
  const fields = new FieldNames(query, taken);

  let body: string;
  let summary: string;
  let chart: ChartWriter | undefined;
  let measures = '';
  let styles = '';
  const kept = measureNames === undefined ? undefined : 'keptMeasureNames';
  if (rendering.layer === 'composite' && 'kpi' in rendering) {
    imports.value(KIT, 'KpiCard');
    body = kpi(sheet, rendering.kpi, rendering.chart, fields, untitled, imports);
    summary = `A text sheet of one row, shown as a KPI card.`;
  } else {
    chart = new ChartWriter(sheet, rendering.chart, fields, imports, scales, untitled, standard, selectable, highlighted, totals);
    if ('valueCard' in rendering) {
      body = valueCard(sheet, rendering.chart, chart, imports);
      summary = VALUE_CARD_SUMMARY;
    } else if ('scrollingTable' in rendering) {
      body = chart.jsx('ScrollingTable', kept);
      summary = `${chart.summary()} Its rows scroll, as in Tableau.`;
    } else {
      body = chart.jsx('Chart', kept);
      summary = chart.summary();
    }
    styles = [chart.geographyDeclaration(), chart.stylesDeclaration()].filter((s) => s !== '').join('\n\n');
  }
  let scalesUseMeasures = false;
  const scaleFields: FieldRefs = {
    ref: (k) => {
      const ref = measuresRef(mv, k);
      if (ref !== undefined) scalesUseMeasures = true;
      return ref ?? fields.ref(k);
    },
    field: (k) => fields.field(k),
  };
  const scaleDecls = local.map((s) => {
    imports.value(KIT, 'colorScale');
    if (s.combination !== undefined) imports.value(KIT, 'combine');
    return scaleDeclaration(s, scaleFields);
  });
  if (chart !== undefined && (chart.usesMeasures || scalesUseMeasures)) measures = chart.measuresDeclaration();
  const labels = labelHooks(inputs, titles, sheet.file, imports) + referenceHooks(rendering.chart, sheet.file, imports);
  const flags = [...(untitled ? ['untitled'] : []), ...(standard ? ['standard'] : [])];
  const signature = flags.length === 0 ? '' : `{ ${flags.join(', ')} }: { ${flags.map((f) => `readonly ${f}?: boolean`).join('; ')} }`;
  const highlight = highlighted ? `\n  const highlight = useHighlight(${str(sheet.domId)});` : '';
  const selectionHooks = selectable ? `\n  const { selected, onSelect } = useSelectOn(${selection.export});` : '';
  let measureNamesHook = '';
  if (measureNames !== undefined) {
    imports.value(relative(sheet.file, 'state/filters'), 'filters');
    imports.value(relative(sheet.file, 'state/measureNames'), 'useKeptMeasureNames');
    measureNamesHook = `\n  const keptMeasureNames = useKeptMeasureNames(filters.${measureNames.filter}, ${measureNamesMembers(measureNames)});`;
  }

  return `${imports.toString()}

${fields.declaration()}
${measures === '' ? '' : `\n${measures}\n`}${styles === '' ? '' : `\n${styles}\n`}${scaleDecls.length > 0 ? `\n${scaleDecls.join('\n\n')}\n` : ''}
${doc(`Worksheet ${literal(sheet.name)}. ${summary}${untitled ? ' A zone that hides the worksheet\'s title draws it `untitled`.' : ''}${standard ? ' A zone that places it with Tableau\'s Standard fit draws it `standard`.' : ''}`)}
export function ${sheet.component}(${signature}): ReactElement {
${labels}  const state = useQuery(${query.export});${totals.map((t) => `\n  const ${totalState(t)} = useQuery(${t.query.export});`).join('')}${selectionHooks}${highlight}${measureNamesHook}
  if (state.status !== 'success') return <SheetStatus state={state} />;
${totals.map((t) => `  if (${totalState(t)}.status === 'loading') return <SheetStatus state={${totalState(t)}} />;\n`).join('')}${body}
}
`;
}

/** The local name of a total's query state. */
const totalState = (total: SheetTotal): string => `${total.query.export}State`;

/**
 * The parameter values the layers' mark text shows, as paragraphs of runs that read them, so that
 * `labelHooks` declares each once beside those of the chart's title.
 */
function markTextParameters(layers: readonly LayerSpec[]): Paragraph[][] {
  const runs = layers.flatMap((layer) =>
    [...(layer.labelText ?? []), ...(layer.tooltipText ?? [])].flatMap((p) =>
      p.kind === 'parameter' ? [{ text: '', input: p.input, ...(p.aliases === undefined ? {} : { aliases: p.aliases }) }] : [],
    ),
  );
  return runs.length === 0 ? [] : [[{ runs }]];
}
/** A shared scale module: the scale a sheet and its legend zones both use. */
export function scaleModule(scale: ScaleModule, query: QueryModule, sheetName: string, measureValues?: MeasureValuesSpec): string {
  const file = scale.file;
  const imports = new Imports().value(KIT, 'colorScale').value(relative(file, `queries/${query.name}`), query.export);
  if (scale.combination !== undefined) imports.value(KIT, 'combine');
  const raw = (fieldKey: string): string => `${query.export}.fields.${fieldKey}`;
  // A scale of Measure Names or Values colors the chart's folded rows: it declares the members, for the sheet too.
  const mv = measureValues?.names === scale.field || measureValues?.values === scale.field ? measureValues : undefined;
  const measures = mv === undefined ? '' : `${measuresCode(mv, raw, imports, true)}\n\n`;
  const fields = {
    ref: (fieldKey: string) => measuresRef(mv, fieldKey) ?? raw(fieldKey),
    field: (fieldKey: string): QueryField => {
      const field = query.fields.find((f) => f.key === fieldKey);
      if (field === undefined) throw new Error(`query ${query.name} has no field ${fieldKey}`);
      return field;
    },
  };
  return `${imports.toString()}

${measures}${scaleDeclaration(scale, fields, sheetName)}
`;
}

/** `measures.names` or `measures.values` for the query fields of Measure Names and Values. */
function measuresRef(mv: MeasureValuesSpec | undefined, fieldKey: string): string | undefined {
  if (mv === undefined) return undefined;
  if (fieldKey === mv.names) return 'measures.names';
  return fieldKey === mv.values ? 'measures.values' : undefined;
}

/** The declaration of `measures`: the members of Measure Values, or of Measure Names alone, as the query returns them. */
function measuresCode(mv: MeasureValuesSpec, ref: (fieldKey: string) => string, imports: Imports, exported: boolean): string {
  const members = mv.members.map((m) => {
    const parts = [`key: ${str(m.key)}`, `title: ${str(m.title)}`];
    const format = m.tableauFormat === undefined ? undefined : formatOf({ type: 'number', tableauFormat: m.tableauFormat });
    if (format !== undefined) parts.push(`format: ${formatCode(format, (name) => imports.value(KIT, name))}`);
    return `  { ${parts.join(', ')} },`;
  });
  const [summary, call] =
    mv.values === undefined
      ? [
          "The measures that name each layer's marks (Measure Names without Measure Values), as the query returns them: each mark once per layer.",
          `measureNames(${ref(mv.names)}, [`,
        ]
      : ['The members of Measure Names, as the query returns them: one row each, Measure Values holding the value of each measure it shows.', `unpivotedMeasures(${ref(mv.names)}, ${ref(mv.values)}, [`];
  imports.value(KIT, mv.values === undefined ? 'measureNames' : 'unpivotedMeasures');
  return `${doc(summary)}
${exported ? 'export ' : ''}const measures = ${call}
${members.join('\n')}
]);`;
}

function andList(items: readonly string[]): string {
  return items.length < 2 ? items.join('') : `${items.slice(0, -1).join(', ')} and ${items.at(-1) ?? ''}`;
}

interface FieldRefs {
  ref(fieldKey: string): string;
  field(fieldKey: string): QueryField;
}

function scaleDeclaration(scale: ScaleModule, fields: FieldRefs, sheetName?: string): string {
  const field = fields.field(scale.field);
  const exported = sheetName !== undefined;
  const where = exported ? `; shared by the sheet ${literal(sheetName)} and its legend` : '';
  const parts = scale.combination;
  const subject = parts === undefined ? field.title : `each combination of ${andList(parts.map((p) => fields.field(p).title))}`;
  const declare = (what: string, call: string): string => `${doc(`Colors of ${subject} ${what}${where}.`)}
${exported ? 'export ' : ''}const ${scale.name} = ${call};`;
  const ramp = scale.ramp;
  if (ramp !== undefined) {
    if (ramp.colors === undefined) {
      const title = scale.title === undefined ? '' : `, { title: ${str(scale.title)} }`;
      return declare("on the library's default ramp", `colorScale.sequential(${fields.ref(scale.field)}.continuous${title})`);
    }
    const options = [`colors: [${ramp.colors.map(str).join(', ')}]`];
    if (scale.title !== undefined) options.push(`title: ${str(scale.title)}`);
    if (ramp.min !== undefined) options.push(`min: ${num(ramp.min)}`);
    if (ramp.max !== undefined) options.push(`max: ${num(ramp.max)}`);
    if (ramp.center !== undefined) options.push(`center: ${num(ramp.center)}`);
    if (ramp.diverging && ramp.fullRange === true) options.push('fullRange: true');
    if (ramp.steps !== undefined) options.push(`steps: ${ramp.steps}`);
    const kind = ramp.diverging ? 'diverging' : 'sequential';
    const what = `on the workbook's ${ramp.steps === undefined ? '' : 'stepped '}${kind} ramp`;
    return declare(what, `colorScale.${kind}(${fields.ref(scale.field)}.continuous, { ${options.join(', ')} })`);
  }
  const options: string[] = scale.title === undefined ? [] : [`title: ${str(scale.title)}`];
  if ((scale.members ?? []).length > 0) {
    options.push(`members: [${(scale.members ?? []).map((m) => memberLiteral(m, field.type)).join(', ')}]`);
  }
  const assign = Object.entries(scale.assign ?? {});
  if (assign.length > 0) options.push(`assign: { ${assign.map(([k, v]) => `${key(k)}: ${str(v)}`).join(', ')} }`);
  const palette = scale.palette ?? [];
  if (palette.length > 0) options.push(`palette: [${palette.map(str).join(', ')}]`);
  const use = parts === undefined ? fields.ref(scale.field) : `combine(${parts.map((p) => fields.ref(p)).join(', ')})`;
  const args = [`${use}.discrete`, ...(options.length > 0 ? [`{ ${options.join(', ')} }`] : [])];
  const what =
    palette.length === 0
      ? assign.length > 0
        ? 'as the workbook assigns them'
        : 'in the default palette'
      : `${assign.length > 0 ? 'as the workbook assigns them, others ' : ''}in the workbook's palette`;
  return declare(what, `colorScale.categorical(${args.join(', ')})`);
}
function kpi(sheet: SheetModule, match: KpiMatch, chart: ChartSpec, fields: FieldNames, untitled: boolean, imports: Imports): string {
  const value = fields.ref(match.value);
  const access = (fieldKey: string): string => (/^[A-Za-z_$][A-Za-z0-9_$]*$/.test(fieldKey) ? `row?.${fieldKey}` : `row?.[${str(fieldKey)}]`);
  // The label's own format for the field, else the field's.
  const format = (fieldKey: string, name: string, own: string | undefined): string | undefined => {
    const ref = own === undefined ? undefined : formatOf({ type: fields.field(fieldKey).type, tableauFormat: own });
    if (ref !== undefined) return formatCode(ref, (n) => imports.value(KIT, n));
    return fields.field(fieldKey).tableauFormat === undefined ? undefined : `${name}.format`;
  };
  const label = chart.title === undefined ? undefined : plainText(chart.title);
  const props = [
    attr('id', sheet.domId),
    chart.title === undefined
      ? attr('label', `${value}.title`, true)
      : untitled && label !== undefined
        ? attr('label', `untitled ? ${value}.title : ${str(label)}`, true)
        : attr('label', label),
    attr('value', `${access(match.value)} ?? null`, true),
    attr('format', format(match.value, value, match.valueFormat), true),
  ];
  if (match.secondary !== undefined) {
    const secondary = fields.ref(match.secondary);
    const parts = [`label: ${secondary}.title`, `value: ${access(match.secondary)} ?? null`];
    const secondaryFormat = format(match.secondary, secondary, match.secondaryFormat);
    if (secondaryFormat !== undefined) parts.push(`format: ${secondaryFormat}`);
    props.push(attr('secondary', `{ ${parts.join(', ')} }`, true));
  }
  return `  const row = state.rows[0];
  return <KpiCard${props.join('')} />;`;
}

/** The label the kit writes on a grand total unless told another. */
const GRAND_TOTAL = 'Grand Total';

class ChartWriter {
  constructor(
    private readonly sheet: SheetModule,
    private readonly chart: ChartSpec,
    private readonly fields: FieldNames,
    private readonly imports: Imports,
    private readonly scales: readonly ScaleModule[],
    /** The component takes `untitled`, and draws no title when it is set. */
    private readonly untitled = false,
    /** The component takes `standard`, and passes it on to the chart (Tableau's Standard fit). */
    private readonly standard = false,
    private readonly selectable = false,
    private readonly highlighted = false,
    /** The grand totals it draws, each from its own query's state. */
    private readonly totals: readonly SheetTotal[] = [],
  ) {}

  /** Text style constants by their value. */
  private readonly styles = new Map<string, string>();
  private styledLabels = false;

  /** The sheet's code reads `measures`, so the sheet declares or imports it. */
  usesMeasures = false;

  /** A field's local name; Measure Names and Measure Values are those of the chart's `measures`. */
  private ref(fieldKey: string): string {
    const measures = measuresRef(this.chart.measureValues, fieldKey);
    if (measures === undefined) return this.fields.ref(fieldKey);
    this.usesMeasures = true;
    return measures;
  }

  private use(use: FieldUseSpec): string {
    return `${this.ref(use.field)}.${use.continuous ? 'continuous' : 'discrete'}`;
  }

  private uses(uses: readonly FieldUseSpec[]): string {
    const [only] = uses;
    return uses.length === 1 && only !== undefined ? this.use(only) : `[${uses.map((u) => this.use(u)).join(', ')}]`;
  }

  /**
   * `const measures = ...`: the members of Measure Values (or of Measure Names alone), which the
   * query returns unpivoted; empty when the chart has none, or when a shared scale of Measure
   * Names declares them with it (and the sheet imports them from there). Called only when the
   * sheet's code reads `measures`.
   */
  measuresDeclaration(): string {
    const mv = this.chart.measureValues;
    if (mv === undefined) return '';
    const shared = this.scales.find((s) => s.sheet === this.sheet.id && s.file !== this.sheet.file && (s.field === mv.names || s.field === mv.values));
    if (shared !== undefined) {
      this.imports.value(relative(this.sheet.file, shared.file), 'measures');
      return '';
    }
    return measuresCode(mv, (k) => this.fields.ref(k), this.imports, false);
  }

  /** The title as a string when it is one line in the library's style, else its paragraphs. */
  private title(): string {
    const title = this.chart.title;
    if (title === undefined) return '';
    const plain = plainText(title);
    const field = (fieldKey: string): string => {
      this.imports.value(KIT, 'viewValue');
      return `viewValue(state.rows, ${this.fields.ref(fieldKey)})`;
    };
    if (this.untitled) return attr('title', `untitled ? undefined : ${plain === undefined ? paragraphs(title, field) : str(plain)}`, true);
    if (plain !== undefined) return attr('title', plain);
    return attr('title', paragraphs(title, field), true);
  }

  /** The chart's own props (id, title, omission, data, shelves, grain, background), as `jsx()` writes them; a composite of the grammar passes them on. */
  chartProps(): string[] {
    const leftOut = this.sheet.omissions?.some((o) => o.construct === 'referenceLine') === true;
    const omission = attr('omission', leftOut ? REFERENCE_LEFT_OUT : undefined);
    const props = [attr('id', this.sheet.domId), this.title(), omission, attr('data', 'state.rows', true)];
    const columns = this.chart.columns ?? [];
    const rows = this.chart.rows ?? [];
    if (columns.length > 0) props.push(attr('columns', this.shelf(columns), true));
    if (rows.length > 0) props.push(attr('rows', this.shelf(rows), true));
    if (this.chart.grain !== undefined) props.push(attr('grain', this.ref(this.chart.grain), true));
    props.push(attr('background', this.chart.background));
    props.push(attr('paneBorder', this.chart.paneBorder));
    if (this.standard) props.push(attr('standard', 'standard', true));
    props.push(...this.selectionProps());
    if (this.highlighted) props.push(attr('highlight', 'highlight', true));
    if (this.totals.length > 0) props.push(attr('totals', `[${this.totals.map((t) => this.total(t)).join(', ')}]`, true));
    return props;
  }

  /** Source charts read their selection from the store and bind commits to their dashboard. */
  private selectionProps(): string[] {
    return this.selectable ? [attr('selected', 'selected', true), attr('onSelect', 'onSelect', true)] : [];
  }

  /**
   * A grand total as the chart takes it: its query's rows once they arrive. A total whose query
   * fails or cannot be served is not drawn; the sheet's own marks still are.
   */
  private total(total: SheetTotal): string {
    const state = totalState(total);
    const parts = [`rows: ${state}.status === 'success' ? ${state}.rows : []`, `across: [${total.across.map((k) => this.ref(k)).join(', ')}]`];
    if (total.label !== GRAND_TOTAL) parts.push(`label: ${str(total.label)}`);
    return `{ ${parts.join(', ')} }`;
  }

  /** The chart as JSX: a `Chart`, or a composite of the grammar taking the same props and children. */
  jsx(component: 'Chart' | 'ScrollingTable', keptMeasureNames: string | undefined): string {
    if (this.chart.map !== undefined) return this.mapJsx(this.chart.map);
    this.imports.value(KIT, component, 'Layer');
    const props = this.chartProps();
    if (keptMeasureNames !== undefined) props.push(attr('keptMeasureNames', keptMeasureNames, true));
    if (component === 'ScrollingTable' && this.sheet.rowHeight !== DEFAULT_ROW_HEIGHT) {
      props.push(attr('rowHeight', this.sheet.rowHeight));
    }
    const children = [
      ...this.chart.layers.map((layer) => this.layer(layer)),
      ...(this.chart.axes ?? []).map((axis) => this.axis(axis)),
      ...(this.chart.headers ?? []).map((header) => this.header(header)),
      ...(this.chart.references ?? []).map((reference) => this.reference(reference)),
      ...(this.chart.dividers ?? []).map((divider) => this.divider(divider)),
    ];
    return `  return (
    <${component}${props.join('')}>
      ${children.join('\n')}
    </${component}>
  );`;
  }

  /** Outline constants of a map, by the file under `geo/` each is parsed from. */
  private readonly geographies = new Map<string, string>();

  private geography(file: string): string {
    const known = this.geographies.get(file);
    if (known !== undefined) return known;
    const words = file.replace(/\.json$/, '').split(/[^A-Za-z0-9]+/).filter(Boolean);
    const name = `geo${words.map((w) => w.charAt(0).toUpperCase() + w.slice(1)).join('')}`;
    this.imports.default(`${relative(this.sheet.file, `geo/${file}`)}?raw`, `${name}Text`);
    this.geographies.set(file, name);
    return name;
  }

  /** Files under `geo/` that hold border lines rather than outlines. */
  private readonly borderFiles = new Set<string>();

  /** The map's outlines and border lines, parsed once when the module loads; empty when the chart is no map. */
  geographyDeclaration(): string {
    if (this.geographies.size === 0) return '';
    const parse = (file: string): string => (this.borderFiles.has(file) ? 'parseLines' : 'parseGeography');
    for (const file of this.geographies.keys()) this.imports.value(KIT, parse(file));
    const lines = [...this.geographies.entries()].map(([file, name]) => `const ${name} = ${parse(file)}(${name}Text); // geo/${file}`);
    const what = this.borderFiles.size > 0 ? 'Outlines and border lines' : 'Outlines';
    return `${doc(`${what} bundled with the app (Natural Earth, public domain: see \`geo/LICENSE-natural-earth.md\`).`)}\n${lines.join('\n')}`;
  }

  /**
   * The credit props of a map placed by data whose licence requires one: the library's credit
   * constants, so that a generated map and a hand-written one say the same thing.
   */
  private mapCredits(map: MapSpec): string[] {
    const credits = (map.credits ?? []).map((c) => MAP_CREDITS[c]);
    if (credits.length === 0) return [];
    for (const name of credits) this.imports.value(KIT, name);
    return [attr('credit', credits.length === 1 ? (credits[0] ?? '') : `[${credits.join(', ')}]`, true)];
  }

  /** The basemap props of a map: Tableau's background map's style, washout and water, and the border lines it draws. */
  private mapBasemap(map: MapSpec): string[] {
    const basemap = map.basemap;
    if (basemap === undefined) return [];
    const fields = [`style: ${str(basemap.style)}`];
    if (basemap.washout !== undefined && basemap.washout > 0) fields.push(`washout: ${num(basemap.washout)}`);
    if (!basemap.water) fields.push('water: false');
    const props = [attr('basemap', `{ ${fields.join(', ')} }`, true)];
    const borders = (basemap.borders ?? []).map((file) => {
      this.borderFiles.add(file);
      return this.geography(file);
    });
    if (borders.length > 0) props.push(attr('borders', `[${borders.join(', ')}]`, true));
    return props;
  }

  /** How a map's pane and labels are drawn: Tableau's frame round an axis pane, labels on the marks, and the text colour its automatic labels take. */
  private mapLook(map: MapSpec): string[] {
    const props: string[] = [];
    if (map.framed === true) props.push(attr('framed', 'true', true));
    if (map.labelsOnMarks === true) props.push(attr('labelPosition', 'mark'));
    if (map.labelInk !== undefined) props.push(attr('labelInk', map.labelInk));
    return props;
  }

  /**
   * A map layer's label style: hidden, or the worksheet's own colour (else the library's automatic one), size and
   * weight, as a chart layer's label takes them. The map draws no label font family, so none is written.
   */
  private static mapLabelStyle(layer: LayerSpec): string | undefined {
    if (layer.labelsHidden === true) return '{ visible: false }';
    const style: string[] = [];
    if (layer.labelColor !== undefined) style.push(`color: ${str(layer.labelColor)}`);
    if (layer.labelFontSize !== undefined) style.push(`fontSize: ${num(layer.labelFontSize)}`);
    if (layer.labelBold !== undefined) style.push(`fontWeight: '${layer.labelBold ? 'bold' : 'normal'}'`);
    return style.length > 0 ? `{ ${style.join(', ')} }` : undefined;
  }

  /** A geographic map: the library's `MapChart`, with the first layer's color, size, tooltip and detail. */
  private mapJsx(map: MapSpec): string {
    if (map.layers !== undefined && map.layers.length > 0) return this.layeredMapJsx(map, map.layers);
    this.imports.value(KIT, 'MapChart');
    const props = [attr('id', this.sheet.domId), this.title(), attr('data', 'state.rows', true), attr('kind', map.kind)];
    if (map.location !== undefined) props.push(attr('location', this.ref(map.location), true));
    if (map.area !== undefined) props.push(attr('area', this.ref(map.area), true));
    if (map.geometry !== undefined) props.push(attr('geometry', this.ref(map.geometry), true));
    if (map.latitude !== undefined && map.longitude !== undefined) {
      props.push(attr('latitude', this.ref(map.latitude), true), attr('longitude', this.ref(map.longitude), true));
    }
    const areas = (map.areas ?? []).map((file) => this.geography(file));
    if (map.kind === 'filled' && areas.length > 0) props.push(attr('areas', `[${areas.join(', ')}]`, true));
    if (map.kind === 'filled' && map.outline !== undefined) props.push(attr('outline', map.outline));
    if (map.kind === 'filled' && map.regions !== undefined && Object.keys(map.regions).length > 0) {
      this.imports.value(relative(this.sheet.file, REGIONS_MODULE), REGIONS_EXPORT);
      props.push(attr('loadAreas', REGIONS_EXPORT, true));
    }
    if (map.background !== undefined) props.push(attr('background', this.geography(map.background), true));
    props.push(...this.mapBasemap(map));
    if (map.extent !== undefined) props.push(attr('extent', `[${map.extent.map(num).join(', ')}]`, true));
    if (map.streets === true) props.push(attr('streets', 'true', true));
    if (map.dualAxis !== undefined) props.push(attr('dualAxis', `{ shelf: ${str(map.dualAxis.shelf)}, synchronized: ${map.dualAxis.synchronized} }`, true));
    props.push(...this.mapCredits(map));
    props.push(...this.mapLook(map));
    props.push(...this.selectionProps());
    if (this.highlighted) props.push(attr('highlight', 'highlight', true));
    const layer = this.chart.layers[0];
    if (layer !== undefined) {
      if (layer.color !== undefined) props.push(this.color(layer.color));
      if (map.kind === 'symbol' && map.shape === undefined && layer.border !== undefined) props.push(attr('outline', layer.border));
      if (map.kind === 'symbol' && map.halo !== undefined) props.push(attr('halo', map.halo));
      if (map.kind === 'symbol' && map.markSize !== undefined) props.push(attr('markSize', num(map.markSize), true));
      if (map.kind === 'symbol' && map.shape !== undefined) props.push(attr('shape', map.shape));
      if (map.kind === 'path') props.push(...this.mapPath(layer).map(([k, v]) => attr(k, v, true)));
      if (layer.size !== undefined && map.kind !== 'filled') props.push(attr('size', this.use(layer.size), true));
      const opacity = layer.opacity ?? (map.opaque === true ? 1 : undefined);
      if (opacity !== undefined) props.push(attr('opacity', opacity, true));
      if ((layer.tooltip ?? []).length > 0) props.push(attr('tooltip', `[${(layer.tooltip ?? []).map((u) => this.use(u)).join(', ')}]`, true));
      if (layer.tooltipText !== undefined) props.push(attr('tooltipText', this.tooltipText(layer.tooltipText), true));
      if ((layer.detail ?? []).length > 0) props.push(attr('detail', `[${(layer.detail ?? []).map((u) => this.use(u)).join(', ')}]`, true));
      if ((layer.label ?? []).length > 0) props.push(attr('label', this.uses(layer.label ?? []), true));
      if (layer.labelText !== undefined) props.push(attr('labelText', this.markText(layer.labelText), true));
      const labelStyle = ChartWriter.mapLabelStyle(layer);
      if (labelStyle !== undefined) props.push(attr('labelStyle', labelStyle, true));
    }
    return `  return <MapChart${props.join('')} />;`;
  }

  /**
   * A map of several layers: the library's `MapChart` with a layer per chart layer, each placed by
   * its map layer's fields and drawn by the chart layer's color, size, tooltip, detail and label,
   * from the rows of the chart layer's grain.
   */
  private layeredMapJsx(map: MapSpec, layers: readonly MapLayerSpec[]): string {
    this.imports.value(KIT, 'MapChart');
    const props = [attr('id', this.sheet.domId), this.title(), attr('data', 'state.rows', true), attr('kind', map.kind)];
    if (map.latitude !== undefined && map.longitude !== undefined) {
      props.push(attr('latitude', this.ref(map.latitude), true), attr('longitude', this.ref(map.longitude), true));
    }
    if (layers.some((l) => l.kind === 'filled') && map.regions !== undefined && Object.keys(map.regions).length > 0) {
      this.imports.value(relative(this.sheet.file, REGIONS_MODULE), REGIONS_EXPORT);
      props.push(attr('loadAreas', REGIONS_EXPORT, true));
    }
    if (map.background !== undefined) props.push(attr('background', this.geography(map.background), true));
    props.push(...this.mapBasemap(map));
    if (map.extent !== undefined) props.push(attr('extent', `[${map.extent.map(num).join(', ')}]`, true));
    if (map.streets === true) props.push(attr('streets', 'true', true));
    if (map.dualAxis !== undefined) props.push(attr('dualAxis', `{ shelf: ${str(map.dualAxis.shelf)}, synchronized: ${map.dualAxis.synchronized} }`, true));
    props.push(...this.mapCredits(map));
    props.push(...this.mapLook(map));
    props.push(...this.selectionProps());
    if (this.highlighted) props.push(attr('highlight', 'highlight', true));
    if (this.chart.grain !== undefined) props.push(attr('grain', this.ref(this.chart.grain), true));
    const entries = layers.map((m, i) => {
      const out: [string, string][] = [['kind', str(m.kind)]];
      if (m.location !== undefined) out.push(['location', this.ref(m.location)]);
      if (m.area !== undefined) out.push(['area', this.ref(m.area)]);
      if (m.geometry !== undefined) out.push(['geometry', this.ref(m.geometry)]);
      const areas = (m.areas ?? []).map((file) => this.geography(file));
      if (m.kind === 'filled' && areas.length > 0) out.push(['areas', `[${areas.join(', ')}]`]);
      if (m.kind === 'filled' && m.outline !== undefined) out.push(['outline', str(m.outline)]);
      if (m.kind === 'symbol' && m.halo !== undefined) out.push(['halo', str(m.halo)]);
      if (m.kind === 'symbol' && m.markSize !== undefined) out.push(['markSize', num(m.markSize)]);
      if (m.kind === 'symbol' && m.shape !== undefined) out.push(['shape', str(m.shape)]);
      const layer = this.chart.layers[i];
      if (layer !== undefined) {
        if (layer.color !== undefined) out.push(['color', this.colorExpression(layer.color)]);
        if (m.kind === 'symbol' && m.shape === undefined && layer.border !== undefined) out.push(['outline', str(layer.border)]);
        if (m.kind === 'path') out.push(...this.mapPath(layer));
        if (layer.size !== undefined && m.kind !== 'filled') out.push(['size', this.use(layer.size)]);
        const opacity = layer.opacity ?? (m.opaque === true ? 1 : undefined);
        if (opacity !== undefined) out.push(['opacity', num(opacity)]);
        if ((layer.tooltip ?? []).length > 0) out.push(['tooltip', `[${(layer.tooltip ?? []).map((u) => this.use(u)).join(', ')}]`]);
        if (layer.tooltipText !== undefined) {
          const text = layers.length > 1 ? layerTooltipText(layer.tooltipText, this.layerFields(m, layer)) : layer.tooltipText;
          out.push(['tooltipText', this.tooltipText(text)]);
        }
        if ((layer.detail ?? []).length > 0) out.push(['detail', `[${(layer.detail ?? []).map((u) => this.use(u)).join(', ')}]`]);
        if ((layer.label ?? []).length > 0) out.push(['label', this.uses(layer.label ?? [])]);
        if (layer.labelText !== undefined) out.push(['labelText', this.markText(layer.labelText)]);
        const labelStyle = ChartWriter.mapLabelStyle(layer);
        if (labelStyle !== undefined) out.push(['labelStyle', labelStyle]);
        if (layer.grain !== undefined) out.push(['grain', num(layer.grain)]);
      }
      return `{ ${out.map(([k, v]) => `${k}: ${v}`).join(', ')} }`;
    });
    props.push(attr('layers', `[${entries.join(', ')}]`, true));
    return `  return <MapChart${props.join('')} />;`;
  }

  /** A map line's order, width and markers, as the chart grammar's line takes them. */
  private mapPath(layer: LayerSpec): [string, string][] {
    const out: [string, string][] = [];
    if (layer.path !== undefined) out.push(['path', this.use(layer.path)]);
    if (layer.lineWidth !== undefined && layer.size === undefined) out.push(['lineWidth', num(layer.lineWidth)]);
    if (layer.markers === true) out.push(['markers', 'true']);
    return out;
  }

  /** Whether a field is on one layer of a map: placing it, or on one of its chart layer's channels. */
  private layerFields(m: MapLayerSpec, layer: LayerSpec): (field: string) => boolean {
    const keys = new Set<string>([m.location, m.area, m.geometry].filter((k): k is string => k !== undefined));
    for (const use of [layer.size, layer.shape, layer.path, layer.angle, ...(layer.label ?? []), ...(layer.tooltip ?? []), ...(layer.detail ?? [])]) {
      if (use !== undefined) keys.add(use.field);
    }
    const color = layer.color;
    if (color?.kind === 'field') keys.add(color.field);
    if (color?.kind === 'categorical' || color?.kind === 'ramp') keys.add(this.scale(color.scale).field);
    return (field) => keys.has(field);
  }

  summary(): string {
    const map = this.chart.map;
    const over = map?.basemap === undefined ? 'over bundled outlines, without a basemap' : `over a ${map.basemap.style} basemap drawn from bundled outlines`;
    if (map?.layers !== undefined && map.layers.length > 0) {
      const each = map.layers.map((l) => {
        const what = MAP_MARKS[l.kind];
        return l.location === undefined ? what : `${what} by ${this.fields.field(l.location).title}`;
      });
      return `A geographic map of ${map.layers.length} layers (${each.join('; ')}) ${over} (experimental).`;
    }
    if (map !== undefined) {
      const where = map.location === undefined ? '' : ` by ${this.fields.field(map.location).title}`;
      return `A geographic map${where}: ${MAP_MARKS[map.kind]} ${over} (experimental).`;
    }
    const shelf = (items: readonly ShelfItem[]): string =>
      items
        .map((item) =>
          item.kind === 'dualAxis'
            ? `${this.fields.field(item.primary).title} and ${this.fields.field(item.secondary).title} (dual axis)`
            : `${this.fields.field(item.field).title} (${item.kind})`,
        )
        .join(', ');
    const parts: string[] = [];
    if ((this.chart.columns ?? []).length > 0) parts.push(`Columns: ${shelf(this.chart.columns ?? [])}.`);
    if ((this.chart.rows ?? []).length > 0) parts.push(`Rows: ${shelf(this.chart.rows ?? [])}.`);
    const marks = this.chart.layers.map((layer) => {
      const color = layer.color;
      if (color === undefined || color.kind === 'fixed') return layer.mark;
      const field = color.kind === 'field' ? color.field : this.scale(color.scale).field;
      return `${layer.mark}, colored by ${this.fields.field(field).title}`;
    });
    parts.push(`Marks: ${marks.join('; ')}.`);
    const scope = {
      table: 'across the table',
      pane: 'per pane',
      cell: 'per cell',
    } as const;
    const value = (v: ReferenceValueSpec): string =>
      v.kind === 'constant' ? num(v.value) : v.kind === 'parameter' ? `the value of parameter ${v.input}` : `the ${v.function} of ${this.fields.field(v.field).title}`;
    for (const r of this.chart.references ?? []) {
      const what = r.kind === 'line' ? `a reference line at ${value(r.value)}` : `a reference band from ${value(r.from)} to ${value(r.to)}`;
      parts.push(`With ${what} ${scope[r.scope]}.`);
    }
    return parts.join(' ');
  }

  private scale(name: string): ScaleModule {
    const scale = this.scales.find((s) => s.name === name);
    if (scale === undefined) throw new Error(`sheet ${this.sheet.name}: no scale ${name}`);
    return scale;
  }

  private shelf(items: readonly ShelfItem[]): string {
    const out = items.map((item) => {
      if (item.kind !== 'dualAxis') return `${this.ref(item.field)}.${item.kind}`;
      this.imports.value(KIT, 'dualAxis');
      const primary = `${this.ref(item.primary)}.continuous`;
      const secondary = `${this.ref(item.secondary)}.continuous`;
      return `dualAxis(${primary}, ${secondary}${item.synchronized ? ', { synchronized: true }' : ''})`;
    });
    return `[${out.join(', ')}]`;
  }

  private color(color: ColorSpec): string {
    return color.kind === 'fixed' ? attr('color', color.color) : attr('color', this.colorExpression(color), true);
  }

  /** A color as an expression: a literal, a field use or the scale's constant (imported when another module holds it). */
  private colorExpression(color: ColorSpec): string {
    switch (color.kind) {
      case 'fixed':
        return str(color.color);
      case 'field':
        return this.use({ field: color.field, continuous: color.continuous });
      case 'categorical':
      case 'ramp': {
        const scale = this.scale(color.scale);
        if (scale.file !== this.sheet.file) this.imports.value(relative(this.sheet.file, scale.file), scale.name);
        return scale.name;
      }
    }
  }

  private layer(layer: LayerSpec): string {
    return `<Layer${[attr('mark', layer.mark), ...this.layerProps(layer)].join('')} />`;
  }

  /** A layer's props other than its mark, as `<Layer>` takes them; a composite of the grammar passes them on. */
  layerProps(layer: LayerSpec): string[] {
    const props: string[] = [];
    if (layer.measure !== undefined) props.push(attr('measure', this.ref(layer.measure), true));
    if (layer.color !== undefined) props.push(this.color(layer.color));
    if (layer.size !== undefined) props.push(attr('size', this.use(layer.size), true));
    if (layer.shape !== undefined) props.push(attr('shape', this.use(layer.shape), true));
    if ((layer.label ?? []).length > 0) props.push(attr('label', this.uses(layer.label ?? []), true));
    if (layer.labelText !== undefined) props.push(attr('labelText', this.markText(layer.labelText, { boldBase: layer.labelBold === true }), true));
    if (layer.labelsHidden === true) props.push(attr('labelStyle', '{ visible: false }', true));
    else {
      const style: string[] = [];
      if (layer.labelColor !== undefined) style.push(`color: '${layer.labelColor}'`);
      if (layer.labelFontFamily !== undefined) style.push(`fontFamily: ${str(layer.labelFontFamily)}`);
      if (layer.labelFontSize !== undefined) style.push(`fontSize: ${num(layer.labelFontSize)}`);
      if (layer.labelBold !== undefined) style.push(`fontWeight: '${layer.labelBold ? 'bold' : 'normal'}'`);
      if (style.length > 0) props.push(attr('labelStyle', `{ ${style.join(', ')} }`, true));
    }
    if (layer.labelMarks !== undefined) props.push(attr('labelMarks', this.labelMarks(layer.labelMarks), true));
    if (layer.labelSide !== undefined) props.push(attr('labelSide', layer.labelSide));
    if ((layer.tooltip ?? []).length > 0) props.push(attr('tooltip', this.uses(layer.tooltip ?? []), true));
    if (layer.tooltipText !== undefined) props.push(attr('tooltipText', this.tooltipText(layer.tooltipText), true));
    if ((layer.detail ?? []).length > 0) props.push(attr('detail', this.uses(layer.detail ?? []), true));
    if (layer.path !== undefined) props.push(attr('path', this.use(layer.path), true));
    if (layer.angle !== undefined) props.push(attr('angle', this.use(layer.angle), true));
    if (layer.stack === 'off') props.push(attr('stack', 'off'));
    const opacity = layer.blankShape === true ? 0 : layer.opacity;
    if (opacity !== undefined) props.push(attr('opacity', opacity, true));
    if (layer.grain !== undefined) props.push(attr('grain', layer.grain, true));
    if (layer.lineWidth !== undefined && layer.size === undefined) props.push(attr('size', layer.lineWidth, true));
    if (layer.band !== undefined) props.push(attr('band', layer.band, true));
    if (layer.pieDiameter !== undefined && layer.size === undefined) props.push(attr('size', layer.pieDiameter, true));
    if (layer.markers === true) props.push(attr('markers', 'true', true));
    if (layer.border !== undefined) props.push(attr('border', layer.border));
    return props;
  }

  /** A layer's `labelMarks`, stating only what differs from the library's defaults. */
  private labelMarks(marks: LabelMarksSpec): string {
    const props = [`mode: '${marks.mode}'`];
    if (marks.mode === 'lineEnds') {
      if (!marks.first) props.push('first: false');
      if (!marks.last) props.push('last: false');
    } else {
      if (!marks.min) props.push('min: false');
      if (!marks.max) props.push('max: false');
      if (marks.scope !== 'pane') props.push(`scope: '${marks.scope}'`);
      if (marks.field !== undefined) props.push(`field: ${this.use(marks.field)}`);
    }
    return `{ ${props.join(', ')} }`;
  }

  /** Tooltip text: Tableau's default tooltip as the library's `defaultTooltip`, other text as written. */
  private tooltipText(parts: readonly MarkTextPart[]): string {
    const fields = parts.some((p) => p.kind === 'field' && p.format !== undefined) ? undefined : defaultTooltipFields(parts, (key) => this.fields.field(key).title);
    if (fields === undefined) return this.markText(parts);
    this.imports.value(KIT, 'defaultTooltip');
    return `defaultTooltip(${fields.map((f) => this.ref(f.field)).join(', ')})`;
  }

  /**
   * Mark text as the library's tagged template: `` text`Sales: ${q.fields.sales}` ``, with a text
   * style before each piece whose style differs from the piece before it.
   */
  private markText(parts: readonly MarkTextPart[], label?: { readonly boldBase: boolean }): string {
    this.imports.value(KIT, 'text');
    let current: string | undefined;
    const body = parts
      .map((p) => {
        const style = p.style === undefined ? undefined : this.textStyle(p.style, label?.boldBase === true);
        if (label !== undefined && style !== undefined) this.styledLabels = true;
        const mark = style === current ? '' : `\${${style ?? this.baseStyle()}}`;
        current = style;
        if (p.kind === 'text') return mark + templateText(p.text);
        return mark + (p.kind === 'parameter' ? `\${${labelName(p.input)}}` : `\${${this.formatted(p.field, p.format)}}`);
      })
      .join('');
    return `text\`${body}\``;
  }

  /** A field's value in a mark text: `withFormat(<field>, <format>)` in a format of its own, else the field. */
  private formatted(fieldKey: string, tableauFormat: string | undefined): string {
    const ref = this.ref(fieldKey);
    const format = tableauFormat === undefined ? undefined : formatOf({ type: this.fields.field(fieldKey).type, tableauFormat });
    if (format === undefined) return ref;
    this.imports.value(KIT, 'withFormat');
    return `withFormat(${ref}, ${formatCode(format, (name) => this.imports.value(KIT, name))})`;
  }

  private baseStyle(): string {
    this.imports.value(KIT, 'baseStyle');
    return 'baseStyle';
  }

  /** The module constant holding a text style, declared on first use and named by what it sets. */
  private textStyle(style: MarkTextStyle, boldBase: boolean): string {
    const props: string[] = [];
    const resetsWeight = boldBase && style.bold === false;
    if (style.bold === true) props.push('bold: true');
    else if (resetsWeight) props.push('bold: false');
    if (style.italic === true) props.push('italic: true');
    if (style.underline === true) props.push('underline: true');
    if (style.fontFamily !== undefined) props.push(`fontFamily: ${str(style.fontFamily)}`);
    if (style.fontSize !== undefined) props.push(`fontSize: ${num(style.fontSize)}`);
    if (style.color !== undefined) props.push(`color: ${str(style.color)}`);
    if (style.align !== undefined) props.push(`align: ${str(style.align)}`);
    const value = `textStyle({ ${props.join(', ')} })`;
    const known = this.styles.get(value);
    if (known !== undefined) return known;
    this.imports.value(KIT, 'textStyle');
    const names = new Set(this.styles.values());
    const base = styleName(style, resetsWeight);
    let name = base;
    for (let n = 2; this.fields.taken(name) || names.has(name); n += 1) name = `${base}${n}`;
    this.styles.set(value, name);
    return name;
  }

  /** The text styles the module's mark text uses, one constant each. */
  stylesDeclaration(): string {
    if (this.styles.size === 0) return '';
    const decls = [...this.styles].map(([value, name]) => `const ${name} = ${value};`);
    const what = this.styledLabels ? 'the labels and tooltips' : 'the tooltips';
    return `${doc(`Text styles of ${what}, as the workbook sets them.`)}\n${decls.join('\n')}`;
  }

  private axis(axis: AxisSpec): string {
    this.imports.value(KIT, 'Axis');
    const props = [attr('field', this.ref(axis.field), true)];
    if (axis.untitled === true) props.push(attr('title', 'null', true));
    else if (axis.title !== undefined) props.push(attr('title', axis.title));
    if (axis.hidden === true) props.push(attr('visible', 'false', true));
    if (axis.min !== undefined) props.push(attr('min', bound(axis.min), true));
    if (axis.max !== undefined) props.push(attr('max', bound(axis.max), true));
    if (axis.excludeZero === true) props.push(attr('includeZero', 'false', true));
    if (axis.independent === true) props.push(attr('independent', true));
    if (axis.reversed === true) props.push(attr('reversed', true));
    if (axis.log === true) props.push(attr('scale', 'log'));
    if (axis.ticks?.kind === 'none') props.push(attr('majorTicks', 'false', true));
    else if (axis.ticks?.kind === 'fixed') {
      const t = axis.ticks;
      const parts = [`step: ${num(t.step)}`];
      if (t.origin !== undefined) parts.push(`origin: ${bound(t.origin)}`);
      if (t.unit !== undefined) parts.push(`unit: ${str(t.unit)}`);
      props.push(attr('majorTicks', `{ ${parts.join(', ')} }`, true));
    }
    const lines = (axis as AxisSpec & { readonly lines?: AxisLines }).lines ?? {};
    props.push(axisLine('ruler', lines.ruler, false), axisLine('ticks', lines.ticks, true), axisLine('grid', lines.grid, true));
    props.push(axisLine('zeroLine', lines.zero, false));
    if (axis.size !== undefined) props.push(attr('size', num(axis.size), true));
    return `<Axis${props.join('')} />`;
  }

  private header(header: HeaderSpec): string {
    this.imports.value(KIT, 'Header');
    const field = this.fields.field(header.field);
    const props = [attr('field', this.ref(header.field), true)];
    const label = header as HeaderSpec & HeaderLabel;
    if (label.fieldLabelHidden === true) props.push(attr('title', 'null', true));
    else if (label.fieldLabel !== undefined) props.push(attr('title', label.fieldLabel));
    if (header.hidden === true) props.push(attr('visible', 'false', true));
    if (header.height !== undefined) props.push(attr('height', num(header.height), true));
    if (header.width !== undefined) props.push(attr('width', num(header.width), true));
    const list = (members: readonly Member[]): string => `[${members.map((m) => memberLiteral(m, field.type)).join(', ')}]`;
    const first = header.order ?? [];
    if (header.orderLast !== undefined) {
      const placed = [...(first.length > 0 ? [`first: ${list(first)}`] : []), `last: ${list(header.orderLast)}`];
      props.push(attr('order', `{ ${placed.join(', ')} }`, true));
    } else if (first.length > 0) props.push(attr('order', list(first), true));
    if (header.sort !== undefined) props.push(attr('order', this.sort(header.sort), true));
    return `<Header${props.join('')} />`;
  }

  /** A computed order as the library's `{ by, ... }`, leaving out its defaults: ascending, a sum, over the whole view, ties ascending. */
  private sort(sort: HeaderSort): string {
    const parts = [`by: ${sort.by === 'member' ? str('member') : this.ref(sort.field)}`];
    if (sort.by === 'field' && sort.aggregate !== undefined) parts.push(`aggregate: ${str(sort.aggregate)}`);
    if (sort.direction === 'descending') parts.push(`direction: ${str('descending')}`);
    if (sort.by === 'field' && sort.nested === true) parts.push('nested: true');
    if (sort.by === 'field' && sort.ties === 'descending') parts.push(`ties: ${str('descending')}`);
    return `{ ${parts.join(', ')} }`;
  }

  private reference(reference: ReferenceSpec): string {
    const props = [attr('axis', this.ref(reference.axis), true)];
    if (reference.kind === 'line') {
      this.imports.value(KIT, 'ReferenceLine');
      props.push(attr('value', this.referenceValue(reference.value), true));
      if (reference.scope !== 'pane') props.push(attr('scope', reference.scope));
      if (reference.line !== undefined) props.push(...strokeProps(reference.line));
      return `<ReferenceLine${props.join('')} />`;
    }
    this.imports.value(KIT, 'ReferenceBand');
    props.push(attr('from', this.referenceValue(reference.from), true), attr('to', this.referenceValue(reference.to), true));
    if (reference.scope !== 'pane') props.push(attr('scope', reference.scope));
    props.push(attr('color', reference.fill), attr('opacity', reference.fillOpacity, true));
    if (reference.edges !== undefined) props.push(attr('edges', `{ ${strokeProps(reference.edges, true).join(', ')} }`, true));
    return `<ReferenceBand${props.join('')} />`;
  }

  private divider(divider: DividerSpec): string {
    this.imports.value(KIT, 'Divider');
    const props = [attr('shelf', divider.shelf)];
    if (divider.level !== 0) props.push(attr('level', num(divider.level), true));
    if (divider.edges !== (divider.level >= 1 ? 'both' : 'none')) props.push(attr('edges', divider.edges));
    if (divider.color !== undefined && divider.color.toLowerCase() !== DIVIDER_COLOR) props.push(attr('color', divider.color));
    if (divider.pattern !== undefined) props.push(attr('pattern', divider.pattern));
    return `<Divider${props.join('')} />`;
  }

  private referenceValue(value: ReferenceValueSpec): string {
    if (value.kind === 'constant') return num(value.value);
    if (value.kind === 'parameter') return referenceName(value.input);
    this.imports.value(KIT, value.function);
    return `${value.function}(${this.use({ field: value.field, continuous: true })})`;
  }
}

/** The local name of a parameter's value that a reference line or band is drawn at. */
function referenceName(input: string): string {
  return `${input}Reference`;
}

/** The parameters a chart's reference lines and bands are drawn at, in order of first use. */
function referenceInputs(chart: ChartSpec): string[] {
  const values = (chart.references ?? []).flatMap((r) => (r.kind === 'line' ? [r.value] : [r.from, r.to]));
  return [...new Set(values.flatMap((v) => (v.kind === 'parameter' ? [v.input] : [])))];
}

/** The lines of a component's body reading the parameters its reference lines are drawn at, so that a line follows its parameter. */
function referenceHooks(chart: ChartSpec, from: string, imports: Imports): string {
  return referenceInputs(chart)
    .map((input) => {
      imports.value(KIT, 'useInput');
      imports.value(KIT, 'inputReference');
      imports.value(relative(from, 'state/parameters'), 'parameters');
      return `  const ${referenceName(input)} = inputReference(useInput(parameters.${input})[0]);\n`;
    })
    .join('');
}

/** A stroke as JSX attributes, or as object properties; the library's defaults (width 1, solid) left out. */
function strokeProps(stroke: LineStyleSpec, object = false): string[] {
  const entries: [string, string | number | undefined, boolean][] = [
    ['color', stroke.color, false],
    ['opacity', stroke.opacity, true],
    ['width', stroke.width === 1 ? undefined : stroke.width, true],
    ['pattern', stroke.pattern === 'solid' ? undefined : stroke.pattern, false],
  ];
  return entries
    .filter(([, value]) => value !== undefined)
    .map(([name, value, expression]) => (object ? `${name}: ${typeof value === 'number' ? num(value) : str(String(value))}` : attr(name, value, expression)));
}

function bound(value: AxisBound): string {
  return value.kind === 'number' ? num(value.value) : dateLiteral(value.value);
}

/** An axis line's prop: `false` hides a line the library draws, a color, pattern or width restyles it, `true` draws one it does not. */
function axisLine(name: string, line: AxisLine | undefined, drawnByDefault: boolean): string {
  if (line === undefined) return '';
  if (line.kind === 'hidden') return drawnByDefault ? attr(name, 'false', true) : '';
  const style = [
    line.color === undefined ? '' : `color: ${str(line.color)}`,
    line.pattern === undefined ? '' : `pattern: ${str(line.pattern)}`,
    line.width === undefined ? '' : `width: ${num(line.width)}`,
  ].filter((s) => s !== '');
  if (style.length > 0) return attr(name, `{ ${style.join(', ')} }`, true);
  return drawnByDefault ? '' : attr(name, true);
}

const ALIGN_WORDS = {
  left: 'leftAligned',
  center: 'centered',
  right: 'rightAligned',
} as const;

/**
 * A text style's constant name, from what it sets: `bold`, then the font and size, then the colour,
 * then the alignment (`boldTableauSemibold9pt`, `text787878`).
 */
function styleName(style: MarkTextStyle, resetsWeight: boolean): string {
  const words: string[] = [];
  if (style.bold === true) words.push('bold');
  else if (resetsWeight) words.push('normal');
  if (style.italic === true) words.push('italic');
  if (style.underline === true) words.push('underlined');
  if (style.fontFamily !== undefined) words.push(...(style.fontFamily.match(/[A-Za-z0-9]+/g) ?? []));
  if (style.fontSize !== undefined) words.push(`${num(style.fontSize).replace('.', '_')}pt`);
  // Hex digits stay upper case so that `In` never runs into them ("InF47068", not "Inf47068").
  if (style.color !== undefined) words.push(`${words.length > 0 ? 'in' : 'text'}${style.color.replace('#', '').toUpperCase()}`);
  if (style.align !== undefined) words.push(ALIGN_WORDS[style.align]);
  const name = words.map((w, i) => (i === 0 ? w.charAt(0).toLowerCase() + w.slice(1) : w.charAt(0).toUpperCase() + w.slice(1))).join('');
  return name === '' ? 'plainText' : /^[0-9]/.test(name) ? `text${name}` : name;
}

/** The blockers, then the omissions, a placeholder names. */
function placeholderSheet(sheet: SheetModule, constructs: readonly Blocker[]): string {
  const imports = new Imports().type('react', 'ReactElement').value(relative(sheet.file, 'components/Unsupported'), 'Unsupported');
  const reasons = constructs.map((b) => str(reason(b)));
  return `${imports.toString()}

${doc(`Worksheet ${literal(sheet.name)}: drawn as a placeholder until the library can express it.`)}
export function ${sheet.component}(): ReactElement {
  return <Unsupported${attr('id', sheet.domId)}${attr('label', sheet.name)}${attr('reasons', `[${reasons.join(', ')}]`, true)} />;
}
`;
}
