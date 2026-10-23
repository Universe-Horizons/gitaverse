/**
 * Shared Vitest configuration for the root workspace run and for per-package runs.
 *
 * Every package gets two projects:
 * - `<project>`      unit, type, property, golden and contract tests (threads pool)
 * - `<project>:int`  integration and end-to-end tests (`*.int.test.ts`, `*.e2e.test.ts`, forks pool;
 *                    the `test:int` scripts pass `--maxWorkers=4`, a global option in Vitest 3)
 *
 * Workspace packages are resolved FROM SOURCE through `resolve.alias`, generated from each
 * package's `exports` map (the `@git-averse/source` condition), so no build step is needed.
 */
import { readFileSync, readdirSync, existsSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import type { TestProjectInlineConfiguration, ViteUserConfig } from 'vitest/config';

import { desktopProjects } from './apps/desktop/vitest.projects.js';

const rootDir = dirname(fileURLToPath(import.meta.url));

interface Alias {
  readonly find: RegExp;
  readonly replacement: string;
}

interface GraphPackage {
  readonly dir: string;
  readonly project: string;
  readonly coverage: string;
}

interface PackageGraph {
  readonly packages: readonly GraphPackage[];
  readonly coverageGroups: Readonly<Record<string, { lines: number; branches: number }>>;
}

interface PackageJson {
  readonly name: string;
  readonly exports?: Readonly<Record<string, Readonly<Record<string, string>>>>;
}

const sourceCondition = '@git-averse/source';

// JSON.parse returns unknown-shaped data; the file is scaffold-owned and validated by review.
const graph = JSON.parse(
  readFileSync(join(rootDir, 'packages/tooling/package-graph.json'), 'utf8'),
) as PackageGraph;

const testFileExcludes = ['**/node_modules/**', '**/dist/**'];
const intGlobs = ['src/**/*.int.test.ts', 'src/**/*.e2e.test.ts'];
const unitGlobs = ['src/**/*.test.ts', 'scripts/**/*.test.ts'];

/** Aliases `@git-averse/<pkg>[/<subpath>]` to the TypeScript source declared in package.json exports. */
export function workspaceAliases(): Alias[] {
  const aliases: Alias[] = [];
  const packagesDir = join(rootDir, 'packages');
  for (const dir of readdirSync(packagesDir)) {
    const pkgJsonPath = join(packagesDir, dir, 'package.json');
    if (!existsSync(pkgJsonPath)) continue;
    // Parsed package.json of a workspace package; only `name` and `exports` are read.
    const pkg = JSON.parse(readFileSync(pkgJsonPath, 'utf8')) as PackageJson;
    for (const [subpath, conditions] of Object.entries(pkg.exports ?? {})) {
      const target = conditions[sourceCondition];
      if (target === undefined) continue;
      const specifier = subpath === '.' ? pkg.name : `${pkg.name}/${subpath.slice(2)}`;
      aliases.push({
        find: new RegExp(`^${specifier.replace(/[/.-]/g, (c) => `\\${c}`)}$`),
        replacement: resolve(packagesDir, dir, target),
      });
    }
  }
  return aliases;
}

function findPackage(dir: string): GraphPackage {
  const pkg = graph.packages.find((p) => p.dir === dir);
  if (pkg === undefined) throw new Error(`Unknown package directory: ${dir}`);
  return pkg;
}

/** The two Vitest projects (unit and int) of one package. */
export function packageProjects(dir: string): TestProjectInlineConfiguration[] {
  const pkg = findPackage(dir);
  const root = join(rootDir, 'packages', dir);
  const alias = workspaceAliases();
  const setupFiles = [join(rootDir, 'vitest.setup.ts')];
  return [
    {
      resolve: { alias },
      test: {
        name: pkg.project,
        root,
        include: unitGlobs,
        exclude: [...testFileExcludes, ...intGlobs],
        pool: 'threads',
        setupFiles,
        benchmark: { include: ['src/**/*.bench.ts'] },
      },
    },
    {
      resolve: { alias },
      test: {
        name: `${pkg.project}:int`,
        root,
        include: intGlobs,
        exclude: testFileExcludes,
        pool: 'forks',
        testTimeout: 30_000,
        hookTimeout: 60_000,
        setupFiles,
      },
    },
  ];
}

type Thresholds = Record<string, { lines: number; branches: number }>;

/** Coverage thresholds per package group (ADR-0003), keyed by glob relative to `base`. */
export function coverageThresholds(
  dirs: readonly string[],
  base: (dir: string) => string,
): Thresholds {
  const thresholds: Thresholds = {};
  for (const dir of dirs) {
    const group = graph.coverageGroups[findPackage(dir).coverage];
    if (group !== undefined) thresholds[`${base(dir)}src/**/*.ts`] = { ...group };
  }
  return thresholds;
}

const coverageExclude = [
  // Package barrels are scaffold-owned re-export lists; module index files stay measured.
  '**/src/index.ts',
  '**/*.test.ts',
  '**/*.bench.ts',
  '**/*.contract.ts',
  '**/__golden__/**',
  '**/__e2e__/**',
  '**/__fixtures__/**',
  '**/dist/**',
];

/** Root configuration: every package's projects plus merged coverage. */
export function rootVitestConfig(): ViteUserConfig {
  const dirs = graph.packages.map((p) => p.dir);
  return {
    test: {
      // apps/desktop has its own projects (jsdom renderer, node main); coverage is its own run.
      projects: [
        ...dirs.flatMap((dir) => packageProjects(dir)),
        ...desktopProjects(workspaceAliases()),
      ],
      passWithNoTests: true,
      coverage: {
        provider: 'v8',
        reportsDirectory: join(rootDir, 'coverage'),
        include: ['packages/*/src/**/*.ts'],
        exclude: coverageExclude,
        reporter: ['text-summary', 'html', 'json-summary'],
        thresholds: coverageThresholds(dirs, (dir) => `packages/${dir}/`),
      },
    },
  };
}

/** Configuration used when Vitest runs inside one package (`npm test -w packages/<dir>`). */
export function packageVitestConfig(dir: string): ViteUserConfig {
  return {
    test: {
      projects: packageProjects(dir),
      passWithNoTests: true,
      coverage: {
        provider: 'v8',
        reportsDirectory: join(rootDir, 'coverage', dir),
        include: ['src/**/*.ts'],
        exclude: coverageExclude,
        reporter: ['text-summary', 'html', 'json-summary'],
        thresholds: coverageThresholds([dir], () => ''),
      },
    },
  };
}
