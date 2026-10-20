# @git-averse/git-cli-exec

GitLocator, GitCommandBuilder (hardened argv/env), GitExecutor (run/stream), StderrClassifier, ProcessScheduler (priority classes), CatFileBatchPool

- Layer: L4 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`
- Runtime npm dependencies: none
- Public entry: `@git-averse/git-cli-exec` (`src/index.ts`)

## Module ownership

| Module              | Directory                   | Wave   |
| ------------------- | --------------------------- | ------ |
| M-11 `git-cli-exec` | `packages/git-cli-exec/src` | wave 3 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/git-cli-exec          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/git-cli-exec/src  # same, but only report errors under a directory
npx eslint packages/git-cli-exec                    # lint
npx vitest run --project exec                       # unit, type, property, golden, contract tests
npx vitest run --project exec:int                   # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
