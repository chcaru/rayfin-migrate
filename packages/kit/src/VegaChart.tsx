import { useEffect, useRef, type ReactElement } from 'react';
import type { View } from 'vega';
import { drawWithFonts, fontWarning } from './fonts.js';
import { useZoneId } from './layout.js';
import { registerChart } from './probe.js';
import { CollectingLogger, createChartView, type ChartInput } from './render.js';
import { markStage } from './timing.js';

export interface VegaChartProps extends ChartInput {
  /** Stable, unique chart id; the probe reports the chart under it. */
  id: string;
  className?: string | undefined;
}

/**
 * The primitive chart: renders a Vega-Lite spec as written, with Vega's expression interpreter (CSP
 * safe) and the SVG renderer. Callers should memoize `spec` and `data`; a new object re-renders.
 * A render error is reported to the probe and leaves the container empty; it is never thrown. Like
 * every chart it is laid out once the document's fonts have loaded ({@link drawWithFonts}).
 */
export function VegaChart({ id, spec, data, width, height, className }: VegaChartProps): ReactElement {
  const ref = useRef<HTMLDivElement>(null);
  const zone = useZoneId();

  useEffect(() => {
    const el = ref.current;
    if (!el) return undefined;
    let registration = registerChart(id, () => ref.current, { zone });
    let log = new CollectingLogger();
    let view: View | null = null;
    let disposed = false;
    const draw = async (missingFonts: readonly string[]): Promise<void> => {
      if (missingFonts.length > 0) log.warnings.push(fontWarning(missingFonts));
      const chart = await createChartView({ spec, data, width, height }, { container: el, logger: log });
      if (disposed) {
        chart.view.finalize();
        return;
      }
      view = chart.view;
      registration.rendered(chart.view, chart.compiled.scaleNames, log);
      markStage('chart', id, 'drawn');
    };
    const redrawing = (): void => {
      registration.dispose();
      registration = registerChart(id, () => ref.current, { zone });
      log = new CollectingLogger();
      view?.finalize();
      view = null;
      el.replaceChildren();
    };
    drawWithFonts(draw, redrawing, () => !disposed).catch((error: unknown) => {
      if (disposed) return;
      registration.failed(error, log);
      markStage('chart', id, 'drawn');
    });
    return () => {
      disposed = true;
      view?.finalize();
      registration.dispose();
      el.replaceChildren();
    };
  }, [id, zone, spec, data, width, height]);

  return <div ref={ref} className={className} data-rfm-chart={id} />;
}
