import { disableProbe, enableProbe, QueryProvider, snapshot } from '@rayfin-migrate/kit';
import { render } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';

import { fixtureExecutor } from '../fixture/executor';
import { SalesMixTab } from '../tabs/SalesMixTab';
import { DRAW_CEILING, sheetsDrawn } from './drawing';

/** Renders the worksheet's tab against the fixtures. */
function renderDashboard(): HTMLElement {
  return render(
    <QueryProvider executor={fixtureExecutor}>
      <SalesMixTab />
    </QueryProvider>,
  ).container;
}

describe('SalesMixTab', { timeout: 2 * DRAW_CEILING }, () => {
  afterEach(() => disableProbe());

  it('places every zone where the workbook does', () => {
    const container = renderDashboard();
    const dashboard = container.querySelector<HTMLElement>('[data-rfm-dashboard="sales-mix-tab"]');
    expect([dashboard?.style.width, dashboard?.style.height]).toEqual(['1000px', '673px']);
    expect(
      [...container.querySelectorAll('[data-rfm-zone]')].map((zone) => zone.getAttribute('data-rfm-zone')),
    ).toEqual(['sales-mix']);
  });

  it('draws each sheet with the shelves, marks and channels of the workbook', async () => {
    enableProbe();
    await sheetsDrawn(renderDashboard(), ['sales-mix']);
    const failed = snapshot()
      .charts.flatMap((chart) => (chart.error === null ? [] : [chart.id + ': ' + chart.error]))
      .join('; ');
    expect(
      snapshot().charts.map((chart) => [chart.id, chart.status]),
      failed,
    ).toEqual([['sales-mix', 'rendered']]);
    const grammar = new Map(snapshot().charts.map((chart) => [chart.id, chart.grammar]));
    expect(grammar.get('sales-mix')).toMatchObject({
      rows: [
        { field: ':Measure Values', kind: 'continuous' },
        { field: 'avgSales', kind: 'continuous' },
      ],
      columns: [{ field: 'orderDateMonth', kind: 'continuous' }],
      layers: [
        {
          mark: 'line',
          encodings: [
            { channel: 'color', field: 'region', kind: 'discrete' },
            { channel: 'detail', field: ':Measure Names', kind: 'discrete' },
          ],
        },
        { mark: 'circle', encodings: [{ channel: 'color', field: 'segment', kind: 'discrete' }] },
      ],
    });
  });
});
