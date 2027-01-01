import { useEffect, useRef, useState, type ReactElement } from 'react';
import type { View } from 'vega';
import { ChartFailure, UNSEEN } from './ChartFailure.js';
import { drawWithFonts, fontWarning } from './fonts.js';
import { useZoneId } from './layout.js';
import { errorMessage, registerChart } from './probe.js';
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
 * A render error is reported to the probe and stated after the container, which closes up, until the
 * next good draw ({@link ChartFailure}); it is never thrown. Like
 * every chart it is laid out once the document's fonts have loaded ({@link drawWithFonts}).
 */
export function VegaChart({ id, spec, data, width, height, className }: VegaChartProps): ReactElement {
  const ref = useRef<HTMLDivElement>(null);
  const zone = useZoneId();
  const [failure, setFailure] = useState<string | null>(null);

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
      setFailure(log.errors[0] ?? null);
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
      setFailure(errorMessage(error));
      markStage('chart', id, 'drawn');
    });
    return () => {
      disposed = true;
      view?.finalize();
      registration.dispose();
      el.replaceChildren();
    };
  }, [id, zone, spec, data, width, height]);

  return (
    <>
      <div ref={ref} className={className} data-rfm-chart={id} {...(failure === null ? {} : { 'data-rfm-error': failure, style: { ...UNSEEN, height: 0, overflow: 'hidden' } })} />
      {failure === null ? null : <ChartFailure message={failure} style={{ width, height }} />}
    </>
  );
}
