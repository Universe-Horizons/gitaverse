# @git-averse/git-fixtures

Test package: RepoFixture builder over real git, makeIsolatedGitEnv (pinned config and dates), scenario catalogue, observableState, LargeRepoGenerator (fast-import), withExternalGit, skip helpers; uses node:child_process directly

- Layer: test (test package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`
- Runtime npm dependencies: none
- Public entry: `@git-averse/git-fixtures` (`src/index.ts`)

## Module ownership

| Module              | Directory                   | Wave   |
| ------------------- | --------------------------- | ------ |
| M-03 `git-fixtures` | `packages/git-fixtures/src` | wave 0 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/git-fixtures          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/git-fixtures/src  # same, but only report errors under a directory
npx eslint packages/git-fixtures                    # lint
npx vitest run --project git-fixtures               # unit, type, property, golden, contract tests
npx vitest run --project git-fixtures:int           # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
