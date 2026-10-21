# @git-averse/adapter-hosting-gitea

0.5 HostingProviderPort for Gitea/Forgejo

- Layer: L4 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`
- Runtime npm dependencies: none
- Public entry: `@git-averse/adapter-hosting-gitea` (`src/index.ts`)

## Module ownership

| Module                       | Directory                            | Wave    |
| ---------------------------- | ------------------------------------ | ------- |
| M-39 `adapter-hosting-gitea` | `packages/adapter-hosting-gitea/src` | wave 10 |

A module edits only its own directory. `package.json`, `tsconfig*.json` and `vitest.config.ts`
are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/adapter-hosting-gitea # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/adapter-hosting-gitea/src # same, but only report errors under a directory
npx eslint packages/adapter-hosting-gitea         # lint
npx vitest run --project adapter-hosting-gitea    # unit, type, property, golden, contract tests
npx vitest run --project adapter-hosting-gitea:int # integration / e2e tests
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
