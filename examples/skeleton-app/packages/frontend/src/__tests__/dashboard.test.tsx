import { disableProbe, enableProbe, QueryProvider, snapshot, type QueryExecutor, type TabularResult } from '@rayfin-migrate/kit';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { SalesOverview } from '../dashboards/SalesOverview';

const fixtures: Readonly<Record<string, TabularResult>> = {
  'revenue-by-region': {
    columns: [{ name: 'Sales[Region]' }, { name: '[Revenue]' }],
    rows: [
      ['East', 2400000.5],
      ['North', 2100000],
    ],
  },
  'monthly-units': {
    columns: [{ name: 'Sales[Month]' }, { name: 'Sales[Region]' }, { name: '[Units]' }],
    rows: [
      ['2024-01-01T00:00:00', 'East', 300],
      ['2024-02-01T00:00:00', 'East', 320],
    ],
  },
  'sales-totals': {
    columns: [{ name: '[Revenue]' }, { name: '[Units]' }],
    rows: [[9840042, 371316]],
  },
};

function fixtureExecutor(): ReturnType<typeof vi.fn<QueryExecutor>> {
  return vi.fn<QueryExecutor>(({ name }) => {
    const table = fixtures[name];
    return table ? Promise.resolve(table) : Promise.reject(new Error(`no fixture for ${name}`));
  });
}

describe('SalesOverview', () => {
  afterEach(() => disableProbe());

  it('lays out every zone at a fixed size and renders the charts, the KPI and the legend', async () => {
    const executor = fixtureExecutor();
    const { container } = render(
      <QueryProvider executor={executor}>
        <SalesOverview />
      </QueryProvider>,
    );
    const dashboard = container.querySelector<HTMLElement>('[data-rfm-dashboard="sales-overview"]');
    expect(dashboard?.style.width).toBe('1000px');
    expect(dashboard?.style.height).toBe('640px');
    expect(container.querySelectorAll('[data-rfm-zone]')).toHaveLength(6);
    for (const id of ['revenue-by-region', 'monthly-units']) {
      await waitFor(() => expect(container.querySelector(`[data-rfm-chart="${id}"] svg`)).not.toBeNull());
    }
    await waitFor(() => expect(container.querySelector('[data-rfm-kpi="sales-totals"]')?.textContent).toBe('Total revenue$9,840,042Units: 371,316'));
    const legend = within(container.querySelector<HTMLElement>('[data-rfm-zone="region-legend"]') ?? container);
    expect(legend.getAllByRole('option').map((o) => o.textContent)).toEqual(['North', 'South', 'East', 'West']);
    expect(executor).toHaveBeenCalledTimes(3);
  });

  it('reports each sheet as the workbook describes it: fields on shelves, mark types and channels', async () => {
    enableProbe();
    render(
      <QueryProvider executor={fixtureExecutor()}>
        <SalesOverview />
      </QueryProvider>,
    );
    await waitFor(() => {
      expect(snapshot().charts.map((c) => [c.id, c.status])).toEqual([
        ['revenue-by-region', 'rendered'],
        ['monthly-units', 'rendered'],
      ]);
    });
    const [bars, lines] = snapshot().charts;
    expect(bars?.zone).toBe('revenue-by-region');
    expect(bars?.grammar?.columns.map((s) => [s.field, s.kind])).toEqual([['region', 'discrete']]);
    expect(bars?.grammar?.rows.map((s) => [s.field, s.kind])).toEqual([['revenue', 'continuous']]);
    expect(bars?.grammar?.layers.map((l) => l.mark)).toEqual(['bar']);
    expect(lines?.grammar?.layers[0]).toMatchObject({ mark: 'line', encodings: [{ channel: 'color', field: 'region', kind: 'discrete' }, { channel: 'tooltip', field: 'region', kind: 'discrete' }, { channel: 'tooltip', field: 'month', kind: 'discrete' }, { channel: 'tooltip', field: 'units', kind: 'continuous' }] });
    expect(lines?.scales.find((s) => s.name === 'color')?.domain).toEqual(['North', 'South', 'East', 'West']);
    expect(snapshot().components.map((c) => [c.kind, c.id, c.zone])).toEqual([
      ['kpi', 'sales-totals', 'sales-totals'],
      ['color-legend', 'region-legend', 'region-legend'],
    ]);
  });

  it('highlights a region in every sheet when it is selected in the legend', async () => {
    const { container } = render(
      <QueryProvider executor={fixtureExecutor()}>
        <SalesOverview />
      </QueryProvider>,
    );
    await waitFor(() => expect(container.querySelectorAll('[data-rfm-chart="revenue-by-region"] .mark-rect path')).toHaveLength(2));
    fireEvent.click(screen.getByRole('option', { name: 'East' }));
    expect(screen.getByRole('option', { name: 'East' }).getAttribute('aria-selected')).toBe('true');
    await waitFor(() => {
      const bars = [...container.querySelectorAll('[data-rfm-chart="revenue-by-region"] .mark-rect path')];
      expect(bars.map((b) => b.getAttribute('opacity') ?? '1')).toEqual(['1', '0.2']);
    });
  });

  it('re-runs every query with the new literal when the channel parameter changes', async () => {
    const executor = fixtureExecutor();
    render(
      <QueryProvider executor={executor}>
        <SalesOverview />
      </QueryProvider>,
    );
    await waitFor(() => expect(executor).toHaveBeenCalledTimes(3));
    fireEvent.change(screen.getByLabelText('Channel'), { target: { value: 'Partner' } });
    await waitFor(() => expect(executor).toHaveBeenCalledTimes(6));
    for (const [request] of executor.mock.calls.slice(3)) expect(request.dax).toContain('VAR __Channel = "Partner"');
  });

  it('shows a query failure in the sheet instead of throwing', async () => {
    const executor = vi.fn<QueryExecutor>(() => Promise.reject(new Error('model unavailable')));
    render(
      <QueryProvider executor={executor}>
        <SalesOverview />
      </QueryProvider>,
    );
    await waitFor(() => expect(screen.getAllByRole('alert')).toHaveLength(3));
    expect(screen.getByRole('listbox', { name: 'Region' })).toBeDefined();
  });
});
