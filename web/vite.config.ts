import react from '@vitejs/plugin-react';
import { defineConfig } from 'vitest/config';
import { oneAddress } from './tools/oneAddress.ts';

const webService = `http://127.0.0.1:${process.env.OPENBELL_WEB_PORT ?? '7910'}`;

export default defineConfig({
  plugins: [
    react(),
    {
      name: 'one-address',
      configureServer(server) {
        server.middlewares.use(oneAddress);
      },
    },
  ],
  server: {
    host: '127.0.0.1',
    port: Number(process.env.OPENBELL_PAGES_PORT ?? '5173'),
    strictPort: true,
    proxy: {
      '/api': { target: webService, ws: true },
      '/auth': { target: webService },
    },
  },
  preview: { host: '127.0.0.1' },
  test: {
    environment: 'happy-dom',
    testTimeout: 30_000,
    coverage: {
      include: ['src/**/*.{ts,tsx}', 'tools/**/*.{js,ts}'],
      reporter: ['text', 'html'],
    },
  },
});
