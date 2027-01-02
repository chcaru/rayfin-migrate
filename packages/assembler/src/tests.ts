// Render tests: `src/__tests__/<Page>.test.tsx`, one per dashboard or worksheet tab, built from the
// plans and run against the fixtures. They pin what the workbook shows: the page's size and zones, each chart's shelves,
// marks and channels, and the text, image, KPI and legend components.

import { doc, Imports, relative, str, templateText } from './code.js';
import { isTab, pageSpec, type AppInput, type ChartSpec, type DashboardModule, type FieldUseSpec, type LayerSpec, type Literal, type QueryModule, type ShelfItem, type ZoneModule } from './input.js';
import { parameterInputs, valueCode } from './module.js';
import { readsUnwritten } from './query.js';
import { composite, type SheetRendering } from './select.js';
import { labelArgs } from './text.js';

const KIT = '@rayfin-migrate/kit';

type Binding = readonly [channel: string, field: string, kind: 'discrete' | 'continuous'];

/** The bindings a layer reports, in the order the grammar lists them. */
export function layerBindings(input: AppInput, layer: LayerSpec): Binding[] {
  const out: Binding[] = [];
  const use = (channel: string, u: FieldUseSpec): void => {
    out.push([channel, u.field, u.continuous ? 'continuous' : 'discrete']);
  };
  const color = layer.color;
  if (color?.kind === 'field') use('color', { field: color.field, continuous: color.continuous });
  if (color?.kind === 'categorical' || color?.kind === 'ramp') {
    const scale = (input.scales ?? []).find((s) => s.name === color.scale);
    // A combination is reported as its fields, as Tableau lists each field on Color.
    if (scale?.combination !== undefined) for (const field of scale.combination) use('color', { field, continuous: false });
    else if (scale !== undefined) use('color', { field: scale.field, continuous: color.kind === 'ramp' });
  }
  if (layer.size !== undefined) use('size', layer.size);
  if (layer.shape !== undefined) use('shape', layer.shape);
  for (const u of layer.label ?? []) use('label', u);
  for (const u of layer.tooltip ?? []) use('tooltip', u);
  for (const u of layer.detail ?? []) use('detail', u);
  if (layer.path !== undefined) use('path', layer.path);
  if (layer.angle !== undefined) use('angle', layer.angle);
  return out;
}

/** A shelf as the grammar reports it: dual axes as their two fields. */
export function shelfFields(items: readonly ShelfItem[]): (readonly [string, 'discrete' | 'continuous'])[] {
  return items.flatMap((item): (readonly [string, 'discrete' | 'continuous'])[] =>
    item.kind === 'dualAxis'
      ? [
          [item.primary, 'continuous'],
          [item.secondary, 'continuous'],
        ]
      : [[item.field, item.kind]],
  );
}

/** The helper the render tests wait with, under `src/`. */
export const DRAWING = '__tests__/drawing';

/**
 * `src/__tests__/drawing.ts`: waits until a page has finished drawing, so that a test asserts once
 * on what was drawn. A dashboard of many charts takes seconds to draw under jsdom, and far longer
 * on a machine busy with other work, so the wait follows the drawing itself, with a ceiling only
 * for a page that never finishes; its message ("had not drawn after") is how G6 tells a machine
 * too busy to finish from a page drawn wrong.
 */
export const DRAWING_HELPER = `import { snapshot } from '${KIT}';
import { waitFor } from '@testing-library/react';

/** How long a test waits for a page to finish drawing: long enough for a loaded machine, so that reaching it means something never drew. */
export const DRAW_CEILING = 60_000;

/** Waits until each chart named has rendered or failed. */
export function sheetsDrawn(container: HTMLElement, ids: readonly string[]): Promise<void> {
  return untilDrawn(container, 'sheets', ids, () => snapshot().charts.filter((chart) => chart.status !== 'pending'));
}

/** Waits until each component named is shown. */
export function componentsShown(container: HTMLElement, ids: readonly string[]): Promise<void> {
  return untilDrawn(container, 'components', ids, () => snapshot().components);
}

/**
 * Waits until nothing named is still drawing: each has drawn, or its zone shows that its query
 * failed or was not served, which no wait changes. If the ceiling passes first, the error says how
 * many had not drawn and which.
 */
async function untilDrawn(container: HTMLElement, noun: string, ids: readonly string[], drawn: () => readonly { readonly id: string }[]): Promise<void> {
  const wontDraw = (id: string): boolean =>
    container.querySelector(\`[data-rfm-zone="\${id}"] [role="alert"]:not([data-rfm-failure]), [data-rfm-zone="\${id}"] [role="status"]\`) !== null;
  const stillDrawing = (): string[] => {
    const done = new Set(drawn().map(({ id }) => id));
    return ids.filter((id) => !done.has(id) && !wontDraw(id));
  };
  await waitFor(
    () => {
      if (stillDrawing().length > 0) throw new Error('still drawing');
    },
    {
      timeout: DRAW_CEILING,
      onTimeout: () => {
        const left = stillDrawing();
        return new Error(\`\${left.length} of \${ids.length} \${noun} had not drawn after \${DRAW_CEILING / 1000} s: \${left.join(', ')}\`);
      },
    },
  );
}
`;

/** Emits the render test of one dashboard, and whether it waits for the page to draw (with {@link DRAWING_HELPER}). */
export function dashboardTest(input: AppInput, dashboard: DashboardModule, renderings: ReadonlyMap<string, SheetRendering>): { readonly code: string; readonly waits: boolean } {
  const file = `__tests__/${dashboard.component}.test`;
  const imports = new Imports()
    .value(KIT, 'QueryProvider')
    .value('@testing-library/react', 'render')
    .value('vitest', 'describe', 'expect', 'it')
    .value(relative(file, dashboard.file), dashboard.component)
    .value(relative(file, 'fixture/executor'), 'fixtureExecutor');

  const charts: ChartExpectation[] = [];
  const components: { readonly kind: string; readonly id: string }[] = [];
  const texts: string[] = [];
  const buttons: string[] = [];
  const controls: string[] = [];
  const seen = new Set<string>();
  const toggles = dashboard.toggles ?? [];
  /** Whether a zone is drawn, with the show/hide state `flipped` switched from how the dashboard opens. */
  const drawn = (zone: ZoneModule, flipped?: string): boolean =>
    zone.shownBy === undefined || (toggles.find((t) => t.name === zone.shownBy)?.initiallyShown ?? false) !== (zone.shownBy === flipped);
  const opening = dashboard.zones.filter((zone) => drawn(zone));
  for (const zone of opening) {
    const content = zone.content;
    if (content.kind === 'sheet') {
      const sheet = input.sheets.find((s) => s.id === content.sheet);
      const rendering = sheet === undefined ? undefined : renderings.get(sheet.id);
      if (sheet === undefined || rendering === undefined || seen.has(sheet.id)) continue;
      seen.add(sheet.id);
      // A chart over the library's mark budget draws its first rows here as in the app, so no sheet is too large to test.
      if (rendering.layer !== 'placeholder' && (rendering.layer === 'grammar' || composite(rendering)?.grammar === true)) {
        charts.push(chartExpectation(input, sheet.domId, rendering.chart));
      }
      if (rendering.layer === 'composite' && 'kpi' in rendering) components.push({ kind: 'kpi', id: sheet.domId });
    } else if (content.kind === 'text') {
      components.push({ kind: 'text', id: zone.domId });
      // A parameter's value is expected as the library labels it, so the test and the text agree on its format.
      const shows = content.paragraphs.some((p) => (p.runs ?? []).some((r) => r.input !== undefined));
      if (shows) {
        imports.value(KIT, 'parameterLabel').value(relative(file, 'state/parameters'), 'parameters');
        const text = content.paragraphs
          .map((p) => (p.runs ?? []).map((r) => (r.input === undefined ? templateText(r.text) : `\${parameterLabel(${labelArgs(input.inputs ?? [], { ...r, input: r.input })})}`)).join(''))
          .join('\\n');
        texts.push(`[${str(zone.domId)}, \`${text}\`]`);
      } else {
        const text = content.paragraphs.map((p) => (p.runs ?? []).map((r) => r.text).join('')).join('\n');
        texts.push(`[${str(zone.domId)}, ${str(text)}]`);
      }
    } else if (content.kind === 'image') {
      components.push({ kind: 'image', id: zone.domId });
    } else if (content.kind === 'legend') {
      components.push({ kind: 'color-legend', id: zone.domId });
    } else if (content.kind === 'fieldLegend') {
      components.push({ kind: `${content.channel}-legend`, id: zone.domId });
    } else if (content.kind === 'navigationButton') {
      components.push({ kind: 'button', id: zone.domId });
      const target = input.dashboards.find((d) => d.id === content.dashboard);
      buttons.push(`[${str(zone.domId)}, ${str('navigate')}, ${target === undefined ? 'null' : str(target.domId)}]`);
    } else if (content.kind === 'showHideButton') {
      components.push({ kind: 'button', id: zone.domId });
      const shown = toggles.find((t) => t.name === content.toggle)?.initiallyShown ?? false;
      buttons.push(`[${str(zone.domId)}, ${str('toggle')}, ${String(shown)}]`);
    } else if (content.kind === 'parameterControl' || content.kind === 'filterControl') {
      components.push({ kind: 'control', id: zone.domId });
      const title =
        content.untitled === true
          ? ''
          : content.kind === 'filterControl'
            ? content.title
            : (content.title ?? parameterInputs(input.inputs ?? []).find((p) => p.key === content.input)?.input.caption);
      controls.push(`[${str(zone.domId)}, ${str(content.kind === 'filterControl' ? 'filter' : 'parameter')}, ${title === undefined ? 'null' : str(title)}]`);
    }
  }
  const zoneIds = opening.map((z) => str(z.domId));
  const { width, height } = pageSpec(dashboard).size;

  const cases = [
    `  it('places every zone where the workbook does', () => {
    const container = renderDashboard();
    const dashboard = container.querySelector<HTMLElement>(${str(`[data-rfm-dashboard="${dashboard.domId}"]`)});
    expect([dashboard?.style.width, dashboard?.style.height]).toEqual([${str(`${width}px`)}, ${str(`${height}px`)}]);
    expect([...container.querySelectorAll('[data-rfm-zone]')].map((zone) => zone.getAttribute('data-rfm-zone'))).toEqual([${zoneIds.join(', ')}]);
  });`,
  ];
  const waits = charts.length > 0 || components.length > 0;
  if (waits) imports.value(KIT, 'disableProbe', 'enableProbe', 'snapshot').value('vitest', 'afterEach').value(relative(file, DRAWING), 'DRAW_CEILING');
  if (charts.length > 0) {
    imports.value(relative(file, DRAWING), 'sheetsDrawn');
    cases.push(`  it('draws each sheet with the shelves, marks and channels of the workbook', async () => {
    enableProbe();
    await sheetsDrawn(renderDashboard(), [${charts.map((c) => str(c.id)).join(', ')}]);
    const failed = snapshot().charts.flatMap((chart) => (chart.error === null ? [] : [chart.id + ': ' + chart.error])).join('; ');
    expect(snapshot().charts.map((chart) => [chart.id, chart.status]), failed).toEqual([${charts.map((c) => `[${str(c.id)}, 'rendered']`).join(', ')}]);
    const grammar = new Map(snapshot().charts.map((chart) => [chart.id, chart.grammar]));
    ${charts.map((c) => c.grammar).join('\n')}
  });`);
  }
  if (components.length > 0) {
    const textCheck =
      texts.length === 0
        ? ''
        : `
    const texts = snapshot().components.flatMap((component) => (component.kind === 'text' ? [[component.id, component.content.text]] : []));
    expect(texts).toEqual([${texts.join(', ')}]);`;
    const buttonCheck =
      buttons.length === 0
        ? ''
        : `
    const buttons = snapshot().components.flatMap((component) =>
      component.kind === 'button' ? [[component.id, component.content.action, component.content.action === 'navigate' ? component.content.target : component.content.shown]] : [],
    );
    expect(buttons).toEqual([${buttons.join(', ')}]);`;
    const controlCheck =
      controls.length === 0
        ? ''
        : `
    const controls = snapshot().components.flatMap((component) => (component.kind === 'control' ? [[component.id, component.content.kind, component.content.title]] : []));
    expect(controls).toEqual([${controls.join(', ')}]);`;
    imports.value(relative(file, DRAWING), 'componentsShown');
    cases.push(`  it('shows the text, images, KPI cards, legends and buttons of the workbook', async () => {
    enableProbe();
    await componentsShown(renderDashboard(), [${components.map((c) => str(c.id)).join(', ')}]);
    expect(snapshot().components.map((component) => [component.kind, component.id])).toEqual([${components.map((c) => `[${str(c.kind)}, ${str(c.id)}]`).join(', ')}]);${textCheck}${buttonCheck}${controlCheck}
  });`);
  }
  for (const toggle of toggles) {
    const button = dashboard.zones.find((z) => z.content.kind === 'showHideButton' && z.content.toggle === toggle.name);
    if (button === undefined || !drawn(button)) continue;
    imports.value('@testing-library/react', 'fireEvent');
    const after = dashboard.zones.filter((zone) => drawn(zone, toggle.name)).map((z) => str(z.domId));
    cases.push(`  it(${str(`${toggle.initiallyShown ? 'hides' : 'shows'} the zones of ${button.domId} when it is pressed`)}, () => {
    const container = renderDashboard();
    fireEvent.click(container.querySelector(${str(`[data-rfm-button="${button.domId}"]`)}) ?? expect.unreachable(${str(`no button ${button.domId}`)}));
    expect([...container.querySelectorAll('[data-rfm-zone]')].map((zone) => zone.getAttribute('data-rfm-zone'))).toEqual([${after.join(', ')}]);
  });`);
  }

  for (const { key, input: parameter } of parameterInputs(input.inputs ?? [])) {
    const written = (value: Literal): string => valueCode(parameter.valueType, value);
    const shows = new Map(toggles.flatMap((t) => (t.follows?.input === key ? [[t.name, t.follows.values.map(written)] as const] : [])));
    const saved = written(parameter.default);
    for (const value of new Set([...shows.values()].flat())) {
      if (value === saved) continue;
      imports.value('@testing-library/react', 'act').value(relative(file, 'state/parameters'), 'parameters');
      const after = dashboard.zones.filter((zone) => shows.get(zone.shownBy ?? '')?.includes(value) ?? drawn(zone));
      // A zone that opens here is also expected in its own box, which can be another than the layout plan's.
      const entering = after.filter((zone) => !opening.includes(zone));
      const boxes = entering.map(({ rect }) => `[${[rect.x, rect.y, rect.width, rect.height].join(', ')}]`).join(', ');
      const readBoxes = `
    const boxes = [...container.querySelectorAll<HTMLElement>(${str(entering.map((z) => `[data-rfm-zone="${z.domId}"]`).join(', '))})].map(({ style }) => [style.left, style.top, style.width, style.height].map((side) => Number.parseFloat(side)));`;
      // The parameters' store outlives a test, so the saved value is set back before anything is expected.
      cases.push(`  it(${str(`shows the zones of ${parameter.caption} at ${value}`)}, () => {
    const container = renderDashboard();
    act(() => { parameters.${key}.set(${value}); });
    const zones = [...container.querySelectorAll('[data-rfm-zone]')].map((zone) => zone.getAttribute('data-rfm-zone'));${boxes && readBoxes}
    act(() => { parameters.${key}.set(${saved}); });
    expect(zones).toEqual([${after.map((z) => str(z.domId)).join(', ')}]);${boxes && `
    expect(boxes).toEqual([${boxes}]);`}
  });`);
    }
  }

  const code = `${imports.toString()}

${doc(`Renders the ${isTab(dashboard) ? "worksheet's tab" : 'dashboard'} against the fixtures.`)}
function renderDashboard(): HTMLElement {
  return render(
    <QueryProvider executor={fixtureExecutor}${readsUnwritten(input, dashboard) ? ' sendUnwritten' : ''}>
      <${dashboard.component} />
    </QueryProvider>,
  ).container;
}

describe(${str(dashboard.component)}, ${waits ? '{ timeout: 2 * DRAW_CEILING }, ' : ''}() => {
${waits ? '  afterEach(() => disableProbe());\n\n' : ''}${cases.join('\n\n')}
});
`;
  return { code, waits };
}

interface ChartExpectation {
  /** The chart's id, as the probe reports it. */
  readonly id: string;
  /** The assertion on its declared grammar. */
  readonly grammar: string;
}

function chartExpectation(input: AppInput, id: string, chart: ChartSpec): ChartExpectation {
  // The grammar reports Measure Names and Measure Values by Tableau's names for them.
  const mv = chart.measureValues;
  const name = (field: string): string => (field === mv?.names ? ':Measure Names' : field === mv?.values ? ':Measure Values' : field);
  const shelf = (items: readonly ShelfItem[]): string =>
    `[${shelfFields(items).map(([field, kind]) => `{ field: ${str(name(field))}, kind: ${str(kind)} }`).join(', ')}]`;
  // A map reports latitude on rows, longitude on columns (twice on the shelf of a dual axis, once per
  // axis, as `describeMap` does) and its layers (its first when it has one), each named as Tableau
  // names the mark.
  const map = chart.map;
  const axis = (field: string | undefined, shelf: 'rows' | 'columns'): ShelfItem[] =>
    field === undefined ? [] : Array<ShelfItem>(map?.dualAxis?.shelf === shelf ? 2 : 1).fill({ kind: 'continuous', field });
  const layers = map === undefined ? chart.layers : map.layers !== undefined && map.layers.length > 0 ? chart.layers : chart.layers.slice(0, 1);
  const layerList = layers.map((layer, i) => {
    const placed = map?.layers?.[i] ?? map;
    const encodings = layerBindings(input, layer)
      .filter(([channel]) => placed?.kind !== 'filled' || channel !== 'size')
      .map(([channel, field, kind]) => `{ channel: ${str(channel)}, field: ${str(name(field))}, kind: ${str(kind)} }`);
    // A filled map, and a map of lines, also report the geometry, as Tableau's card does.
    if (placed?.geometry !== undefined) encodings.push(`{ channel: 'geometry', field: ${str(placed.geometry)}, kind: 'discrete' }`);
    const mark = placed === undefined ? layer.mark : placed.kind === 'symbol' ? 'circle' : 'map';
    return `{ mark: ${str(mark)}, encodings: [${encodings.join(', ')}] }`;
  });
  const rows = map === undefined ? (chart.rows ?? []) : axis(map.latitude, 'rows');
  const columns = map === undefined ? (chart.columns ?? []) : axis(map.longitude, 'columns');
  return {
    id,
    grammar: `expect(grammar.get(${str(id)})).toMatchObject({ rows: ${shelf(rows)}, columns: ${shelf(columns)}, layers: [${layerList.join(', ')}] });`,
  };
}

/** The test of the clock, under `src/`: the dashboards that read it, tested again a year ahead. */
export const CLOCK_TEST = '__tests__/clock.test';

/**
 * `src/__tests__/clock.test.ts`, when a sheet on a dashboard reads the clock: the tests of those
 * dashboards again, with the system's date moved a year ahead before any module loads. The tests
 * read the plan's reading (`fixture/clock.ts`, imported by `setup.ts`), which the fixtures answer;
 * without it every query that reads the clock would ask for another day than its fixture holds,
 * and an app's tests would pass only on the day it was generated.
 */
export function clockTest(
  input: AppInput,
  emitted: ReadonlyMap<string, { readonly query: QueryModule; readonly sheet: string }>,
): { readonly code: string; readonly nodes: string[] } | undefined {
  const clocks = new Set((input.inputs ?? []).flatMap(({ input: i }) => (i.kind === 'clock' ? [i.id] : [])));
  if (clocks.size === 0) return undefined;
  const reading = new Set([...emitted.values()].filter(({ query }) => query.module?.inputs.some((i) => clocks.has(i.input)) === true).map(({ sheet }) => sheet));
  const dashboards = input.dashboards.filter((d) => d.zones.some((z) => z.content.kind === 'sheet' && reading.has(z.content.sheet)));
  if (dashboards.length === 0) return undefined;
  const imports = dashboards.map((d) => `import './${d.component}.test';`).join('\n');
  const code = `import { vi } from 'vitest';

${imports}

// The dashboards whose sheets read the clock, tested again on another day: the tests read the clock the plan read
// (\`fixture/clock.ts\`, imported by \`setup.ts\`), never the date they run on, so that what a sheet asks for is what
// its fixture answers on any day. Hoisted above the imports, so that no module reads the date before it moves.
vi.hoisted(() => {
  vi.setSystemTime(Date.now() + 366 * 24 * 60 * 60 * 1000);
});
`;
  return { code, nodes: dashboards.map((d) => d.id) };
}