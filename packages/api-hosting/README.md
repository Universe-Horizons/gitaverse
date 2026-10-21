# @git-averse/api-hosting

0.5 method group (accounts, OAuth flow events, PRs, issues, forks, CI status)

- Layer: L5 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`, `@git-averse/application`, `@git-averse/api`
- Runtime npm dependencies: `zod`
- Public entry: `@git-averse/api-hosting` (`src/index.ts`)

## Module ownership

| Module             | Directory                  | Wave    |
| ------------------ | -------------------------- | ------- |
| M-40 `api-hosting` | `packages/api-hosting/src` | wave 10 |

A module edits only its own directory. `package.json`, `tsconfig*.json` and `vitest.config.ts`
are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/api-hosting         # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/api-hosting/src # same, but only report errors under a directory
npx eslint packages/api-hosting                   # lint
npx vitest run --project api-hosting              # unit, type, property, golden, contract tests
npx vitest run --project api-hosting:int          # integration / e2e tests
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
