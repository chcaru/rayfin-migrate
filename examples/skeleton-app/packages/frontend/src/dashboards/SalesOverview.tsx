import { ColorLegend, Dashboard, Zone, type Selection } from '@rayfin-migrate/kit';
import { useState, type ReactElement } from 'react';

import { ParameterSelect } from '../components/ParameterSelect';
import { MonthlyUnits } from '../sheets/MonthlyUnits';
import { regionColors } from '../sheets/region-colors';
import { RevenueByRegion } from '../sheets/RevenueByRegion';
import { SalesTotals } from '../sheets/SalesTotals';
import { channelOptions, defaultParameters, isChannel, type DashboardParameters } from '../state/parameters';

/**
 * Fixed-size 1000 × 640 dashboard: zones at absolute positions, as laid out in the workbook.
 * Selecting a region in either chart or in the legend highlights it everywhere (a highlight action).
 */
export function SalesOverview(): ReactElement {
  const [parameters, setParameters] = useState<DashboardParameters>(defaultParameters);
  const [highlight, setHighlight] = useState<Selection>([]);
  return (
    <Dashboard id="sales-overview" width={1000} height={640} className="rounded-md border border-border bg-card">
      <Zone id="title" rect={[24, 20, 600, 36]}>
        <h1 className="text-xl font-semibold leading-9">Sales overview</h1>
      </Zone>
      <Zone id="channel-parameter" rect={[736, 20, 240, 36]}>
        <ParameterSelect
          id="channel-parameter-select"
          label="Channel"
          options={channelOptions}
          value={parameters.channel}
          isOption={isChannel}
          onChange={(channel) => setParameters((current) => ({ ...current, channel }))}
        />
      </Zone>
      <Zone id="sales-totals" rect={[24, 72, 300, 140]} padding={[0, 16, 0, 16]}>
        <SalesTotals parameters={parameters} />
      </Zone>
      <Zone id="revenue-by-region" rect={[24, 228, 300, 388]}>
        <RevenueByRegion parameters={parameters} highlight={highlight} onSelect={setHighlight} />
      </Zone>
      <Zone id="monthly-units" rect={[348, 72, 520, 544]}>
        <MonthlyUnits parameters={parameters} highlight={highlight} onSelect={setHighlight} />
      </Zone>
      <Zone id="region-legend" rect={[884, 80, 92, 120]}>
        <ColorLegend id="region-legend" scale={regionColors} selected={highlight} onSelect={setHighlight} />
      </Zone>
    </Dashboard>
  );
}
