import type { ReactElement } from 'react';
import { Chart, Layer, type ChartProps } from './grammar/Chart.js';
import type { LayerDescription } from './grammar/types.js';

/** The chart's props a value card takes: it has no shelves, so no rows, columns or grain. */
type CardChartProps = Pick<ChartProps, 'id' | 'data' | 'title' | 'selectBy' | 'onSelect' | 'selected' | 'highlight' | 'background' | 'paneBorder' | 'width' | 'height' | 'className'>;

/** The text layer's props a value card takes, by the names `Layer` gives them. */
type CardLayerProps = Pick<LayerDescription, 'labelText' | 'labelStyle' | 'tooltip' | 'tooltipText'>;

export interface ValueCardProps extends CardChartProps, CardLayerProps {
  /** The value or values shown (Tableau's Text shelf): one field, several on separate lines, or a template. */
  label: NonNullable<LayerDescription['label']>;
}

/**
 * A single-value card: a text sheet with no rows or columns whose one marks card shows values, as
 * Tableau draws it (one text mark per row, centered in the pane). A composite of the chart grammar:
 * it is exactly `<Chart …><Layer mark="text" … /></Chart>` with the same props under the same names,
 * so it renders, shows its tooltip, reports to the probe and is checked like any chart of the grammar.
 */
export function ValueCard(props: ValueCardProps): ReactElement {
  const { label, labelText, labelStyle, tooltip, tooltipText, ...chart } = props;
  return (
    <Chart {...chart}>
      <Layer mark="text" label={label} labelText={labelText} labelStyle={labelStyle} tooltip={tooltip} tooltipText={tooltipText} />
    </Chart>
  );
}