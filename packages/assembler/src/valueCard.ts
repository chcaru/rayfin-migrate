// The single-value card: a text sheet with no rows or columns whose one marks card shows values,
// drawn by the kit's `ValueCard`, a composite of the chart grammar. Promoted from the fleet's pattern
// index (the coarse worksheet cluster `rows=[]; cols=[]; marks=text(m); channels=-`, docs/spikes/reuse-loop.md):
// its props are what varies across that cluster's instances (the values, the label text, the
// tooltip, the title), under the names the grammar's `Chart` and `Layer` give them.

import type { Imports } from './code.js';
import type { ChartSpec, FieldUseSpec, LayerSpec, QueryModule, SheetModule } from './input.js';

const KIT = '@rayfin-migrate/kit';

/** The doc summary of a value card sheet. */
export const VALUE_CARD_SUMMARY = 'A text sheet with no rows or columns, shown as a value card.';

/** A single-value card. Everything it draws is in the sheet's chart; the match only names the composite. */
export interface ValueCardMatch {
  readonly composite: 'ValueCard';
}

/**
 * The grammar writer's props, so that a value card is written exactly as the chart it stands for:
 * the same field references, mark text, text styles and Measure Values.
 */
export interface GrammarProps {
  chartProps(): string[];
  layerProps(layer: LayerSpec): string[];
}

/**
 * A text sheet with no shelves, grain, axes, headers or reference lines whose only marks card shows
 * at least one measure and binds nothing a value card does not take (a measure's own card, color,
 * size, shape, detail, path, angle, hidden labels, stacking, opacity, a grain). The label text, the
 * tooltip and any title are props.
 */
export function matchValueCard(chart: ChartSpec, query: QueryModule): ValueCardMatch | undefined {
  const [layer, ...rest] = chart.layers;
  if (layer === undefined || rest.length > 0 || layer.mark !== 'text' || layer.measure !== undefined) return undefined;
  if ((chart.rows ?? []).length > 0 || (chart.columns ?? []).length > 0 || chart.grain !== undefined) return undefined;
  if ((chart.axes ?? []).length > 0 || (chart.headers ?? []).length > 0 || (chart.references ?? []).length > 0) return undefined;
  if (layer.color !== undefined || layer.size !== undefined || layer.shape !== undefined) return undefined;
  if ((layer.detail ?? []).length > 0 || layer.path !== undefined || layer.angle !== undefined) return undefined;
  if (layer.labelsHidden === true || layer.stack !== undefined || layer.opacity !== undefined || layer.grain !== undefined) return undefined;
  const isMeasure = (use: FieldUseSpec): boolean => query.fields.some((f) => f.key === use.field && f.role === 'measure');
  if (!(layer.label ?? []).some(isMeasure)) return undefined;
  return { composite: 'ValueCard' };
}

/** The body of the sheet's component: `return <ValueCard … />;`, with the chart's and its layer's props. */
export function valueCard(sheet: SheetModule, chart: ChartSpec, grammar: GrammarProps, imports: Imports): string {
  const [layer] = chart.layers;
  if (layer === undefined) throw new Error(`sheet ${sheet.name}: a value card needs a marks card`);
  imports.value(KIT, 'ValueCard');
  return `  return <ValueCard${[...grammar.chartProps(), ...grammar.layerProps(layer)].join('')} />;`;
}