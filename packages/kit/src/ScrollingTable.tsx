import { useMemo, type ReactElement } from 'react';
import { Chart, DEFAULT_CHART_SIZE, describeChartWithKeptMeasureNames, descriptionKey, type ChartProps } from './grammar/Chart.js';
import type { ChartDescription } from './grammar/types.js';
import { OrderRowsContext, RowWindowContext, ScrollClipContext, chromeLines, rowHeaders, rowTable, type RowWindow } from './grammar/window.js';
import { useZoneSize } from './layout.js';
import { ScrollFrame, useScrollWindow } from './scrollWindow.js';

/** Tableau's row height when the workbook sets none: measured on 79 of 79 tables. */
export const DEFAULT_ROW_HEIGHT = 20;

/** Estimated height of a column header, axis or title line, in pixels. */
export const HEADER_LINE_HEIGHT = 20;

export interface ScrollingTableProps extends ChartProps {
  /** The height of one row, in pixels. Default {@link DEFAULT_ROW_HEIGHT}. */
  rowHeight?: number | undefined;
}

/**
 * A table whose rows scroll, as Tableau draws a sheet with a discrete rows shelf at its standard
 * size or fitted to width: rows normally keep their height, but the last window can fit text rows
 * more closely. The zone shows as many as fit and a scroll bar reaches the rest. A composite of
 * the chart grammar: it takes a `Chart`'s props and children,
 * and draws a `Chart` of only the rows in view, so it renders, reports to the probe (with its
 * window: which rows of how many) and is checked like any chart. When every row fits it is exactly
 * that `Chart`.
 */
export function ScrollingTable(props: ScrollingTableProps): ReactElement {
  const { rowHeight = DEFAULT_ROW_HEIGHT, ...chart } = props;
  const zoneSize = useZoneSize();
  const width = chart.width ?? zoneSize?.width ?? DEFAULT_CHART_SIZE.width;
  const height = chart.height ?? zoneSize?.height ?? DEFAULT_CHART_SIZE.height;

  let description: ChartDescription | null = null;
  try {
    description = describeChartWithKeptMeasureNames(chart, chart.keptMeasureNames);
  } catch {
    // The chart reports the error itself.
  }
  const descKey = description ? descriptionKey(description) : '';
  const table = useMemo(() => {
    const shape = description ? rowTable(description.rows) : null;
    if (!description || !shape) return null;
    return { ...shape, headers: rowHeaders(chart.data, shape.fields, description), chrome: chromeLines(description) };
    // descKey stands for the description (compared by content, not identity).
  }, [chart.data, descKey]);

  const titleLines = (chart.title === undefined ? 0 : 1) + (chart.omission ? 1 : 0);
  const lineHeight = rowHeight * (table?.lines ?? 1);
  const chromeHeight = ((table?.chrome ?? 0) + titleLines) * HEADER_LINE_HEIGHT;
  const total = table?.headers.total ?? 0;
  const window = useScrollWindow(height, lineHeight, total, chromeHeight, table !== null);
  const { first: start, scrolls, gutter } = window;
  const shown = Math.max(1, Math.ceil((height - chromeHeight) / lineHeight));
  const drawn = Math.min(shown, total - start);
  const tailClip = start > 0 && start + drawn === total && drawn <= window.shown ? height : null;
  const inView = useMemo<RowWindow>(() => ({ by: 'headers', first: start, shown: drawn, total }), [start, drawn, total]);
  const rows = useMemo(() => {
    if (!table || !scrolls) return chart.data;
    const of = table.headers.of;
    return chart.data.filter((_, i) => (of[i] ?? 0) >= start && (of[i] ?? 0) < start + drawn);
  }, [chart.data, table, scrolls, start, drawn]);

  if (!scrolls) return <Chart {...chart} />;
  return (
    <ScrollFrame id={chart.id} width={width} height={height} window={window} clip>
      <RowWindowContext.Provider value={inView}>
        <OrderRowsContext.Provider value={chart.data}>
          <ScrollClipContext.Provider value={tailClip}>
            <Chart {...chart} data={rows} width={width - gutter} height={chromeHeight + drawn * lineHeight} />
          </ScrollClipContext.Provider>
        </OrderRowsContext.Provider>
      </RowWindowContext.Provider>
    </ScrollFrame>
  );
}
