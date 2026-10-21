# @git-averse/application-testing

Test package: createTestSession, scenario() DSL with run/undo/redo/state helpers, journal fixtures,
and the shared real git engine for integration tests (`realGitEngineFactory`, `openLocalStack`;
see [testing.md §8.1](../../docs/documentation/testing.md)).

- Layer: test (test package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`, `@git-averse/application`, `@git-averse/git-cli-exec`, `@git-averse/git-cli-engine`, `@git-averse/adapter-node`, `@git-averse/testing`, `@git-averse/git-fixtures`
- Runtime npm dependencies: none
- Public entry: `@git-averse/application-testing` (`src/index.ts`)

## Module ownership

| Module                     | Directory                          | Wave   |
| -------------------------- | ---------------------------------- | ------ |
| M-16 `application-testing` | `packages/application-testing/src` | wave 4 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/application-testing          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/application-testing/src  # same, but only report errors under a directory
npx eslint packages/application-testing                    # lint
npx vitest run --project application-testing               # unit, type, property, golden, contract tests
npx vitest run --project application-testing:int           # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
