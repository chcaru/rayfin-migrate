import { cleanup } from '@testing-library/react';
import { afterEach } from 'vitest';

// jsdom has no canvas; Vega falls back to its text width estimate when getContext returns null.
HTMLCanvasElement.prototype.getContext = (() => null) as typeof HTMLCanvasElement.prototype.getContext;

afterEach(() => {
  cleanup();
});
