import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    include: ['src/**/*.test.{ts,tsx}'],
    // jsdom: the SVG renderer needs a DOM. Without a canvas, Vega measures text with its built-in
    // estimate, which keeps label layout identical on every machine.
    environment: 'jsdom',
    setupFiles: ['./vitest.setup.ts'],
  },
});
