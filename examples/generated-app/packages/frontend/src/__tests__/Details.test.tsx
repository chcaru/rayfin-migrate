import { disableProbe, enableProbe, parameterLabel, QueryProvider, snapshot } from '@rayfin-migrate/kit';
import { fireEvent, render } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';

import { Details } from '../dashboards/Details';
import { fixtureExecutor } from '../fixture/executor';
import { parameters } from '../state/parameters';
import { componentsShown, DRAW_CEILING, sheetsDrawn } from './drawing';

/** Renders the dashboard against the fixtures. */
function renderDashboard(): HTMLElement {
  return render(
    <QueryProvider executor={fixtureExecutor}>
      <Details />
    </QueryProvider>,
  ).container;
}

describe('Details', { timeout: 2 * DRAW_CEILING }, () => {
  afterEach(() => disableProbe());

  it('places every zone where the workbook does', () => {
    const container = renderDashboard();
    const dashboard = container.querySelector<HTMLElement>('[data-rfm-dashboard="details"]');
    expect([dashboard?.style.width, dashboard?.style.height]).toEqual(['600px', '400px']);
    expect(
      [...container.querySelectorAll('[data-rfm-zone]')].map((zone) => zone.getAttribute('data-rfm-zone')),
    ).toEqual([
      'text-2',
      'button-3',
      'button-4',
      'segment-summary',
      'sales-by-breakdown',
      'parameter-9',
      'parameter-10',
    ]);
  });

  it('draws each sheet with the shelves, marks and channels of the workbook', async () => {
    enableProbe();
    await sheetsDrawn(renderDashboard(), ['segment-summary', 'sales-by-breakdown']);
    const failed = snapshot()
      .charts.flatMap((chart) => (chart.error === null ? [] : [chart.id + ': ' + chart.error]))
      .join('; ');
    expect(
      snapshot().charts.map((chart) => [chart.id, chart.status]),
      failed,
    ).toEqual([
      ['segment-summary', 'rendered'],
      ['sales-by-breakdown', 'rendered'],
    ]);
    const grammar = new Map(snapshot().charts.map((chart) => [chart.id, chart.grammar]));
    expect(grammar.get('segment-summary')).toMatchObject({
      rows: [{ field: 'segment', kind: 'discrete' }],
      columns: [{ field: ':Measure Names', kind: 'discrete' }],
      layers: [{ mark: 'text', encodings: [{ channel: 'label', field: ':Measure Values', kind: 'continuous' }] }],
    });
    expect(grammar.get('sales-by-breakdown')).toMatchObject({
      rows: [{ field: 'breakdownField', kind: 'discrete' }],
      columns: [{ field: 'sales', kind: 'continuous' }],
      layers: [{ mark: 'bar', encodings: [] }],
    });
  });

  it('shows the text, images, KPI cards, legends and buttons of the workbook', async () => {
    enableProbe();
    await componentsShown(renderDashboard(), ['text-2', 'button-3', 'button-4', 'parameter-9', 'parameter-10']);
    expect(snapshot().components.map((component) => [component.kind, component.id])).toEqual([
      ['text', 'text-2'],
      ['button', 'button-3'],
      ['button', 'button-4'],
      ['control', 'parameter-9'],
      ['control', 'parameter-10'],
    ]);
    const texts = snapshot().components.flatMap((component) =>
      component.kind === 'text' ? [[component.id, component.content.text]] : [],
    );
    expect(texts).toEqual([['text-2', `About these figures\nAs of ${parameterLabel(parameters.asOf)}`]]);
    const buttons = snapshot().components.flatMap((component) =>
      component.kind === 'button'
        ? [
            [
              component.id,
              component.content.action,
              component.content.action === 'navigate' ? component.content.target : component.content.shown,
            ],
          ]
        : [],
    );
    expect(buttons).toEqual([
      ['button-3', 'navigate', 'overview'],
      ['button-4', 'toggle', false],
    ]);
    const controls = snapshot().components.flatMap((component) =>
      component.kind === 'control' ? [[component.id, component.content.kind, component.content.title]] : [],
    );
    expect(controls).toEqual([
      ['parameter-9', 'parameter', 'Show sales by'],
      ['parameter-10', 'parameter', ''],
    ]);
  });

  it('shows the zones of button-4 when it is pressed', () => {
    const container = renderDashboard();
    fireEvent.click(
      container.querySelector('[data-rfm-button="button-4"]') ?? expect.unreachable('no button button-4'),
    );
    expect(
      [...container.querySelectorAll('[data-rfm-zone]')].map((zone) => zone.getAttribute('data-rfm-zone')),
    ).toEqual([
      'text-2',
      'button-3',
      'button-4',
      'segment-summary',
      'sales-by-breakdown',
      'text-6',
      'parameter-9',
      'parameter-10',
    ]);
  });
});
