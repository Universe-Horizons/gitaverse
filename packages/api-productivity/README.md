# @git-averse/api-productivity

0.6 method group (blame, search, settings, profiles, workspaces, files, terminal, notifications)

- Layer: L5 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`, `@git-averse/application`, `@git-averse/api`
- Runtime npm dependencies: `zod`
- Public entry: `@git-averse/api-productivity` (`src/index.ts`)

## Module ownership

| Module                  | Directory                       | Wave    |
| ----------------------- | ------------------------------- | ------- |
| M-48 `api-productivity` | `packages/api-productivity/src` | wave 11 |

A module edits only its own directory. `package.json`, `tsconfig*.json` and `vitest.config.ts`
are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/api-productivity    # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/api-productivity/src # same, but only report errors under a directory
npx eslint packages/api-productivity              # lint
npx vitest run --project api-productivity         # unit, type, property, golden, contract tests
npx vitest run --project api-productivity:int     # integration / e2e tests
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
