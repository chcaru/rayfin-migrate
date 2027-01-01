import { disableProbe, enableProbe, QueryProvider, snapshot } from '@rayfin-migrate/kit';
import { render } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';

import { fixtureExecutor } from '../fixture/executor';
import { PackingCardTab } from '../tabs/PackingCardTab';
import { DRAW_CEILING, sheetsDrawn } from './drawing';

/** Renders the worksheet's tab against the fixtures. */
function renderDashboard(): HTMLElement {
  return render(
    <QueryProvider executor={fixtureExecutor}>
      <PackingCardTab />
    </QueryProvider>,
  ).container;
}

describe('PackingCardTab', { timeout: 2 * DRAW_CEILING }, () => {
  afterEach(() => disableProbe());

  it('places every zone where the workbook does', () => {
    const container = renderDashboard();
    const dashboard = container.querySelector<HTMLElement>('[data-rfm-dashboard="packing-card-tab"]');
    expect([dashboard?.style.width, dashboard?.style.height]).toEqual(['1000px', '800px']);
    expect(
      [...container.querySelectorAll('[data-rfm-zone]')].map((zone) => zone.getAttribute('data-rfm-zone')),
    ).toEqual(['packing-card']);
  });

  it('draws each sheet with the shelves, marks and channels of the workbook', async () => {
    enableProbe();
    await sheetsDrawn(renderDashboard(), ['packing-card']);
    const failed = snapshot()
      .charts.flatMap((chart) => (chart.error === null ? [] : [chart.id + ': ' + chart.error]))
      .join('; ');
    expect(
      snapshot().charts.map((chart) => [chart.id, chart.status]),
      failed,
    ).toEqual([['packing-card', 'rendered']]);
    const grammar = new Map(snapshot().charts.map((chart) => [chart.id, chart.grammar]));
    expect(grammar.get('packing-card')).toMatchObject({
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
  });
});
