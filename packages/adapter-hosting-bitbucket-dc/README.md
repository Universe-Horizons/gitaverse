# @git-averse/adapter-hosting-bitbucket-dc

0.5 HostingProviderPort for Bitbucket Data Center/Server (/rest/api/1.0, PAT)

- Layer: L4 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`
- Runtime npm dependencies: none
- Public entry: `@git-averse/adapter-hosting-bitbucket-dc` (`src/index.ts`)

## Module ownership

| Module                              | Directory                                   | Wave    |
| ----------------------------------- | ------------------------------------------- | ------- |
| M-37 `adapter-hosting-bitbucket-dc` | `packages/adapter-hosting-bitbucket-dc/src` | wave 10 |

A module edits only its own directory. `package.json`, `tsconfig*.json` and `vitest.config.ts`
are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/adapter-hosting-bitbucket-dc # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/adapter-hosting-bitbucket-dc/src # same, but only report errors under a directory
npx eslint packages/adapter-hosting-bitbucket-dc  # lint
npx vitest run --project adapter-hosting-bitbucket-dc # unit, type, property, golden, contract tests
npx vitest run --project adapter-hosting-bitbucket-dc:int # integration / e2e tests
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
