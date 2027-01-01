import { disableProbe, enableProbe, QueryProvider, snapshot } from '@rayfin-migrate/kit';
import { render } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';

import { fixtureExecutor } from '../fixture/executor';
import { SegmentShapesTab } from '../tabs/SegmentShapesTab';
import { componentsShown, DRAW_CEILING, sheetsDrawn } from './drawing';

/** Renders the worksheet's tab against the fixtures. */
function renderDashboard(): HTMLElement {
  return render(
    <QueryProvider executor={fixtureExecutor}>
      <SegmentShapesTab />
    </QueryProvider>,
  ).container;
}

describe('SegmentShapesTab', { timeout: 2 * DRAW_CEILING }, () => {
  afterEach(() => disableProbe());

  it('places every zone where the workbook does', () => {
    const container = renderDashboard();
    const dashboard = container.querySelector<HTMLElement>('[data-rfm-dashboard="segment-shapes-tab"]');
    expect([dashboard?.style.width, dashboard?.style.height]).toEqual(['1000px', '673px']);
    expect(
      [...container.querySelectorAll('[data-rfm-zone]')].map((zone) => zone.getAttribute('data-rfm-zone')),
    ).toEqual(['segment-shapes', 'legend-4-2', 'legend-5', 'legend-6']);
  });

  it('draws each sheet with the shelves, marks and channels of the workbook', async () => {
    enableProbe();
    await sheetsDrawn(renderDashboard(), ['segment-shapes']);
    const failed = snapshot()
      .charts.flatMap((chart) => (chart.error === null ? [] : [chart.id + ': ' + chart.error]))
      .join('; ');
    expect(
      snapshot().charts.map((chart) => [chart.id, chart.status]),
      failed,
    ).toEqual([['segment-shapes', 'rendered']]);
    const grammar = new Map(snapshot().charts.map((chart) => [chart.id, chart.grammar]));
    expect(grammar.get('segment-shapes')).toMatchObject({
      rows: [{ field: 'segment', kind: 'discrete' }],
      columns: [{ field: 'sales', kind: 'continuous' }],
      layers: [
        {
          mark: 'shape',
          encodings: [
            { channel: 'color', field: 'profit', kind: 'continuous' },
            { channel: 'size', field: 'profit', kind: 'continuous' },
            { channel: 'shape', field: 'region', kind: 'discrete' },
          ],
        },
      ],
    });
  });

  it('shows the text, images, KPI cards, legends and buttons of the workbook', async () => {
    enableProbe();
    await componentsShown(renderDashboard(), ['legend-4-2', 'legend-5', 'legend-6']);
    expect(snapshot().components.map((component) => [component.kind, component.id])).toEqual([
      ['color-legend', 'legend-4-2'],
      ['size-legend', 'legend-5'],
      ['shape-legend', 'legend-6'],
    ]);
  });
});
