// ESLint 9 flat config for the Gitaverse monorepo (coding-standards.md §1, §2, §5, §6, §9).
// Package edges and per-package policy come from packages/tooling/package-graph.json.
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import js from '@eslint/js';
import prettier from 'eslint-config-prettier';
import boundaries from 'eslint-plugin-boundaries';
import { createNodeResolver, importX } from 'eslint-plugin-import-x';
import tseslint from 'typescript-eslint';

const rootDir = dirname(fileURLToPath(import.meta.url));
const graph = JSON.parse(
  readFileSync(join(rootDir, 'packages/tooling/package-graph.json'), 'utf8'),
);
const allDirs = graph.packages.map((p) => p.dir);
const testPackages = graph.testPackages;

/** Files that are test code (may use node:*, test packages, timers, non-null assertions). */
const testFiles = [
  '**/*.test.ts',
  '**/*.bench.ts',
  '**/*.contract.ts',
  '**/__e2e__/**/*.ts',
  '**/__fixtures__/**/*.ts',
  'packages/ports/src/contracts/**/*.ts',
];
const configFiles = ['**/vitest.config.ts', 'vitest.shared.ts', 'vitest.setup.ts', '*.js', '*.cjs'];

const sourceSubpaths = ['src/index.ts', 'src/arb/index.ts', 'src/contracts/index.ts'];

// ---------------------------------------------------------------------------------------------
// Local rules
// ---------------------------------------------------------------------------------------------

const localPlugin = {
  meta: { name: 'gitaverse-local' },
  rules: {
    'todo-issue': {
      meta: {
        type: 'suggestion',
        schema: [],
        messages: { missing: 'TODO/FIXME must reference an issue, e.g. TODO(#123).' },
      },
      create(context) {
        return {
          Program() {
            for (const comment of context.sourceCode.getAllComments()) {
              if (/\b(TODO|FIXME)\b(?!\(#\d+\))/.test(comment.value)) {
                context.report({ loc: comment.loc, messageId: 'missing' });
              }
            }
          },
        };
      },
    },
    'assertion-comment': {
      meta: {
        type: 'suggestion',
        schema: [],
        messages: {
          missing:
            'Type assertions need a one-line comment stating the invariant (coding-standards §4).',
        },
      },
      create(context) {
        let commentLines;
        const lines = () => {
          if (commentLines === undefined) {
            commentLines = new Set();
            for (const c of context.sourceCode.getAllComments()) {
              for (let l = c.loc.start.line; l <= c.loc.end.line; l++) commentLines.add(l);
            }
          }
          return commentLines;
        };
        const check = (node) => {
          const t = node.typeAnnotation;
          if (
            t.type === 'TSTypeReference' &&
            t.typeName.type === 'Identifier' &&
            t.typeName.name === 'const'
          )
            return;
          const set = lines();
          for (let l = node.loc.start.line - 1; l <= node.loc.end.line; l++) if (set.has(l)) return;
          context.report({ node, messageId: 'missing' });
        };
        return { TSAsExpression: check, TSTypeAssertion: check };
      },
    },
  },
};

// ---------------------------------------------------------------------------------------------
// Restriction builders
// ---------------------------------------------------------------------------------------------

/** APIs newer than the Node 18.20 floor (coding-standards §1). Applies everywhere. */
const post18Properties = [
  {
    object: 'AbortSignal',
    property: 'any',
    message: 'Node 18: use linkSignals() from @gitaverse/kernel.',
  },
  {
    object: 'Symbol',
    property: 'dispose',
    message: 'Node 18: use Release handles from @gitaverse/kernel.',
  },
  {
    object: 'Symbol',
    property: 'asyncDispose',
    message: 'Node 18: use Release handles from @gitaverse/kernel.',
  },
  { object: 'Object', property: 'groupBy', message: 'Node 18: not available.' },
  { object: 'Map', property: 'groupBy', message: 'Node 18: not available.' },
  {
    object: 'Promise',
    property: 'withResolvers',
    message: 'Node 18: use deferred() from @gitaverse/kernel.',
  },
  { object: 'Array', property: 'fromAsync', message: 'Node 18: not available.' },
  { property: 'toSorted', message: 'Node 18: copy with slice() then sort().' },
  { property: 'toReversed', message: 'Node 18: copy with slice() then reverse().' },
  { property: 'toSpliced', message: 'Node 18: copy with slice() then splice().' },
  { property: 'with', message: 'Node 18: Array.prototype.with is not available; copy and assign.' },
];

const impureProperties = [
  { object: 'Date', property: 'now', message: 'Use ClockPort (coding-standards §6).' },
  { object: 'performance', property: 'now', message: 'Use ClockPort (coding-standards §6).' },
  { object: 'Math', property: 'random', message: 'Inject a Random source (coding-standards §6).' },
  { object: 'process', property: 'env', message: 'Use EnvPort (coding-standards §6).' },
];

const timerGlobals = [
  'setTimeout',
  'setInterval',
  'setImmediate',
  'clearTimeout',
  'clearInterval',
  'clearImmediate',
].map((name) => ({ name, message: 'Use ClockPort / kernel timers (coding-standards §6).' }));
const pureGlobals = [
  { name: 'process', message: 'Pure packages never touch process (architecture §4).' },
  { name: 'Buffer', message: 'Use Uint8Array outside adapters (coding-standards §4).' },
  { name: 'require', message: 'ESM only.' },
];

const baseSyntax = [
  {
    selector: "VariableDeclaration[kind='using']",
    message: 'Node 18: `using` is banned; use Release handles.',
  },
  {
    selector: "VariableDeclaration[kind='await using']",
    message: 'Node 18: `await using` is banned; use Release handles.',
  },
  {
    selector: 'TSEnumDeclaration',
    message: 'enum is banned; use `as const` arrays and derived unions.',
  },
];
const spawnNames = '/^(spawn|spawnSync|exec|execSync|execFile|execFileSync|fork)$/';
const spawnGitSyntax = [
  {
    selector: `CallExpression[callee.name=${spawnNames}][arguments.0.value='git']`,
    message: 'Spawn git only through GitCommandBuilder/GitExecutor (git-cli-exec) or git-fixtures.',
  },
  {
    selector: `CallExpression[callee.property.name=${spawnNames}][arguments.0.value='git']`,
    message: 'Spawn git only through GitCommandBuilder/GitExecutor (git-cli-exec) or git-fixtures.',
  },
];
const noThrowSyntax = [
  {
    selector: 'ThrowStatement',
    message: 'No throw in domain/ports/parsers; return Result or use assertNever/invariant.',
  },
];

function blockFor(pkg, isTest) {
  const allowed = new Set([pkg.dir, ...pkg.mayImport, ...(isTest ? testPackages : [])]);
  const forbidden = allDirs.filter((d) => !allowed.has(d));

  const patterns = [
    {
      group: [
        '@gitaverse/*/**',
        '!@gitaverse/testing/arb',
        ...(isTest ? ['!@gitaverse/ports/contracts'] : []),
      ],
      message: 'Deep imports are banned; import the package barrel (coding-standards §2).',
    },
  ];
  if (forbidden.length > 0) {
    patterns.push({
      group: forbidden.map((d) => `@gitaverse/${d}`),
      message: `@gitaverse/${pkg.dir} may not import this package (architecture.md §4).`,
    });
  }
  const paths = [{ name: 'electron', message: 'electron is not imported anywhere in Round 1.' }];
  if (!isTest && pkg.kind === 'prod') {
    patterns.push({
      group: ['vitest', 'vitest/**', '@vitest/*', 'fast-check'],
      message: 'Test libraries are only allowed in test files and test packages.',
    });
  }
  const nodeBanned = !isTest && pkg.node !== 'all';
  if (nodeBanned && pkg.node === 'worker-threads-types') {
    patterns.push({
      group: ['node:*', '!node:worker_threads'],
      message: 'node:* is not allowed in this package.',
    });
    paths.push({
      name: 'node:worker_threads',
      allowTypeImports: true,
      message: 'api may import node:worker_threads for types only.',
    });
  } else if (nodeBanned) {
    patterns.push({
      group: ['node:*'],
      message: 'node:* is not allowed in this package (coding-standards §1).',
    });
  }

  const globals = [];
  const properties = [...post18Properties];
  if (!isTest && !pkg.impureGlobals) {
    globals.push(...timerGlobals);
    properties.push(...impureProperties);
  }
  if (!isTest && pkg.pure) globals.push(...pureGlobals);

  const syntax = [...baseSyntax];
  if (!pkg.spawnGit) syntax.push(...spawnGitSyntax);
  if (!isTest && pkg.noThrow) syntax.push(...noThrowSyntax);

  const files = [`packages/${pkg.dir}/**/*.ts`];
  const pkgDir = join(rootDir, 'packages', pkg.dir);
  return {
    name: `gitaverse/package/${pkg.dir}${isTest ? '/tests' : ''}`,
    files: isTest
      ? testFiles.flatMap((g) => {
          if (!g.startsWith('packages/')) return [`packages/${pkg.dir}/${g}`];
          return g.startsWith(`packages/${pkg.dir}/`) ? [g] : [];
        })
      : files,
    ...(isTest ? {} : { ignores: [...testFiles, '**/vitest.config.ts'] }),
    rules: {
      '@typescript-eslint/no-restricted-imports': ['error', { paths, patterns }],
      'no-restricted-globals': ['error', ...globals],
      'no-restricted-properties': ['error', ...properties],
      'no-restricted-syntax': ['error', ...syntax],
      'import-x/no-nodejs-modules': nodeBanned
        ? [
            'error',
            pkg.node === 'worker-threads-types'
              ? { allow: ['node:worker_threads', 'worker_threads'] }
              : {},
          ]
        : 'off',
      'import-x/no-extraneous-dependencies': [
        'error',
        {
          devDependencies: isTest || pkg.kind === 'tooling',
          peerDependencies: true,
          optionalDependencies: false,
          packageDir: [pkgDir, rootDir],
        },
      ],
      'boundaries/element-types': [
        'error',
        { default: 'disallow', rules: [{ from: [pkg.dir], allow: [...allowed] }] },
      ],
    },
  };
}

// The contracts folder in ports is test code; it lives in ports but may import the test packages.
const packageBlocks = graph.packages.flatMap((pkg) => [blockFor(pkg, false), blockFor(pkg, true)]);

export default tseslint.config(
  {
    name: 'gitaverse/ignores',
    ignores: [
      '**/dist/**',
      '**/node_modules/**',
      'coverage/**',
      'reports/**',
      '.stryker-tmp/**',
      'docs/**',
      // apps/* have their own ESLint config (browser + React); see apps/desktop/eslint.config.js.
      'apps/**',
      '**/__golden__/**',
      // Rust build output (rustdoc emits JS) and the Rust crates.
      'target/**',
      'crates/**',
    ],
  },
  js.configs.recommended,
  ...tseslint.configs.strictTypeChecked,
  ...tseslint.configs.stylisticTypeChecked,
  importX.flatConfigs.recommended,
  importX.flatConfigs.typescript,
  {
    name: 'gitaverse/base',
    languageOptions: {
      ecmaVersion: 2022,
      sourceType: 'module',
      parserOptions: {
        project: ['./tsconfig.eslint.json', './tsconfig.tools.json'],
        tsconfigRootDir: rootDir,
      },
    },
    plugins: { boundaries, local: localPlugin },
    settings: {
      'import-x/resolver-next': [
        createNodeResolver({
          conditionNames: ['@gitaverse/source', 'types', 'import', 'node', 'default'],
          extensions: ['.ts', '.js', '.json', '.node'],
          extensionAlias: { '.js': ['.ts', '.js'] },
        }),
      ],
      'import-x/internal-regex': '^@gitaverse/',
      'import/resolver': { [join(rootDir, 'packages/tooling/eslint/workspace-resolver.cjs')]: {} },
      'boundaries/include': ['packages/**/*.ts'],
      'boundaries/elements': allDirs.map((dir) => ({
        type: dir,
        pattern: `packages/${dir}`,
        mode: 'folder',
      })),
    },
    rules: {
      // Types and data (coding-standards §4)
      '@typescript-eslint/consistent-type-definitions': ['error', 'interface'],
      '@typescript-eslint/consistent-type-imports': ['error', { fixStyle: 'inline-type-imports' }],
      '@typescript-eslint/switch-exhaustiveness-check': [
        'error',
        { considerDefaultExhaustiveForUnions: false, requireDefaultForNonUnion: false },
      ],
      '@typescript-eslint/restrict-template-expressions': ['error', { allowNumber: true }],
      // Error handling (coding-standards §5)
      '@typescript-eslint/require-await': 'off',
      '@typescript-eslint/only-throw-error': 'error',
      '@typescript-eslint/prefer-promise-reject-errors': 'error',
      '@typescript-eslint/no-floating-promises': 'error',
      '@typescript-eslint/no-misused-promises': 'error',
      // Imports (coding-standards §2, §3)
      'import-x/no-default-export': 'error',
      'import-x/no-cycle': ['error', { ignoreExternal: true }],
      'import-x/no-self-import': 'error',
      'import-x/no-duplicates': 'error',
      'import-x/no-unresolved': 'off',
      'import-x/named': 'off',
      // TypeScript reports conflicting re-exports (TS2308); this rule also flags `export *` of an empty module.
      'import-x/export': 'off',
      'import-x/namespace': 'off',
      'import-x/order': [
        'error',
        {
          groups: ['builtin', 'external', 'internal', 'parent', 'sibling', 'index'],
          'newlines-between': 'always',
          alphabetize: { order: 'asc', caseInsensitive: true },
        },
      ],
      // Boundaries (architecture.md §4)
      'boundaries/entry-point': [
        'error',
        { default: 'disallow', rules: [{ target: allDirs, allow: sourceSubpaths }] },
      ],
      // Post-Node-18 APIs and syntax everywhere (overridden per package with the full lists).
      'no-restricted-properties': ['error', ...post18Properties],
      'no-restricted-syntax': ['error', ...baseSyntax],
      'local/todo-issue': 'error',
      'local/assertion-comment': 'error',
    },
  },
  ...packageBlocks,
  {
    name: 'gitaverse/tests',
    files: testFiles,
    rules: {
      '@typescript-eslint/no-non-null-assertion': 'off',
      '@typescript-eslint/unbound-method': 'off',
      'local/assertion-comment': 'off',
    },
  },
  {
    name: 'gitaverse/config-files',
    files: configFiles,
    rules: {
      'import-x/no-default-export': 'off',
      'import-x/no-named-as-default-member': 'off',
      'import-x/no-extraneous-dependencies': [
        'error',
        { devDependencies: true, packageDir: [rootDir] },
      ],
    },
  },
  {
    name: 'gitaverse/js',
    files: ['**/*.js', '**/*.cjs'],
    extends: [tseslint.configs.disableTypeChecked],
    languageOptions: {
      globals: {
        require: 'readonly',
        module: 'writable',
        exports: 'writable',
        __dirname: 'readonly',
        process: 'readonly',
        console: 'readonly',
      },
    },
    rules: {
      '@typescript-eslint/no-require-imports': 'off',
      'local/assertion-comment': 'off',
    },
  },
  {
    name: 'gitaverse/cjs',
    files: ['**/*.cjs'],
    languageOptions: { sourceType: 'commonjs' },
  },
  prettier,
);
