import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';
import fs from 'fs';
import path from 'path';

// Helper to get port from linggen.toml
function getBackendPort() {
  try {
    const tomlPath = path.resolve(__dirname, '../linggen.toml');
    const content = fs.readFileSync(tomlPath, 'utf-8');
    const match = content.match(/\[server\][\s\S]*?port\s*=\s*(\d+)/);
    return match ? match[1] : '9527';
  } catch (_e) {
    return '9527';
  }
}

const backendPort = getBackendPort();

export default defineConfig({
  plugins: [
    react(),
    tailwindcss(),
  ],
  resolve: {
    // The engine's shared page helpers: one file each, served at /shared/…
    // for skill pages and bundled here for the shell (types: src/types/).
    alias: {
      '@linggen/sky': path.resolve(__dirname, '../shared/sky.js'),
      '@linggen/hold-to-talk': path.resolve(__dirname, '../shared/hold-to-talk.js'),
      '@linggen/live-talk': path.resolve(__dirname, '../shared/live-talk.js'),
    },
  },
  server: {
    host: '0.0.0.0',
    fs: { allow: ['..'] },
    proxy: {
      '/api': {
        target: `http://localhost:${backendPort}`,
        // Forward all headers (Authorization for WHIP, Content-Type: application/sdp).
        ws: true,
        changeOrigin: false,
      },
      '/apps': `http://localhost:${backendPort}`,
      '/sdk': `http://localhost:${backendPort}`,
      '/shared': `http://localhost:${backendPort}`,
    },
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
  },
});
