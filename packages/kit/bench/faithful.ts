// The "faithful profile" for VegaVisual / EmbeddableVegaVisual: the props under which the wrapper
// renders a Vega-Lite spec as written. Each entry undoes one thing the wrapper adds on top of plain
// Vega-Lite (see docs/spikes/csp-safe-visual.md for the inventory). Values are the Vega-Lite or
// Vega default where one exists, because `undefined` is copied by every merge down to Vega's own
// config and would erase that default too; `undefined` only where neither has a default, which
// removes the wrapper's value.

/** Every capability off; motion none. */
export const FAITHFUL_CAPABILITIES = {
  motion: 'none',
  disableStackedDataLabels: true,
  disableArcDataLabels: true,
  disableNiceAxisBounds: true,
  disableLineChartCrosshairTooltip: true,
  disableTextTruncation: true,
  disableLegendTruncation: true,
  disableLegendScroll: true,
  disableCategoricalScroll: true,
  disableMinBarSize: true,
  disableStackedSegementGap: true,
  disableDonutInnerRadius: true,
  disableDynamicAxisLabelOverlap: true,
  disableNonZeroQuantitativeBaseline: true,
  disablePointMarkClip: true,
  disablePointRangeInset: true,
  disableSelfHighlight: true,
  disableCompactNumberFormatting: true,
} as const;

/**
 * A theme with no typography and a white background. The wrapper turns it into config, which
 * FAITHFUL_CONFIG then overrides key by key, so its values only matter for the few places the wrapper
 * reads the theme directly (tooltip and container CSS).
 */
export const NEUTRAL_THEME = {
  foreground: '#000000',
  foregroundSecondary: '#000000',
  brandForeground: '#4c78a8',
  brandBackground: '#4c78a8',
  background: '#ffffff',
  backgroundSecondary: '#ffffff',
  backgroundHover: 'rgba(0, 0, 0, 0.04)',
  stroke: '#dddddd',
  isDark: false,
  isHighContrast: false,
};

const U = undefined;

/**
 * `configVegaLite` that resets every key the wrapper's base theme and `themeToVegaConfig` set. It is
 * merged after both, so it wins; the spec's own `config` is merged after it and wins again.
 */
export const FAITHFUL_CONFIG: Record<string, unknown> = {
  autosize: { type: 'pad', contains: 'content' },
  font: U,
  background: 'white',
  padding: 5,
  scale: { barBandPaddingInner: 0.1, bandWithNestedOffsetPaddingInner: 0.2 },
  view: { stroke: '#ddd' },
  mark: { tooltip: U },
  arc: { stroke: U, strokeWidth: U, strokeJoin: U },
  line: { stroke: U, strokeWidth: 2 },
  point: { filled: U, fill: U, size: 30, opacity: U },
  bar: { fill: U, cornerRadiusEnd: U },
  text: { color: 'black', fill: U, font: 'sans-serif' },
  area: { fill: U, fillOpacity: U, line: U },
  rect: { stroke: U, strokeWidth: U },
  circle: { fill: U },
  title: { anchor: 'middle', fontWeight: U, fontSize: U, font: U, color: U, dy: U },
  axis: {
    // `labelAngle: 0` would trigger the wrapper's x-axis rule (moves it to axisBottom/axisTop), so
    // it stays unset; Vega renders an unset angle as 0.
    labelAngle: U,
    labelFontSize: U,
    labelColor: U,
    labelFont: U,
    labelOverlap: U,
    labelPadding: 2,
    titleFontSize: U,
    titleFontWeight: U,
    titleColor: U,
    titleFont: U,
    titlePadding: 4,
    domainColor: '#888',
    tickColor: '#888',
    tickCount: U,
    gridColor: '#ddd',
    gridOpacity: U,
  },
  range: { category: { scheme: 'tableau10' } },
  style: {
    scatter: U,
    bubble: U,
    densityArea: U,
    labelCallout: U,
    labelSubtitle: U,
    labelVertical: U,
    labelHorizontal: U,
  },
  legend: {
    orient: 'right',
    labelColor: U,
    labelFont: U,
    labelFontSize: U,
    labelLimit: 160,
    titleColor: U,
    titleFont: U,
    titleFontSize: U,
    titleFontWeight: U,
    titleAnchor: U,
    titleAlign: U,
    titleOrient: 'top',
    titlePadding: 5,
    symbolType: U,
    // Pinned because the explicit line strokeWidth above would otherwise reach line legend symbols.
    symbolStrokeWidth: 1.5,
    symbolSize: 100,
    direction: U,
  },
};
