import { defineConfig } from 'vitest/config';

import { workspaceAliases } from '../../vitest.shared.js';

import { desktopProjects } from './vitest.projects.js';

export default defineConfig({
  test: {
    projects: desktopProjects(workspaceAliases()),
    coverage: {
      provider: 'v8',
      include: ['src/**/*.{ts,tsx}', 'electron/repo/**/*.ts'],
      exclude: ['src/**/*.test.{ts,tsx}', 'electron/**/*.test.ts', 'src/main.tsx'],
    },
  },
});
