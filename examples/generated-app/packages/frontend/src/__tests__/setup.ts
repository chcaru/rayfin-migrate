import { cleanup } from '@testing-library/react';
import { afterEach } from 'vitest';

// The clock as fixture mode reads it: the plan's reading, which the fixtures answer.
import '../fixture/clock';

// jsdom has no canvas; Vega falls back to its text width estimate when getContext returns null.
HTMLCanvasElement.prototype.getContext = (() => null) as typeof HTMLCanvasElement.prototype.getContext;

afterEach(() => {
  cleanup();
});
