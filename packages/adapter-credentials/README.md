# @git-averse/adapter-credentials

0.3: CredentialStorePort via git credential fill/approve/reject + in-memory session store + remembered hosts; SshKeyService

- Layer: L4 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`
- Runtime npm dependencies: none
- Public entry: `@git-averse/adapter-credentials` (`src/index.ts`)

## Module ownership

| Module                     | Directory                          | Wave   |
| -------------------------- | ---------------------------------- | ------ |
| M-26 `adapter-credentials` | `packages/adapter-credentials/src` | wave 8 |

A module edits only its own directory. `package.json`, `tsconfig*.json` and `vitest.config.ts`
are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/adapter-credentials # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/adapter-credentials/src # same, but only report errors under a directory
npx eslint packages/adapter-credentials           # lint
npx vitest run --project adapter-credentials      # unit, type, property, golden, contract tests
npx vitest run --project adapter-credentials:int  # integration / e2e tests
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
