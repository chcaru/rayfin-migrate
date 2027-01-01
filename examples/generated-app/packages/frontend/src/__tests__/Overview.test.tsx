import { disableProbe, enableProbe, QueryProvider, snapshot } from '@rayfin-migrate/kit';
import { render } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';

import { Overview } from '../dashboards/Overview';
import { fixtureExecutor } from '../fixture/executor';
import { componentsShown, DRAW_CEILING, sheetsDrawn } from './drawing';

/** Renders the dashboard against the fixtures. */
function renderDashboard(): HTMLElement {
  return render(
    <QueryProvider executor={fixtureExecutor}>
      <Overview />
    </QueryProvider>,
  ).container;
}

describe('Overview', { timeout: 2 * DRAW_CEILING }, () => {
  afterEach(() => disableProbe());

  it('places every zone where the workbook does', () => {
    const container = renderDashboard();
    const dashboard = container.querySelector<HTMLElement>('[data-rfm-dashboard="overview"]');
    expect([dashboard?.style.width, dashboard?.style.height]).toEqual(['1000px', '700px']);
    expect(
      [...container.querySelectorAll('[data-rfm-zone]')].map((zone) => zone.getAttribute('data-rfm-zone')),
    ).toEqual(['image-4', 'text-5', 'totals', 'sales-by-region', 'monthly-sales', 'legend-12', 'object-13']);
  });

  it('draws each sheet with the shelves, marks and channels of the workbook', async () => {
    enableProbe();
    await sheetsDrawn(renderDashboard(), ['totals', 'sales-by-region', 'monthly-sales']);
    const failed = snapshot()
      .charts.flatMap((chart) => (chart.error === null ? [] : [chart.id + ': ' + chart.error]))
      .join('; ');
    expect(
      snapshot().charts.map((chart) => [chart.id, chart.status]),
      failed,
    ).toEqual([
      ['totals', 'rendered'],
      ['sales-by-region', 'rendered'],
      ['monthly-sales', 'rendered'],
    ]);
    const grammar = new Map(snapshot().charts.map((chart) => [chart.id, chart.grammar]));
    expect(grammar.get('totals')).toMatchObject({
      rows: [],
      columns: [],
      layers: [
        {
          mark: 'text',
          encodings: [
            { channel: 'label', field: 'sales', kind: 'continuous' },
            { channel: 'label', field: 'profit', kind: 'continuous' },
          ],
        },
      ],
    });
    expect(grammar.get('sales-by-region')).toMatchObject({
      rows: [{ field: 'region', kind: 'discrete' }],
      columns: [{ field: 'sales', kind: 'continuous' }],
      layers: [{ mark: 'bar', encodings: [] }],
    });
    expect(grammar.get('monthly-sales')).toMatchObject({
      rows: [{ field: 'sales', kind: 'continuous' }],
      columns: [{ field: 'orderDateMonth', kind: 'continuous' }],
      layers: [{ mark: 'line', encodings: [{ channel: 'color', field: 'segment', kind: 'discrete' }] }],
    });
  });

  it('shows the text, images, KPI cards, legends and buttons of the workbook', async () => {
    enableProbe();
    await componentsShown(renderDashboard(), ['image-4', 'text-5', 'legend-12']);
    expect(snapshot().components.map((component) => [component.kind, component.id])).toEqual([
      ['image', 'image-4'],
      ['text', 'text-5'],
      ['color-legend', 'legend-12'],
    ]);
    const texts = snapshot().components.flatMap((component) =>
      component.kind === 'text' ? [[component.id, component.content.text]] : [],
    );
    expect(texts).toEqual([
      ['text-5', 'Orders overview\nSales and profit by region, segment and month. All figures are invented.'],
    ]);
  });
});
