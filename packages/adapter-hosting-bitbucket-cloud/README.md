# @git-averse/adapter-hosting-bitbucket-cloud

0.5 HostingProviderPort for Bitbucket Cloud

- Layer: L4 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`
- Runtime npm dependencies: none
- Public entry: `@git-averse/adapter-hosting-bitbucket-cloud` (`src/index.ts`)

## Module ownership

| Module                                 | Directory                                      | Wave    |
| -------------------------------------- | ---------------------------------------------- | ------- |
| M-36 `adapter-hosting-bitbucket-cloud` | `packages/adapter-hosting-bitbucket-cloud/src` | wave 10 |

A module edits only its own directory. `package.json`, `tsconfig*.json` and `vitest.config.ts`
are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/adapter-hosting-bitbucket-cloud # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/adapter-hosting-bitbucket-cloud/src # same, but only report errors under a directory
npx eslint packages/adapter-hosting-bitbucket-cloud # lint
npx vitest run --project adapter-hosting-bitbucket-cloud # unit, type, property, golden, contract tests
npx vitest run --project adapter-hosting-bitbucket-cloud:int # integration / e2e tests
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
