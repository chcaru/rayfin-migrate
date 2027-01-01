import { disableProbe, enableProbe, QueryProvider, snapshot } from '@rayfin-migrate/kit';
import { render } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';

import { fixtureExecutor } from '../fixture/executor';
import { ProfitGridTab } from '../tabs/ProfitGridTab';
import { DRAW_CEILING, sheetsDrawn } from './drawing';

/** Renders the worksheet's tab against the fixtures. */
function renderDashboard(): HTMLElement {
  return render(
    <QueryProvider executor={fixtureExecutor}>
      <ProfitGridTab />
    </QueryProvider>,
  ).container;
}

describe('ProfitGridTab', { timeout: 2 * DRAW_CEILING }, () => {
  afterEach(() => disableProbe());

  it('places every zone where the workbook does', () => {
    const container = renderDashboard();
    const dashboard = container.querySelector<HTMLElement>('[data-rfm-dashboard="profit-grid-tab"]');
    expect([dashboard?.style.width, dashboard?.style.height]).toEqual(['1000px', '673px']);
    expect(
      [...container.querySelectorAll('[data-rfm-zone]')].map((zone) => zone.getAttribute('data-rfm-zone')),
    ).toEqual(['profit-grid']);
  });

  it('draws each sheet with the shelves, marks and channels of the workbook', async () => {
    enableProbe();
    await sheetsDrawn(renderDashboard(), ['profit-grid']);
    const failed = snapshot()
      .charts.flatMap((chart) => (chart.error === null ? [] : [chart.id + ': ' + chart.error]))
      .join('; ');
    expect(
      snapshot().charts.map((chart) => [chart.id, chart.status]),
      failed,
    ).toEqual([['profit-grid', 'rendered']]);
    const grammar = new Map(snapshot().charts.map((chart) => [chart.id, chart.grammar]));
    expect(grammar.get('profit-grid')).toMatchObject({
      rows: [
        { field: 'yearOfOrderDate', kind: 'discrete' },
        { field: 'segment', kind: 'discrete' },
        { field: 'region', kind: 'discrete' },
      ],
      columns: [
        { field: 'quarterOfOrderDate', kind: 'discrete' },
        { field: 'profit', kind: 'continuous' },
      ],
      layers: [{ mark: 'bar', encodings: [] }],
    });
  });
});
