# @git-averse/adapter-hosting-github

0.5 HostingProviderPort for GitHub.com and GitHub Enterprise Server

- Layer: L4 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`
- Runtime npm dependencies: none
- Public entry: `@git-averse/adapter-hosting-github` (`src/index.ts`)

## Module ownership

| Module                        | Directory                             | Wave    |
| ----------------------------- | ------------------------------------- | ------- |
| M-34 `adapter-hosting-github` | `packages/adapter-hosting-github/src` | wave 10 |

A module edits only its own directory. `package.json`, `tsconfig*.json` and `vitest.config.ts`
are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/adapter-hosting-github # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/adapter-hosting-github/src # same, but only report errors under a directory
npx eslint packages/adapter-hosting-github        # lint
npx vitest run --project adapter-hosting-github   # unit, type, property, golden, contract tests
npx vitest run --project adapter-hosting-github:int # integration / e2e tests
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
