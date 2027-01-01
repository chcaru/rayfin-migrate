import { disableProbe, enableProbe, QueryProvider, snapshot } from '@rayfin-migrate/kit';
import { render } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';

import { fixtureExecutor } from '../fixture/executor';
import { MonthlySalesTab } from '../tabs/MonthlySalesTab';
import { componentsShown, DRAW_CEILING, sheetsDrawn } from './drawing';

/** Renders the worksheet's tab against the fixtures. */
function renderDashboard(): HTMLElement {
  return render(
    <QueryProvider executor={fixtureExecutor}>
      <MonthlySalesTab />
    </QueryProvider>,
  ).container;
}

describe('MonthlySalesTab', { timeout: 2 * DRAW_CEILING }, () => {
  afterEach(() => disableProbe());

  it('places every zone where the workbook does', () => {
    const container = renderDashboard();
    const dashboard = container.querySelector<HTMLElement>('[data-rfm-dashboard="monthly-sales-tab"]');
    expect([dashboard?.style.width, dashboard?.style.height]).toEqual(['1000px', '673px']);
    expect(
      [...container.querySelectorAll('[data-rfm-zone]')].map((zone) => zone.getAttribute('data-rfm-zone')),
    ).toEqual(['monthly-sales', 'legend-4']);
  });

  it('draws each sheet with the shelves, marks and channels of the workbook', async () => {
    enableProbe();
    await sheetsDrawn(renderDashboard(), ['monthly-sales']);
    const failed = snapshot()
      .charts.flatMap((chart) => (chart.error === null ? [] : [chart.id + ': ' + chart.error]))
      .join('; ');
    expect(
      snapshot().charts.map((chart) => [chart.id, chart.status]),
      failed,
    ).toEqual([['monthly-sales', 'rendered']]);
    const grammar = new Map(snapshot().charts.map((chart) => [chart.id, chart.grammar]));
    expect(grammar.get('monthly-sales')).toMatchObject({
      rows: [{ field: 'sales', kind: 'continuous' }],
      columns: [{ field: 'orderDateMonth', kind: 'continuous' }],
      layers: [{ mark: 'line', encodings: [{ channel: 'color', field: 'segment', kind: 'discrete' }] }],
    });
  });

  it('shows the text, images, KPI cards, legends and buttons of the workbook', async () => {
    enableProbe();
    await componentsShown(renderDashboard(), ['legend-4']);
    expect(snapshot().components.map((component) => [component.kind, component.id])).toEqual([
      ['color-legend', 'legend-4'],
    ]);
  });
});
