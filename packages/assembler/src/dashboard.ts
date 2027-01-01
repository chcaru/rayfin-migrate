// Page modules: `src/dashboards/<Component>.tsx`, a fixed-size dashboard of absolutely placed
// zones, or `src/tabs/<Component>.tsx`, a worksheet published as a tab of its own, its view beside
// the columns of legends and controls Tableau gives a lone worksheet. Each zone draws a sheet, text,
// an image, a legend, a button, a control, or a placeholder. The states of its show/hide buttons are
// the component's own, the others test a parameter's value; the zones a state shows are drawn while
// it is on.

import { attr, doc, Imports, key, literal, num, relative, str } from './code.js';
import { formatCode, formatOf } from './formats.js';
import { isTab, pageSpec, type AppInput, type Border, type ButtonFace, type DashboardModule, type Edges, type FieldUseSpec, type FilterShown, type LayerSpec, type ScaleModule, type ToggleState, type ZoneModule, type ZoneRender } from './input.js';
import { measureNamesLegend, measureNamesMembers, type MeasureNamesBinding } from './measureNames.js';
import { filterInputs, parameterInputs, valueCode } from './module.js';
import { labelHooks, paragraphs, runStyle } from './text.js';

const KIT = '@rayfin-migrate/kit';

/** Emits one page module: a dashboard, or a worksheet's own tab. */
export function dashboardModule(input: AppInput, dashboard: DashboardModule, measureNames: ReadonlyMap<string, MeasureNamesBinding> = new Map()): string {
  const imports = new Imports().type('react', 'ReactElement').value(KIT, 'Dashboard');
  // The faces of the fonts its text names, which the library's styles name too.
  imports.effect(relative(dashboard.file, 'theme/fonts.css'));
  const states = (dashboard.toggles ?? []).map((t) => stateLine(input, dashboard.file, t, imports)).join('');
  const texts = dashboard.zones.flatMap((z) => (z.content.kind === 'text' ? [z.content.paragraphs] : []));
  const labels = labelHooks(input.inputs ?? [], texts, dashboard.file, imports);
  const zones = shownGroups(dashboard.zones).map(({ shownBy, zones: group }) => {
    const jsx = group.map((zone) => zoneJsx(input, dashboard, zone, imports, measureNames));
    if (shownBy === undefined) return jsx.join('\n');
    return jsx.length === 1 ? `{${shownBy} && ${jsx.join('')}}` : `{${shownBy} && (\n<>\n${jsx.join('\n')}\n</>\n)}`;
  });
  const { size: { width, height }, kind } = pageSpec(dashboard);
  const summary = kind === 'worksheet'
    ? `Worksheet ${literal(dashboard.name)} as a tab of its own: ${width} × ${height} px, its cards where Tableau puts them.`
    : `Dashboard ${literal(dashboard.name)}: ${width} × ${height} px, zones at absolute positions as the workbook lays them out.`;
  const body = selectionScope(input, dashboard, imports, zones.join('\n'));
  return `${imports.toString()}

${doc(summary)}
export function ${dashboard.component}(): ReactElement {
${states}${labels}  return (
    <Dashboard${attr('id', dashboard.domId)}${attr('width', width, true)}${attr('height', height, true)}>
      ${body}
    </Dashboard>
  );
}
`;
}

/** A published worksheet tab has no dashboard peers. */
function selectionScope(input: AppInput, dashboard: DashboardModule, imports: Imports, body: string): string {
  if (isTab(dashboard)) return body;
  const inZones = new Set(dashboard.zones.flatMap((z) => z.content.kind === 'sheet' ? [z.content.sheet] : []));
  if (!(input.selections ?? []).some((selection) => inZones.has(selection.sheet))) return body;
  const drawn = input.sheets.filter((s) => inZones.has(s.id));
  const array = (values: readonly string[]): string => `[${values.map(str).join(', ')}]`;
  const groups = dashboard.coSources ?? [];
  const coSources = groups.length === 0 ? '' : attr('coSources', `[${groups.map(array).join(', ')}]`, true);
  const tests = drawn.flatMap((s) => shownTest(input, dashboard, s.id).map((test) => `${key(s.domId)}: () => ${test}`));
  const shown = tests.length === 0 ? '' : attr('shown', `{ ${tests.join(', ')} }`, true);
  imports.value(KIT, 'SelectionScope');
  return `<SelectionScope${attr('sheets', array(drawn.map((s) => s.domId)), true)}${coSources}${shown}>\n${body}\n</SelectionScope>`;
}

/** The test that `sheet` is drawn here, when its marks only set parameters that keep their value and one of those decides it; none for another sheet. */
function shownTest(input: AppInput, { toggles = [], zones }: DashboardModule, sheet: string): string[] {
  const selection = input.selections?.find((s) => s.sheet === sheet);
  if (selection === undefined || selection.once === true) return [];
  const sets = (input.actions ?? []).flatMap((a) => (a.kind === 'parameter' && a.clearing.kind === 'keep' && selection.actions.includes(a.export) ? [a.parameter] : []));
  const placed = zones.filter((z) => z.content.kind === 'sheet' && z.content.sheet === sheet);
  const states = placed.flatMap(({ shownBy }) => toggles.flatMap(({ name, follows }) => (name === shownBy && follows !== undefined ? [{ name, follows }] : [])));
  if (sets.length < selection.actions.length || states.length < placed.length || !states.some(({ follows }) => sets.includes(follows.input))) return [];
  return [states.map(({ name, follows }) => followTest(input, name, follows, `parameters.${follows.input}.get()`)).join(' || ')];
}

/** The line that declares a show/hide state: the page's own, or a test of the parameter it follows. */
function stateLine(input: AppInput, from: string, { name, follows, initiallyShown }: ToggleState, imports: Imports): string {
  if (follows === undefined) {
    imports.value('react', 'useState');
    return `  const [${name}, ${setter(name)}] = useState(${String(initiallyShown)});\n`;
  }
  imports.value(KIT, 'oneOf', 'useInput').value(relative(from, 'state/parameters'), 'parameters');
  return `  const ${name} = ${followTest(input, name, follows, `useInput(parameters.${follows.input})[0]`)};\n`;
}

/** Whether the value `read` gives of the parameter that the state `name` follows shows its zones. */
function followTest({ inputs = [] }: AppInput, name: string, follows: NonNullable<ToggleState['follows']>, read: string): string {
  const parameter = parameterInputs(inputs).find((p) => p.key === follows.input);
  if (parameter === undefined) throw new Error(`no parameter ${follows.input} for the state ${name}`);
  return `oneOf(${read}, [${follows.values.map((v) => valueCode(parameter.input.valueType, v)).join(', ')}])`;
}

/** The setter of a show/hide state, as `useState` gives it: `set<State>`. */
function setter(state: string): string {
  return `set${state.charAt(0).toUpperCase()}${state.slice(1)}`;
}

/** Zones in drawing order, consecutive zones shown by the same state together. */
function shownGroups(zones: readonly ZoneModule[]): { shownBy: string | undefined; zones: ZoneModule[] }[] {
  const groups: { shownBy: string | undefined; zones: ZoneModule[] }[] = [];
  for (const zone of zones) {
    const last = groups.at(-1);
    if (last !== undefined && last.shownBy === zone.shownBy) last.zones.push(zone);
    else groups.push({ shownBy: zone.shownBy, zones: [zone] });
  }
  return groups;
}

function zoneJsx(input: AppInput, dashboard: DashboardModule, zone: ZoneModule, imports: Imports, measureNames: ReadonlyMap<string, MeasureNamesBinding>): string {
  imports.value(KIT, 'Zone');
  const { frame } = zone;
  const props = [attr('id', zone.domId), attr('rect', `[${[zone.rect.x, zone.rect.y, zone.rect.width, zone.rect.height].map(num).join(', ')}]`, true)];
  const margin = edges(frame.margin);
  if (margin !== undefined) props.push(attr('margin', margin, true));
  if (frame.border !== undefined && frame.border.width > 0) props.push(attr('border', border(frame.border), true));
  const padding = edges(frame.padding);
  if (padding !== undefined) props.push(attr('padding', padding, true));
  if (frame.background !== undefined) props.push(attr('background', frame.background));
  const child = content(input, dashboard, zone, imports, measureNames);
  return child === undefined ? `<Zone${props.join('')} />` : `<Zone${props.join('')}>\n${child}\n</Zone>`;
}

/** Edges as one number when all four agree; undefined when all are zero. */
function edges(value: Edges): string | undefined {
  const { top, right, bottom, left } = value;
  if (top === 0 && right === 0 && bottom === 0 && left === 0) return undefined;
  if (top === right && right === bottom && bottom === left) return num(top);
  return `[${[top, right, bottom, left].map(num).join(', ')}]`;
}

function border(value: Border): string {
  const style = value.style === 'dashed' || value.style === 'dotted' ? `, style: ${str(value.style)}` : '';
  return `{ width: ${num(value.width)}, color: ${str(value.color ?? '#000000')}${style} }`;
}

/** The zone kinds `content` draws; any other kind draws the named placeholder. */
export const ZONE_KINDS: ReadonlySet<string> = new Set<ZoneRender['kind']>([
  'frame', 'sheet', 'text', 'image', 'legend', 'fieldLegend', 'navigationButton',
  'showHideButton', 'parameterControl', 'filterControl', 'placeholder',
]);

function content(input: AppInput, dashboard: DashboardModule, zone: ZoneModule, imports: Imports, measureNames: ReadonlyMap<string, MeasureNamesBinding>): string | undefined {
  const from = dashboard.file;
  const render = zone.content;
  const kind: string = render.kind;
  switch (render.kind) {
    case 'frame':
      return undefined;
    case 'sheet': {
      const sheet = input.sheets.find((s) => s.id === render.sheet);
      if (sheet === undefined) throw new Error(`zone ${zone.domId}: no sheet ${render.sheet}`);
      imports.value(relative(from, sheet.file), sheet.component);
      return `<${sheet.component}${render.untitled === true ? ' untitled' : ''}${render.standard === true ? ' standard' : ''} />`;
    }
    case 'text':
      imports.value(KIT, 'TextBlock');
      return `<TextBlock${attr('id', zone.domId)}${attr('paragraphs', paragraphs(render.paragraphs), true)} />`;
    case 'image': {
      const props = [attr('id', zone.domId), attr('src', asset(input, from, render.asset, imports), true), ' alt=""'];
      if (render.fit !== 'fit') props.push(attr('fit', render.fit));
      if (render.center) props.push(attr('center', true));
      imports.value(KIT, 'ImageZone');
      return `<ImageZone${props.join('')} />`;
    }
    case 'legend': {
      const scale = (input.scales ?? []).find((s) => s.name === render.scale);
      if (scale === undefined) throw new Error(`zone ${zone.domId}: no scale ${render.scale}`);
      const query = input.queries.find((q) => q.name === scale.query);
      if (query === undefined) throw new Error(`scale ${scale.name}: no query ${scale.query}`);
      const binding = measureNamesLegend(scale, measureNames);
      const component = binding === undefined ? 'SheetLegend' : 'SheetMeasureNamesLegend';
      imports.value(relative(from, 'components/SheetLegend'), component);
      imports.value(relative(from, `queries/${query.name}`), query.export);
      imports.value(relative(from, scale.file), scale.name);
      const fields = new Set(query.fields.map((f) => f.key));
      const keys = legendMeasures(input, scale.sheet, (l) => (l.color?.kind === 'categorical' || l.color?.kind === 'ramp') && l.color.scale === scale.name);
      // A measure that is not a field of the query (none today) would leave the legend no rows to go by.
      const measures = keys.every((key) => fields.has(key)) ? keys.map((key) => `${query.export}.fields.${key}`) : [];
      const measuresAttr = measures.length > 0 ? attr('measures', `[${measures.join(', ')}]`, true) : '';
      const opacity = legendOpacity(input, scale);
      const opacityAttr = opacity === undefined ? '' : attr('opacity', num(opacity), true);
      const titleAttr = render.untitled === true ? attr('title', 'null', true) : render.title !== undefined ? attr('title', paragraphs(render.title), true) : '';
      let bindingAttrs = '';
      if (binding !== undefined) {
        imports.value(relative(from, 'state/filters'), 'filters');
        bindingAttrs = attr('filter', `filters.${binding.filter}`, true) + attr('members', measureNamesMembers(binding), true);
      }
      return `<${component}${attr('id', zone.domId)}${attr('query', query.export, true)}${attr('scale', scale.name, true)}${measuresAttr}${opacityAttr}${titleAttr}${bindingAttrs} />`;
    }
    case 'fieldLegend': {
      const sheet = input.sheets.find((s) => s.id === render.sheet);
      const query = input.queries.find((q) => q.name === sheet?.query);
      if (sheet === undefined || query === undefined) throw new Error(`zone ${zone.domId}: no sheet ${render.sheet} with a query`);
      const by = (l: LayerSpec): FieldUseSpec | undefined => (render.channel === 'size' ? l.size : l.shape);
      const layer = sheet.chart?.layers.find((l) => by(l)?.field === render.field);
      const use = layer === undefined ? undefined : by(layer);
      if (layer === undefined || use === undefined) throw new Error(`zone ${zone.domId}: no layer of ${sheet.name} by ${render.field}`);
      const component = render.channel === 'size' ? 'SheetSizeLegend' : 'SheetShapeLegend';
      imports.value(relative(from, 'components/SheetLegend'), component);
      imports.value(relative(from, `queries/${query.name}`), query.export);
      const field = `${query.export}.fields.${render.field}.${use.continuous ? 'continuous' : 'discrete'}`;
      const keys = legendMeasures(input, sheet.id, (l) => by(l)?.field === render.field);
      const fields = new Set(query.fields.map((f) => f.key));
      const measures = keys.every((key) => fields.has(key)) ? keys.map((key) => `${query.export}.fields.${key}`) : [];
      const measuresAttr = measures.length > 0 ? attr('measures', `[${measures.join(', ')}]`, true) : '';
      const markAttr = render.channel === 'size' ? attr('mark', layer.mark) : '';
      const titleAttr = render.untitled === true ? attr('title', 'null', true) : render.title !== undefined ? attr('title', paragraphs(render.title), true) : '';
      return `<${component}${attr('id', zone.domId)}${attr('query', query.export, true)}${attr('field', field, true)}${markAttr}${measuresAttr}${titleAttr} />`;
    }
    case 'navigationButton': {
      const target = input.dashboards.find((d) => d.id === render.dashboard);
      if (target === undefined) throw new Error(`zone ${zone.domId}: no dashboard ${render.dashboard}`);
      imports.value(KIT, 'NavigationButton');
      const face = faceProps(input, from, render.face, imports)
        .map(([name, value, expression]) => attr(name, value, expression))
        .join('');
      return `<NavigationButton${attr('id', zone.domId)}${attr('to', target.domId)}${face} />`;
    }
    case 'showHideButton': {
      imports.value(KIT, 'ShowHideButton');
      const props = [attr('id', zone.domId), attr('shown', render.toggle, true), attr('onToggle', setter(render.toggle), true)];
      for (const [name, face] of [['whenShown', render.whenShown], ['whenHidden', render.whenHidden]] as const) {
        const entries = faceProps(input, from, face, imports);
        if (entries.length > 0) props.push(attr(name, `{ ${entries.map(([k, v, expression]) => `${k}: ${expression ? v : str(v)}`).join(', ')} }`, true));
      }
      return `<ShowHideButton${props.join('')} />`;
    }
    case 'parameterControl': {
      const parameter = parameterInputs(input.inputs ?? []).find((p) => p.key === render.input);
      if (parameter === undefined) throw new Error(`zone ${zone.domId}: no parameter ${render.input}`);
      imports.value(KIT, 'ParameterControl');
      imports.value(relative(from, 'state/parameters'), 'parameters');
      const props = [attr('id', zone.domId), attr('input', `parameters.${parameter.key}`, true), attr('mode', render.mode)];
      const aliases = (render.aliases ?? []).map((a) => `[${valueCode(parameter.input.valueType, a.value)}, ${str(a.label)}]`);
      if (aliases.length > 0) props.push(attr('aliases', `[${aliases.join(', ')}]`, true));
      if (render.untitled === true) props.push(attr('title', ''));
      else if (render.title !== undefined) props.push(attr('title', render.title));
      return `<ParameterControl${props.join('')} />`;
    }
    case 'filterControl': {
      const ref = render.tableauId === undefined ? undefined : formatOf({ type: 'number', tableauId: render.tableauId });
      const format = ref === undefined ? undefined : () => formatCode(ref, (name) => imports.value(KIT, name));
      if (render.input === undefined) return filterControl(zone.domId, render, imports, format);
      const filter = filterInputs(input.inputs ?? []).find((f) => f.key === render.input);
      if (filter === undefined) throw new Error(`zone ${zone.domId}: no filter ${render.input}`);
      imports.value(KIT, 'FilterControl');
      imports.value(relative(from, 'state/filters'), 'filters');
      const props = [attr('id', zone.domId), attr('filter', `filters.${filter.key}`, true), attr('mode', render.mode)];
      if (format !== undefined) props.push(attr('format', format(), true));
      if (render.multiple) props.push(attr('multiple', true));
      if (render.search) props.push(attr('search', true));
      if (render.untitled === true) props.push(attr('title', ''));
      else if (render.title !== filter.input.caption) props.push(attr('title', render.title));
      if (render.measures !== undefined) {
        const members = render.measures.map(({ id, label }) => `{ value: ${str(id)}, label: ${str(label)} }`);
        props.push(attr('members', `[${members.join(', ')}]`, true));
      } else if (render.domain !== undefined) {
        const domain = (input.domains ?? []).find((d) => d.query.name === render.domain);
        if (domain === undefined) throw new Error(`zone ${zone.domId}: no domain query ${render.domain}`);
        imports.value(relative(from, `queries/${domain.query.name}`), domain.query.export);
        props.push(attr('domain', domain.query.export, true));
        if (domain.form !== 'database' && filter.input.shape === 'range' && (render.mode === 'dropdown' || render.mode === 'list')) {
          props.push(attr('relevant', true));
        }
      }
      return `<FilterControl${props.join('')} />`;
    }
    case 'placeholder':
      imports.value(relative(from, 'components/Unsupported'), 'Unsupported');
      return `<Unsupported${attr('id', zone.domId)}${attr('label', render.label)} />`;
    default:
      imports.value(relative(from, 'components/Unsupported'), 'Unsupported');
      return `<Unsupported${attr('id', zone.domId)}${attr('label', `Unsupported zone kind: ${kind}`)} />`;
  }
}

/**
 * A filter control no filter of the store holds, in the workbook's saved state. It takes no
 * `onChange`: it shows the saved state and cannot be changed, and counts as a placeholder.
 */
function filterControl(id: string, render: Extract<ZoneRender, { kind: 'filterControl' }>, imports: Imports, format?: () => string): string {
  const { shown } = render;
  const common = `${attr('id', id)} kind="filter"${attr('title', render.untitled === true ? '' : render.title)}`;
  const search = render.search ? attr('search', true) : '';
  const label = (value: string): string => (format !== undefined && /^\d+$/u.test(value) ? `${format()}.format(${Number(value)})` : str(value));
  const numbers = shown.kind === 'range' ? [shown.min, shown.max].map((b) => (b === undefined || b.trim() === '' ? NaN : Number(b))) : [];
  if (render.mode === 'slider' && numbers.length === 2 && numbers.every(Number.isFinite)) {
    imports.value(KIT, 'RangeControl');
    const [min, max] = numbers.map(num);
    const formatter = format === undefined ? '' : attr('format', `(value) => ${format()}.format(value)`, true);
    return `<RangeControl${common}${attr('min', min, true)}${attr('max', max, true)}${attr('value', `[${min}, ${max}]`, true)}${formatter} />`;
  }
  if (render.mode === 'slider') {
    imports.value(KIT, 'SliderControl');
    return `<SliderControl${common}${search} min={0} max={0} value={0}${attr('format', `() => ${label(memberShown(shown))}`, true)} />`;
  }
  const members =
    shown.kind === 'members' ? shown.members : shown.kind === 'range' ? [...new Set([shown.min, shown.max].filter((b) => b !== undefined))] : [];
  if (render.mode === 'dropdown' || render.mode === 'list') {
    imports.value(KIT, 'SelectControl');
    // A range of members keeps its two ends and whatever lies between them.
    const value = shown.kind === 'all' ? 'null' : shown.kind === 'members' && shown.exclude === true ? '[]' : `[${members.map(str).join(', ')}]`;
    const props = [common, attr('mode', render.mode)];
    if (render.multiple) props.push(attr('multiple', true));
    if (render.mode === 'list' && render.search) props.push(attr('search', true));
    if (format === undefined) imports.value(KIT, 'textOptions');
    const options = format === undefined
      ? `textOptions([${members.map(str).join(', ')}])`
      : `[${members.map((m) => `{ value: ${str(m)}, label: ${label(m)} }`).join(', ')}]`;
    props.push(attr('options', options, true), attr('value', value, true));
    return `<SelectControl${props.join('')} />`;
  }
  imports.value(KIT, 'TypeInControl');
  if (format !== undefined) {
    const separator = shown.kind === 'range' ? ' to ' : ', ';
    return `<TypeInControl${common}${attr('value', `[${members.map(label).join(', ')}].join(${str(separator)})`, true)} />`;
  }
  return `<TypeInControl${common}${attr('value', shownText(shown))} />`;
}

/** The saved state of a filter as the text a type-in box or a slider's readout shows. */
function shownText(shown: FilterShown): string {
  switch (shown.kind) {
    case 'all':
      return '';
    case 'members':
      return shown.members.join(', ');
    case 'range':
      return [shown.min, shown.max].filter((b) => b !== undefined).join(' to ');
  }
}

/** What a single-value slider shows for the saved state: its one member, else `(All)` or `(Multiple values)`. */
function memberShown(shown: FilterShown): string {
  if (shown.kind === 'all') return '(All)';
  if (shown.kind === 'members' && shown.exclude !== true && shown.members.length === 1) return shown.members[0]!;
  if (shown.kind === 'range' && shown.min !== undefined && shown.min === shown.max) return shown.min;
  return '(Multiple values)';
}

/**
 * The measures of the layers of a sheet a legend describes, as the kit's legend `measures` takes them: each
 * layer's own measure, or every continuous field on the shelves for a layer drawn in every pane.
 */
function legendMeasures(input: AppInput, sheetId: string, describes: (layer: LayerSpec) => boolean): string[] {
  const chart = input.sheets.find((s) => s.id === sheetId)?.chart;
  if (chart === undefined) return [];
  const shelves = [...(chart.rows ?? []), ...(chart.columns ?? [])].flatMap((item) =>
    item.kind === 'dualAxis' ? [item.primary, item.secondary] : item.kind === 'continuous' ? [item.field] : [],
  );
  const layers = chart.layers.filter(describes);
  return [...new Set(layers.flatMap((l) => (l.measure === undefined ? shelves : [l.measure])))];
}

/**
 * The opacity a color legend draws its swatches at: that of its sheet's layers colored by a categorical
 * scale, when they share one below 1. A ramp, and layers that differ, are drawn solid: no capture shows
 * how Tableau draws either.
 */
export function legendOpacity(input: AppInput, scale: ScaleModule): number | undefined {
  const layers = (input.sheets.find((s) => s.id === scale.sheet)?.chart?.layers ?? []).filter((l) => l.color?.kind === 'categorical' && l.color.scale === scale.name);
  const opacities = new Set(layers.map((l) => l.opacity ?? 1));
  const [only] = opacities;
  return opacities.size === 1 && only !== undefined && only < 1 ? only : undefined;
}

/** Imports an asset of the app into the module `from`; the name it is imported under. */
function asset(input: AppInput, from: string, file: string, imports: Imports): string {
  const found = (input.assets ?? []).find((a) => a.file === file);
  if (found === undefined) throw new Error(`${from}: no asset ${file}`);
  imports.default(relative(from, `assets/${found.file}`), found.name);
  return found.name;
}

/** A button face as the kit's `ButtonFace` properties: name, value, and whether the value is an expression. */
function faceProps(input: AppInput, from: string, face: ButtonFace, imports: Imports): [string, string, boolean][] {
  const props: [string, string, boolean][] = [];
  if (face.caption !== undefined) {
    props.push(['caption', face.caption.text, false]);
    const style = runStyle(face.caption);
    if (style.length > 0) props.push(['style', `{ ${style.join(', ')} }`, true]);
  }
  if (face.image !== undefined) props.push(['image', asset(input, from, face.image, imports), true]);
  if (face.tooltip !== undefined) props.push(['tooltip', face.tooltip, false]);
  return props;
}
