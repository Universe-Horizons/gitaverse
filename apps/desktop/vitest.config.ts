import { defineConfig } from 'vitest/config';

// JSX is compiled by Vitest's esbuild using tsconfig's "jsx": "react-jsx".
export default defineConfig({
  esbuild: { jsx: 'automatic' },
  test: {
    name: 'desktop',
    environment: 'jsdom',
    include: ['src/**/*.test.{ts,tsx}'],
    setupFiles: ['./vitest.setup.ts'],
    css: false,
    coverage: {
      provider: 'v8',
      include: ['src/**/*.{ts,tsx}'],
      exclude: ['src/**/*.test.{ts,tsx}', 'src/main.tsx'],
    },
  },
});
