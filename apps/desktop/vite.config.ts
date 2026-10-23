import react from '@vitejs/plugin-react';
import { defineConfig, type Plugin } from 'vite';

/** Strict CSP for the packaged app. Dev mode needs Vite's inline React-refresh script, so it is build-only. */
const CSP =
  "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self' data:; img-src 'self' data:; connect-src 'self'";

function contentSecurityPolicy(): Plugin {
  return {
    name: 'git-averse-csp',
    apply: 'build',
    transformIndexHtml: () => [
      {
        tag: 'meta',
        attrs: { 'http-equiv': 'Content-Security-Policy', content: CSP },
        injectTo: 'head-prepend',
      },
    ],
  };
}

// Relative base so the built index.html loads from file:// inside Electron.
export default defineConfig({
  base: './',
  plugins: [react(), contentSecurityPolicy()],
  build: { outDir: 'dist', emptyOutDir: true, target: 'chrome130' },
  server: { port: 5173, strictPort: true },
});
