import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// In development the daemon runs separately; proxy the API to it.
const daemon = process.env.FACTORIO_STATS_DAEMON ?? 'http://127.0.0.1:3000';

export default defineConfig({
  plugins: [react()],
  server: {
    proxy: {
      '/api': { target: daemon, changeOrigin: true },
    },
  },
});
