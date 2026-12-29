// Framework-free chart rendering: Vega-Lite compile, then a Vega View that evaluates expressions with
// the interpreter (no `eval` / `new Function`, so it runs under a CSP without 'unsafe-eval').
// `VegaChart` uses this in the browser; render tests can use it in Node with `renderer: 'none'`.

import { View, parse, type LoggerInterface, type Signal, type Spec as VegaSpec } from 'vega';
import { expressionInterpreter } from 'vega-interpreter';
import { compile, type TopLevelSpec } from 'vega-lite';
import {
  AUTOMATIC_PERCENT_TICKS,
  AUTOMATIC_TICKS,
  FORMAT_TYPE,
  MARK_X,
  PERCENT_TICK_LABEL_FUNCTION,
  TICK_DOMAIN,
  TICK_LABEL_FUNCTION,
  TICK_VALUES_FUNCTION,
  registerFormatFunction,
} from './format.js';
import { errorMessage, type RenderLog } from './probe.js';

/** One data row. Rows are copied before Vega sees them; the caller's objects are never mutated. */
export type Row = Readonly<Record<string, unknown>>;

/** Rows per named data source. A spec reads them with `"data": { "name": "<key>" }`. */
export type ChartData = Readonly<Record<string, readonly Row[]>>;

export interface ChartInput {
  /** A Vega-Lite spec, rendered as written: no theme, no automatic transforms. */
  spec: TopLevelSpec;
  data?: ChartData | undefined;
  /** Plot width in pixels, written into the spec. Single and layered views only. */
  width?: number | undefined;
  /** Plot height in pixels, written into the spec. Single and layered views only. */
  height?: number | undefined;
}

export interface CompiledChart {
  vega: VegaSpec;
  /** Names of the top-level scales, in spec order. */
  scaleNames: string[];
}

const COMPOSITE_KEYS = ['facet', 'repeat', 'concat', 'hconcat', 'vconcat'] as const;

type Level = { (): number; (value: number): CollectingLogger };

/**
 * Collects Vega-Lite and Vega log output instead of printing it.
 *
 * The methods are bound to the logger: Vega's dataflow calls them with the view as `this`
 * (`this._log[method].apply(this, arguments)`), so a method that read `this` would fail on the
 * view and hide the message it was logging.
 */
export class CollectingLogger implements LoggerInterface, RenderLog {
  readonly warnings: string[] = [];
  readonly errors: string[] = [];
  private current = 2;

  readonly level: Level = ((value?: number): number | CollectingLogger => {
    if (value === undefined) return this.current;
    this.current = value;
    return this;
  }) as Level;
  readonly error = (...args: unknown[]): this => {
    if (this.current >= 1) this.errors.push(format(args));
    return this;
  };
  readonly warn = (...args: unknown[]): this => {
    if (this.current >= 2) this.warnings.push(format(args));
    return this;
  };
  readonly info = (): this => this;
  readonly debug = (): this => this;
}

function format(args: unknown[]): string {
  return args.map((a) => (typeof a === 'string' ? a : a instanceof Error ? a.message : JSON.stringify(a))).join(' ');
}

/** Compiles a chart to Vega. Throws on an invalid spec or on size props a composite view cannot take. */
export function compileChart(input: ChartInput, logger: LoggerInterface = new CollectingLogger()): CompiledChart {
  let spec = input.spec;
  if (input.width !== undefined || input.height !== undefined) {
    const composite = COMPOSITE_KEYS.find((k) => k in spec);
    const encoding = (spec as { encoding?: Record<string, unknown> }).encoding;
    const facetChannel = encoding && ['row', 'column', 'facet'].find((k) => k in encoding);
    if (composite !== undefined || facetChannel) {
      throw new Error(
        `width/height props apply to single and layered views only; size the sub-views of this ` +
          `${composite ?? `${facetChannel} facet`} spec in the spec itself`,
      );
    }
    spec = {
      ...spec,
      ...(input.width !== undefined ? { width: input.width } : {}),
      ...(input.height !== undefined ? { height: input.height } : {}),
    };
  }
  const vega = automaticTickLabels(compile(spec, { logger }).spec);
  const scaleNames = (vega.scales ?? []).map((s) => s.name);
  return { vega, scaleNames };
}

const AUTOMATIC_LABEL = `${FORMAT_TYPE}(datum.value, ${JSON.stringify(AUTOMATIC_TICKS)})`;
const AUTOMATIC_PERCENT_LABEL = `${FORMAT_TYPE}(datum.value, ${JSON.stringify(AUTOMATIC_PERCENT_TICKS)})`;
const FIXED_VALUES = new RegExp(`^${TICK_VALUES_FUNCTION}\\(${TICK_DOMAIN}, ([^,]+), ([^)]+)\\)$`);

/** A size alias as Vega-Lite writes it for the grid of an axis; undefined for any other signal. */
function sizeAlias(signal: Signal): string | undefined {
  const plain = (signal.name === 'width' || signal.name === 'height') && Object.keys(signal).length === 2;
  return plain && 'update' in signal && typeof signal.update === 'string' ? `${signal.name}=${signal.update}` : undefined;
}

/** Two axes of one facet cell write the same size alias twice, and Vega refuses the second: keeps the first. */
function withoutRepeatedSizes(signals: Signal[]): Signal[] {
  return signals.filter((signal, i) => {
    const alias = sizeAlias(signal);
    return alias === undefined || signals.findIndex((s) => sizeAlias(s) === alias) === i;
  });
}

/** The `x` a compiled mark is drawn at. */
type MarkPlace = { scale?: unknown; field?: unknown; band?: unknown };

/** Where a mark stands across its pane, by the scale of its `x`; -1, a place outside the pane, where no scale gives it. */
function markPlace(x: MarkPlace | undefined): string {
  if (typeof x?.scale !== 'string' || typeof x.field !== 'string') return '-1';
  const scale = JSON.stringify(x.scale);
  const place = `scale(${scale}, datum[${JSON.stringify(x.field.replace(/\\(.)/g, '$1'))}])`;
  return typeof x.band === 'number' ? `(${place} + bandwidth(${scale}) * ${x.band})` : place;
}

/**
 * Draws the labels of axes marked with {@link AUTOMATIC_TICKS} with `rfmTickLabel`, and those marked
 * with {@link AUTOMATIC_PERCENT_TICKS} with `rfmPercentTickLabel`, which need the
 * axis's tick step: Vega-Lite knows the axis only by the format id, the compiled spec names its
 * scale and tick count. A fixed spacing (`rfmTickValues(rfmDomain, step, origin)`, see the
 * compiler) gets its scale's domain, and its labels the step. A label moved by the place of its mark
 * (`rfmMarkX`) gets that place. Each group also declares a size alias once.
 */
function automaticTickLabels(spec: VegaSpec): VegaSpec {
  const visit = (node: unknown): void => {
    if (Array.isArray(node)) {
      for (const item of node) visit(item);
      return;
    }
    if (typeof node !== 'object' || node === null) return;
    const group = node as { axes?: unknown[]; marks?: unknown[]; signals?: Signal[] };
    if (group.signals) group.signals = withoutRepeatedSizes(group.signals);
    const own = (node as { encode?: { update?: { x?: MarkPlace; dx?: { signal?: string } } } }).encode?.update;
    if (own?.dx?.signal?.includes(MARK_X)) own.dx.signal = own.dx.signal.replaceAll(MARK_X, markPlace(own.x));
    for (const axis of group.axes ?? []) {
      const a = axis as {
        scale?: string;
        // An object is a signal, or a date axis's calendar interval (an author's tick spacing).
        tickCount?: number | { signal: string } | { interval: string; step?: number };
        values?: { signal?: string };
        encode?: { labels?: { update?: { text?: { signal?: string } } } };
      };
      if (a.scale === undefined) continue;
      const countSignal = typeof a.tickCount === 'object' && 'signal' in a.tickCount ? a.tickCount : undefined;
      if (countSignal?.signal.includes(TICK_DOMAIN)) {
        countSignal.signal = countSignal.signal.replaceAll(TICK_DOMAIN, `domain(${JSON.stringify(a.scale)})`);
      }
      const fixed = typeof a.values?.signal === 'string' ? FIXED_VALUES.exec(a.values.signal) : null;
      if (fixed && a.values) a.values.signal = `${TICK_VALUES_FUNCTION}(domain(${JSON.stringify(a.scale)}), ${fixed[1]}, ${fixed[2]})`;
      // Any other expression of the axis's domain (an automatic date axis's ticks and labels) gets its scale's.
      if (!fixed && a.values?.signal?.includes(TICK_DOMAIN)) a.values.signal = a.values.signal.replaceAll(TICK_DOMAIN, `domain(${JSON.stringify(a.scale)})`);
      const text = a.encode?.labels?.update?.text;
      if (text?.signal?.includes(TICK_DOMAIN)) text.signal = text.signal.replaceAll(TICK_DOMAIN, `domain(${JSON.stringify(a.scale)})`);
      const label = text?.signal === AUTOMATIC_LABEL ? TICK_LABEL_FUNCTION : text?.signal === AUTOMATIC_PERCENT_LABEL ? PERCENT_TICK_LABEL_FUNCTION : null;
      if (!text || label === null) continue;
      const count = typeof a.tickCount === 'number' ? String(a.tickCount) : countSignal ? `(${countSignal.signal})` : '10';
      text.signal = `${label}(datum.value, domain(${JSON.stringify(a.scale)}), ${count}${fixed ? `, ${fixed[1]}` : ''})`;
    }
    visit(group.marks);
  };
  visit(spec);
  return spec;
}

export interface CreateViewOptions {
  /** Element to render into; omit for headless use. */
  container?: HTMLElement | undefined;
  /** `svg` (default) in a document, `none` for headless `toSVG()`. */
  renderer?: 'svg' | 'none';
  logger?: CollectingLogger;
}

export interface ChartView {
  view: View;
  compiled: CompiledChart;
  log: CollectingLogger;
}

/**
 * Compiles, parses and runs a chart. Resolves once the first render is complete. Rejects on compile
 * or parse failure, unknown data source names, or a failed dataflow run; the view is finalized first.
 */
export async function createChartView(input: ChartInput, options: CreateViewOptions = {}): Promise<ChartView> {
  const log = options.logger ?? new CollectingLogger();
  const compiled = compileChart(input, log);
  const supplied = new Set(Object.keys(input.data ?? {}));
  const missing = (compiled.vega.data ?? [])
    .filter((d) => !('values' in d) && !('url' in d) && !('source' in d) && !supplied.has(d.name))
    .map((d) => d.name);
  if (missing.length > 0) throw new Error(`no rows supplied for data source(s): ${missing.join(', ')}`);
  registerFormatFunction();
  const runtime = parse(compiled.vega, undefined, { ast: true });
  const view = new View(runtime, {
    expr: expressionInterpreter,
    logger: log,
    renderer: options.renderer ?? (options.container ? 'svg' : 'none'),
    ...(options.container ? { container: options.container } : {}),
  });
  try {
    for (const [name, rows] of Object.entries(input.data ?? {})) {
      view.data(
        name,
        rows.map((r) => ({ ...r })),
      );
    }
    await view.runAsync();
  } catch (e) {
    view.finalize();
    throw e instanceof Error ? e : new Error(errorMessage(e));
  }
  return { view, compiled, log };
}
