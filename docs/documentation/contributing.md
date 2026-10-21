# Contributing

How to set up the workspace, how packages consume each other without a build, and the exact commands a module owner runs. Rules for the code itself are in [coding-standards.md](coding-standards.md); test how-tos are in [testing.md](testing.md); module ownership is in the [implementation plan](../management/implementation-plan.md).

## 1. Setup

| Requirement | Version |
|---|---|
| Node | 22 for development (`nvm use`, reads `.nvmrc`); the code must still run on the 18.20 floor (`engines`, `@types/node@18`, CI runs 18.20 and 22) |
| npm | 10 (workspaces; no pnpm/yarn) |
| git | ≥ 2.39 on `PATH` for integration tests (2.43 locally) |

```sh
nvm install && nvm use      # Node 22 from .nvmrc
npm install                 # installs every workspace under packages/*
npm test                    # unit, type, property, golden, contract tests
npm run test:int            # integration + e2e tests against real git
npm run check               # build + typecheck + lint + format + boundaries + traceability
```

## 2. Workspace layout

```
package.json               npm workspaces (packages/*), root scripts, all dev tooling
tsconfig.base.json         strict compiler options shared by every package
tsconfig.json              solution file: project references to every package (tsc -b)
tsconfig.tools.json        type-checks the root vitest.*.ts files
tsconfig.eslint.json       type information for ESLint: one program over every package (src, tests, scripts)
vitest.config.ts           root Vitest run: two projects per package (see section 5)
vitest.shared.ts           project/alias/coverage builders shared by the root and package configs
vitest.setup.ts            FC_SEED / FC_NUM_RUNS for fast-check
eslint.config.js           flat config; per-package import, global and syntax restrictions
.dependency-cruiser.cjs    package edges, no cycles, no orphans, no test packages in production
stryker.config.json        mutation testing scope (parsers, domain/patch, domain/graph, kernel, application/commands)
packages/tooling/package-graph.json   single source of truth for package edges and lint policy
.github/CODEOWNERS         one entry per package and per module directory
packages/<name>/
  package.json             name, exports (see section 3), workspace + runtime dependencies
  tsconfig.json            composite build config (src only, tests excluded), references = may-import list
  tsconfig.test.json       no-emit type-check of src + tests, resolving workspace packages from source
  vitest.config.ts         per-package Vitest run (same projects as the root run)
  src/index.ts             the package's public barrel
```

Scaffold-owned files (everything above except module directories) are changed only by the lead at an integration step. `package-graph.json` is the one place where an allowed package edge is added; ESLint, dependency-cruiser and Vitest read it.

## 3. Consuming packages from source (no build step)

Every package's `package.json` declares a custom export condition, `@git-averse/source`, that points at TypeScript source:

```json
"exports": {
  ".": {
    "@git-averse/source": "./src/index.ts",
    "types": "./dist/index.d.ts",
    "default": "./dist/index.js"
  }
}
```

| Tool | How it picks the source |
|---|---|
| TypeScript | `tsconfig.base.json` sets `"customConditions": ["@git-averse/source"]`, so `import … from '@git-averse/kernel'` resolves to `packages/kernel/src/index.ts`. `tsconfig.test.json` (no emit, no references) therefore type-checks a package and its dependencies straight from source, whether or not anything was built. In `tsc -b` the same import is redirected to the referenced project's output, as project references require. |
| Vitest | `vitest.shared.ts` generates `resolve.alias` entries from every package's `exports` (the `@git-averse/source` target), so tests run against source. |
| ESLint | `import-x` uses its node resolver with the `@git-averse/source` condition; `eslint-plugin-boundaries` uses `packages/tooling/eslint/workspace-resolver.cjs`, which reads the same exports. |
| dependency-cruiser | `enhancedResolveOptions.conditionNames` starts with `@git-averse/source`. |
| Node at runtime | Without the condition Node resolves `dist/` (produced by `npm run build`). To run TypeScript directly: `npx tsx --conditions=@git-averse/source <file>`. |

Consequences:

- A module can be type-checked and tested while the modules it depends on are still placeholders or in progress; nothing has to be built first.
- `dist/` is only for `npm run build` (`tsc -b`), which also proves the project-reference graph has no cycles.
- A type error inside a dependency's source shows up in your type-check as well. `npm run typecheck:dir -- <dir>` filters the report to your directory (section 4).

### Subpath exports

| Specifier | Points to | Notes |
|---|---|---|
| `@git-averse/testing/arb` | `packages/testing/src/arb/index.ts` | fast-check arbitraries ([testing.md §6](testing.md)) |
| `@git-averse/ports/contracts` | `packages/ports/src/contracts/index.ts` | Contract suites. **Source-only, test-only**: excluded from the `ports` build (the suites import `@git-averse/testing`, which itself depends on `ports`), allowed only in test files |

Every other deep import (`@git-averse/kernel/src/...`, relative paths into another package) is a lint and depcruise error.

### Package barrels and module directories

Where a package hosts several modules, the scaffold already re-exports every module directory, so module owners never edit a shared file:

| Package | `src/index.ts` re-exports |
|---|---|
| `@git-averse/domain` | `./model`, `./graph`, `./text`, `./patch` |
| `@git-averse/application` | `./session`, `./appstate`, `./queries`, `./commands`, `./local`, `./signing` |
| `@git-averse/git-cli-engine` | `./read`, `./write` |

Each module directory starts with `index.ts` containing `export {};`. The module's own `index.ts` is its public surface; export only what the plan's `interfaces` section lists. Barrels are flat (`export * from './graph/index.js'`), so **exported names must be unique within a package**. A clash is reported by TypeScript as `TS2308` in the package `src/index.ts`; prefix the name with the module's area (`GraphFilter`, `PatchSelection`) and tell the lead if a shared name is really intended. Later-wave directories (for example `domain/src/conflicts`, `git-cli-engine/src/remote`) are added to the barrel by the lead when the module starts.

## 4. Commands for a module owner

Everything runs from the repository root. Replace `domain`/`graph` with your package and module directory; the Vitest project name is in your package's README (`git-cli-parsers` → `parsers`, `git-cli-exec` → `exec`, `git-cli-engine` → `engine`, otherwise the directory name).

| Goal | Command |
|---|---|
| Type-check only my directory (other errors are counted, not listed) | `npm run typecheck:dir -- packages/domain/src/graph` |
| Type-check my whole package from source | `npm run typecheck -w packages/domain` |
| Lint only my directory | `npx eslint packages/domain/src/graph` |
| Unit/type/property/golden/contract tests of my directory | `npx vitest run --project domain packages/domain/src/graph` |
| Integration/e2e tests of my directory | `npx vitest run --project domain:int packages/domain/src/graph` |
| Watch mode | `npx vitest --project domain packages/domain/src/graph` |
| Coverage of my package (thresholds of its group) | `npm run coverage -w packages/domain` |
| Format my files | `npx prettier --write packages/domain/src/graph` |
| Boundaries for my package | `npx depcruise packages/domain --config .dependency-cruiser.cjs` |

Before handing a module over, also run the whole gate: `npm run check && npm test && npm run test:int`.

## 5. Tests

Two Vitest projects per package, defined once in `vitest.shared.ts`:

| Project | Files | Pool |
|---|---|---|
| `<name>` | `src/**/*.test.ts` except integration/e2e (unit, `*.type.test.ts`, `*.prop.test.ts`, `*.golden.test.ts`, `*.contract.test.ts`); benches `src/**/*.bench.ts` | threads |
| `<name>:int` | `src/**/*.int.test.ts`, `src/**/*.e2e.test.ts` | forks, `--maxWorkers=4`, 30 s test timeout |

`npm test` runs `--project "!*:int"`, `npm run test:int` runs `--project "*:int"`, `npm run test:all` runs both. `passWithNoTests` is on, so empty packages pass. Coverage thresholds per package group (ADR-0003) are in `package-graph.json` → `coverageGroups`; package barrels (`src/index.ts`) are excluded from coverage. Integration tests always use the isolated environment from `@git-averse/git-fixtures`, never the developer's git configuration.

Test files (`*.test.ts`, `*.bench.ts`, `*.contract.ts`, `__e2e__/`, `__fixtures__/`, `ports/src/contracts/`) may import the test packages (`@git-averse/testing`, `@git-averse/git-fixtures`, `@git-averse/application-testing`), `vitest`, `fast-check` and `node:*`. Production files may not. Every production package lists the test packages it needs as `devDependencies`.

## 6. What the lint and boundary checks enforce

Per package, generated from `package-graph.json`:

- workspace imports only along the allowed edges ([architecture.md §4](architecture.md#4-package-map-and-dependency-rules)), checked twice: `@typescript-eslint/no-restricted-imports` and `boundaries/element-types` in ESLint, `edges-*` rules in dependency-cruiser;
- only package entry points (`boundaries/entry-point`, depcruise `no-deep-imports`);
- `node:*` only in `git-cli-exec`, `git-cli-engine`, `adapter-*`, `host-node`, the test packages, `tooling` and test files; `api` may import `node:worker_threads` for types only;
- `setTimeout`/`setInterval`/`setImmediate`, `Date.now`, `performance.now`, `Math.random` and `process.env` only in `adapter-node`, `host-node`, the test packages, `tooling` and test files; `process`, `Buffer` and `require` never in the pure packages (`kernel`, `domain`, `ports`, `application`, `git-cli-parsers`);
- no `throw` in production code of `domain`, `ports` and `git-cli-parsers` (use `Result`, `assertNever`, `invariant`);
- `spawn('git', …)` only in `git-cli-exec` and `git-fixtures`;
- npm runtime packages only when declared in the package's own `dependencies` (`import-x/no-extraneous-dependencies`; depcruise additionally limits the pure packages to zod in `application`);
- everywhere: no `electron`, no `enum`, no default exports, no `using`/`await using`, no `Symbol.dispose`, `AbortSignal.any`, `Object.groupBy`, `Promise.withResolvers`, `toSorted`/`toReversed`/`toSpliced`/`with`; `TODO`/`FIXME` need an issue (`TODO(#123)`); a type assertion (`as`, except `as const`) needs a comment on the same or the previous line in production code;
- no import cycles (`import-x/no-cycle`, depcruise `no-circular` including type-only imports) and no orphan modules.

## 7. Branches, commits and changelog

- Branches: `main` (stable) plus `feat/<module-id>-<topic>`, `fix/<topic>`, `test/<topic>`, `docs/<topic>`, `chore/<topic>`.
- Commits: [Conventional Commits](https://www.conventionalcommits.org/) with the package short name as scope ([coding-standards.md §10](coding-standards.md)).
- Every user-facing change adds an entry under `[Unreleased]` in `CHANGELOG.md`.
- The `docs/` folder contains Markdown only.
