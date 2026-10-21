# @git-averse/adapter-hosting-azure

0.5 HostingProviderPort for Azure DevOps Services

- Layer: L4 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`
- Runtime npm dependencies: none
- Public entry: `@git-averse/adapter-hosting-azure` (`src/index.ts`)

## Module ownership

| Module                       | Directory                            | Wave    |
| ---------------------------- | ------------------------------------ | ------- |
| M-38 `adapter-hosting-azure` | `packages/adapter-hosting-azure/src` | wave 10 |

A module edits only its own directory. `package.json`, `tsconfig*.json` and `vitest.config.ts`
are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/adapter-hosting-azure # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/adapter-hosting-azure/src # same, but only report errors under a directory
npx eslint packages/adapter-hosting-azure         # lint
npx vitest run --project adapter-hosting-azure    # unit, type, property, golden, contract tests
npx vitest run --project adapter-hosting-azure:int # integration / e2e tests
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
