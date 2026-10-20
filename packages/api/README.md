# @git-averse/api

Boundary: zod schemas as source of wire types, redacting DTO mappers, ApiServer, ApiClient, InProcessTransport, MessagePortTransport, MethodGroup registry, read + app-state method groups

- Layer: L5 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`, `@git-averse/application`
- Runtime npm dependencies: `zod`
- Public entry: `@git-averse/api` (`src/index.ts`)

## Module ownership

| Module     | Directory          | Wave   |
| ---------- | ------------------ | ------ |
| M-19 `api` | `packages/api/src` | wave 6 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/api          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/api/src  # same, but only report errors under a directory
npx eslint packages/api                    # lint
npx vitest run --project api               # unit, type, property, golden, contract tests
npx vitest run --project api:int           # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
