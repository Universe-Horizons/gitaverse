# @git-averse/api-remote

0.3 method group (remotes, fetch, pull, push, clone, credentials, LFS) and credential.request events

- Layer: L5 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`, `@git-averse/application`, `@git-averse/api`
- Runtime npm dependencies: `zod`
- Public entry: `@git-averse/api-remote` (`src/index.ts`)

## Module ownership

| Module            | Directory                 | Wave   |
| ----------------- | ------------------------- | ------ |
| M-28 `api-remote` | `packages/api-remote/src` | wave 8 |

A module edits only its own directory. `package.json`, `tsconfig*.json` and `vitest.config.ts`
are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/api-remote          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/api-remote/src  # same, but only report errors under a directory
npx eslint packages/api-remote                    # lint
npx vitest run --project api-remote               # unit, type, property, golden, contract tests
npx vitest run --project api-remote:int           # integration / e2e tests
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
