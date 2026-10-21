# @git-averse/api-rewrite

0.4 method group (merge, rebase, interactive plan, cherry-pick, conflicts, sequencer) and in-progress events

- Layer: L5 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`, `@git-averse/application`, `@git-averse/api`
- Runtime npm dependencies: `zod`
- Public entry: `@git-averse/api-rewrite` (`src/index.ts`)

## Module ownership

| Module             | Directory                  | Wave   |
| ------------------ | -------------------------- | ------ |
| M-32 `api-rewrite` | `packages/api-rewrite/src` | wave 9 |

A module edits only its own directory. `package.json`, `tsconfig*.json` and `vitest.config.ts`
are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/api-rewrite         # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/api-rewrite/src # same, but only report errors under a directory
npx eslint packages/api-rewrite                   # lint
npx vitest run --project api-rewrite              # unit, type, property, golden, contract tests
npx vitest run --project api-rewrite:int          # integration / e2e tests
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
