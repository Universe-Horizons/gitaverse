import { fileURLToPath } from 'node:url';

import type { TestProjectInlineConfiguration } from 'vitest/config';

/** A `resolve.alias` entry (the root's workspace aliases: packages resolved from source). */
export interface Alias {
  readonly find: RegExp;
  readonly replacement: string;
}

const root = fileURLToPath(new URL('.', import.meta.url));

/**
 * Test projects of the desktop app, shared by its own config and the root one:
 * - `desktop`: the renderer in jsdom (JSX compiled by esbuild, tsconfig "jsx": "react-jsx");
 * - `desktop-main`: pure main-process code in node;
 * - `desktop:int`: the main process against the real core and real git (`npm run test:int`).
 */
export function desktopProjects(alias: Alias[]): TestProjectInlineConfiguration[] {
  return [
    {
      root,
      esbuild: { jsx: 'automatic' },
      test: {
        name: 'desktop',
        root,
        environment: 'jsdom',
        include: ['src/**/*.test.{ts,tsx}'],
        setupFiles: ['./vitest.setup.ts'],
        css: false,
      },
    },
    {
      root,
      resolve: { alias },
      test: {
        name: 'desktop-main',
        root,
        environment: 'node',
        include: ['electron/**/*.test.ts'],
        exclude: ['electron/**/*.int.test.ts'],
      },
    },
    {
      root,
      resolve: { alias },
      test: {
        name: 'desktop:int',
        root,
        environment: 'node',
        include: ['electron/**/*.int.test.ts'],
        pool: 'forks',
        testTimeout: 30_000,
        hookTimeout: 60_000,
      },
    },
  ];
}
