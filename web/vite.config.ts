import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// In development the daemon runs separately; proxy the API to it.
const daemon = process.env.FACTORIO_STATS_DAEMON ?? 'http://127.0.0.1:27180';

export default defineConfig({
  plugins: [react()],
  server: {
    // Off Vite's 5173 and anything near 3000 (Hyper-V reserves ranges there on Windows).
    port: 27181,
    strictPort: true,
    proxy: {
      '/api': { target: daemon, changeOrigin: true },
    },
  },
});
