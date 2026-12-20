// Wrapper rendering for the bench pages: EmbeddableVegaVisual (or plain VegaVisual) under React.

import { createElement, createRef } from 'react';
import { createRoot } from 'react-dom/client';
import { flushSync } from 'react-dom';
import type { View } from 'vega';
import { EmbeddableVegaVisual } from '@microsoft/fabric-visuals/embeddable';
import { VegaVisual } from '@microsoft/fabric-visuals';

/** Props a bench passes to the wrapper; profiles can omit keys to fall back to wrapper defaults. */
export interface WrapperProfile {
  readonly capabilities?: Record<string, unknown>;
  readonly configVegaLite?: Record<string, unknown>;
  readonly theme: Record<string, unknown>;
  readonly chromeless?: boolean;
}

/** Outcome of a wrapper render. */
export interface WrapperRender {
  view: View | null;
  error: string | null;
  events: string[];
  ms: number;
  unmount: () => void;
}

/**
 * Renders a spec through EmbeddableVegaVisual (or plain VegaVisual) in a container of the given
 * size and resolves when the component reports `render` or `error`, or after `timeoutMs`.
 */
export function renderWrapper(
  spec: Record<string, unknown>,
  el: HTMLElement,
  width: number,
  height: number,
  profile: WrapperProfile,
  options: { plain?: boolean; timeoutMs?: number } = {},
): Promise<WrapperRender> {
  el.style.width = `${width}px`;
  el.style.height = `${height}px`;
  const ref = createRef<{ view: View | null }>();
  const root = createRoot(el);
  const events: string[] = [];
  const t0 = performance.now();
  return new Promise((resolve) => {
    let settled = false;
    const finish = (error: string | null): void => {
      if (settled) return;
      settled = true;
      resolve({ view: ref.current?.view ?? null, error, events, ms: performance.now() - t0, unmount: () => root.unmount() });
    };
    const onEvent = (e: CustomEvent<{ type: string; level: string; message: string }>): void => {
      const d = e.detail;
      events.push(`${d.type}/${d.level}: ${d.message}`);
      if (d.type === 'render') finish(null);
      else if (d.type === 'error') finish(d.message);
    };
    const component = options.plain === true ? VegaVisual : EmbeddableVegaVisual;
    const props: Record<string, unknown> = {
      ref,
      spec: structuredClone(spec),
      data: null,
      theme: profile.theme,
      chromeless: profile.chromeless ?? true,
      style: { height: `${height}px` },
      onEvent,
    };
    if (profile.capabilities) props['capabilities'] = profile.capabilities;
    if (profile.configVegaLite) props['configVegaLite'] = profile.configVegaLite;
    flushSync(() => root.render(createElement(component as never, props)));
    const timeout = options.timeoutMs ?? 10000;
    setTimeout(() => finish(`timeout after ${timeout}ms`), timeout);
  });
}
