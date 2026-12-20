import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { resolve } from 'node:path';
import { defineConfig } from 'vite';

// Fixture mode (`npm run build:fixture`, `npm run dev:fixture`): the app from fixture.html, reading
// fixtures/ instead of its connector. Its own entry and output folder keep fixture code and data out of
// the production build.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: { '@': resolve(import.meta.dirname, 'src') },
    dedupe: ['react', 'react-dom'],
  },
  build: {
    outDir: 'dist-fixture',
    rollupOptions: { input: resolve(import.meta.dirname, 'fixture.html') },
  },
});
