import { describe, expect, it } from 'vitest';

import { monthlyUnits } from '../queries/monthly-units';
import { revenueByRegion } from '../queries/revenue-by-region';
import { salesTotals } from '../queries/sales-totals';

const queries = [revenueByRegion, monthlyUnits, salesTotals];

describe('queries', () => {
  it('bind the channel parameter as an encoded DAX string literal', () => {
    for (const query of queries) {
      expect(query.bind({ channel: 'Online' })).toContain('VAR __Channel = "Online"');
      expect(query.bind({ channel: 'All channels' })).toContain('VAR __Channel = ""');
      expect(query.bind({ channel: 'Retail' })).not.toContain('{{');
    }
  });

  it('define their measures in the query, not in the model', () => {
    for (const query of queries) expect(query.text).toMatch(/^\s*MEASURE Sales\[/m);
  });

  it('group by model columns and define no query-scoped columns', () => {
    for (const query of queries) expect(query.text).not.toMatch(/^\s*COLUMN\b/m);
    expect(monthlyUnits.text).toContain('SUMMARIZECOLUMNS ( Sales[Month],');
  });

  it('decode engine column names into typed rows', () => {
    const rows = monthlyUnits.decode({
      columns: [{ name: 'Sales[Month]' }, { name: 'Sales[Region]' }, { name: '[Units]' }],
      rows: [['2024-03-01T00:00:00', 'North', 412]],
    });
    expect(rows).toEqual([{ month: new Date(Date.UTC(2024, 2, 1)), region: 'North', units: 412 }]);
  });
});
