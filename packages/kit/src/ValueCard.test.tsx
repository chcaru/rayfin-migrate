import { describe, expect, it } from 'vitest';
import { f, orchard } from '../bench/gallery-cases.js';
import { Chart, describeChart, Layer, type ChartProps } from './grammar/Chart.js';
import { compileGrammar } from './grammar/compile.js';
import { text } from './grammar/template.js';
import { ValueCard, type ValueCardProps } from './ValueCard.js';

const size = { width: 300, height: 120 };
const rows = orchard.slice(0, 1);

function compiled(element: { props: unknown }): unknown {
  const props = element.props as ChartProps;
  return compileGrammar(describeChart(props), props.data, size);
}

describe('ValueCard', () => {
  it('is the chart grammar: the same description and the same compiled chart as the text layer it wraps', () => {
    const cases: { card: ValueCardProps; layer: Parameters<typeof Layer>[0] }[] = [
      { card: { id: 'c', data: rows, label: f.units.continuous }, layer: { mark: 'text', label: f.units.continuous } },
      {
        card: {
          id: 'c',
          data: rows,
          title: 'Units',
          label: [f.units.continuous, f.region.discrete],
          labelText: text`${f.region}: ${f.units}`,
          tooltip: f.revenue.continuous,
          tooltipText: text`Revenue ${f.revenue}`,
        },
        layer: {
          mark: 'text',
          label: [f.units.continuous, f.region.discrete],
          labelText: text`${f.region}: ${f.units}`,
          tooltip: f.revenue.continuous,
          tooltipText: text`Revenue ${f.revenue}`,
        },
      },
    ];
    for (const { card, layer } of cases) {
      const drawn = ValueCard(card);
      expect(drawn.type).toBe(Chart);
      const grammar = (
        <Chart id={card.id} data={card.data} title={card.title}>
          <Layer {...layer} />
        </Chart>
      );
      expect(describeChart(drawn.props as ChartProps)).toEqual(describeChart(grammar.props as ChartProps));
      expect(compiled(drawn)).toEqual(compiled(grammar));
    }
  });
});
