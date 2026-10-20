'use strict';
/**
 * dependency-cruiser rules for the package graph (architecture.md §4, coding-standards §2).
 * Allowed edges come from packages/tooling/package-graph.json, shared with eslint.config.js.
 *
 * Run: npm run depcruise
 */
const graph = require('./packages/tooling/package-graph.json');

const testPackages = graph.testPackages;

/** Test code: test files, benches, contract suites, e2e folders and the ports contracts folder. */
const testFile =
  '(\\.test\\.ts$|\\.bench\\.ts$|\\.contract\\.ts$|/__e2e__/|/__fixtures__/|^packages/ports/src/contracts/)';
const configFile = '(^|/)vitest\\.(config|shared|setup)\\.ts$';

const escapeRe = (s) => s.replace(/[-/\\^$*+?.()|[\]{}]/g, '\\$&');
const alternation = (dirs) => `(${dirs.map(escapeRe).join('|')})`;

const edgeRules = graph.packages.flatMap((pkg) => {
  const prodAllowed = [pkg.dir, ...pkg.mayImport];
  const testAllowed = [...new Set([...prodAllowed, ...testPackages])];
  return [
    {
      name: `edges-${pkg.dir}`,
      comment: `@git-averse/${pkg.dir} may import only: ${pkg.mayImport.join(', ') || 'nothing'} (architecture.md §4).`,
      severity: 'error',
      from: { path: `^packages/${escapeRe(pkg.dir)}/`, pathNot: [testFile, configFile] },
      to: { path: '^packages/[^/]+/', pathNot: `^packages/${alternation(prodAllowed)}/` },
    },
    {
      name: `edges-${pkg.dir}-tests`,
      comment: `Tests of @git-averse/${pkg.dir} may additionally import the test packages.`,
      severity: 'error',
      from: { path: [`^packages/${escapeRe(pkg.dir)}/.*${testFile}`] },
      to: { path: '^packages/[^/]+/', pathNot: `^packages/${alternation(testAllowed)}/` },
    },
  ];
});

const pureDirs = graph.packages.filter((p) => p.pure).map((p) => p.dir);
const prodDirs = graph.packages.filter((p) => p.kind === 'prod').map((p) => p.dir);

module.exports = {
  forbidden: [
    {
      name: 'no-circular',
      comment: 'No cycles between modules, including through type-only imports.',
      severity: 'error',
      from: {},
      to: { circular: true },
    },
    {
      name: 'no-orphans',
      comment: 'Every production module must be reachable from its package barrel.',
      severity: 'error',
      from: {
        orphan: true,
        pathNot: [
          testFile,
          configFile,
          '\\.d\\.ts$',
          '(^|/)src/index\\.ts$',
          '(^|/)src/(arb|contracts)/index\\.ts$',
          '^packages/tooling/(scripts|eslint)/',
          '\\.(c|m)?js$',
          '\\.json$',
        ],
      },
      to: {},
    },
    {
      name: 'not-to-test-packages',
      comment: 'Production code never imports a test package (architecture.md §4).',
      severity: 'error',
      from: { path: `^packages/${alternation(prodDirs)}/`, pathNot: [testFile, configFile] },
      to: { path: `^packages/${alternation(testPackages)}/` },
    },
    {
      name: 'no-deep-imports',
      comment: 'Other packages are imported only through their public entry points.',
      severity: 'error',
      from: { path: '^packages/([^/]+)/' },
      to: {
        path: '^packages/([^/]+)/',
        pathNot: [
          '^packages/$1/',
          '^packages/[^/]+/src/index\\.ts$',
          '^packages/testing/src/arb/index\\.ts$',
          '^packages/ports/src/contracts/index\\.ts$',
        ],
      },
    },
    {
      name: 'no-node-in-pure-packages',
      comment: 'kernel, domain, ports, application and git-cli-parsers never import node:*.',
      severity: 'error',
      from: { path: `^packages/${alternation(pureDirs)}/`, pathNot: [testFile, configFile] },
      to: { dependencyTypes: ['core'] },
    },
    {
      name: 'no-npm-in-pure-packages',
      comment: 'Pure packages import no npm runtime package, except zod in application.',
      severity: 'error',
      from: { path: `^packages/${alternation(pureDirs)}/`, pathNot: [testFile, configFile] },
      to: {
        dependencyTypes: [
          'npm',
          'npm-dev',
          'npm-optional',
          'npm-peer',
          'npm-no-pkg',
          'npm-unknown',
        ],
        pathNot: '^node_modules/zod/',
      },
    },
    {
      name: 'zod-only-in-application-and-api',
      severity: 'error',
      from: { path: `^packages/${alternation(pureDirs.filter((d) => d !== 'application'))}/` },
      to: { path: '^node_modules/zod/' },
    },
    {
      name: 'no-electron',
      comment: 'electron is not imported anywhere in Round 1.',
      severity: 'error',
      from: {},
      to: { path: '^electron$' },
    },
    {
      name: 'not-to-unresolvable',
      severity: 'error',
      from: { path: '^packages/' },
      to: { couldNotResolve: true },
    },
    ...edgeRules,
  ],
  options: {
    doNotFollow: { path: 'node_modules' },
    exclude: { path: ['^packages/[^/]+/dist/', '^coverage/', '__golden__'] },
    tsPreCompilationDeps: true,
    tsConfig: { fileName: 'tsconfig.tools.json' },
    enhancedResolveOptions: {
      exportsFields: ['exports'],
      conditionNames: ['@git-averse/source', 'types', 'import', 'node', 'default'],
      extensions: ['.ts', '.js', '.cjs', '.mjs', '.json', '.d.ts'],
      mainFields: ['module', 'main', 'types'],
    },
    reporterOptions: {
      text: { highlightFocused: true },
    },
  },
};
