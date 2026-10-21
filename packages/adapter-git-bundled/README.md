# @git-averse/adapter-git-bundled

1.0 bundled-git locator strategy with system-git toggle

- Layer: L4 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/ports`, `@git-averse/git-cli-exec`
- Runtime npm dependencies: none
- Public entry: `@git-averse/adapter-git-bundled` (`src/index.ts`)

## Module ownership

| Module                     | Directory                          | Wave    |
| -------------------------- | ---------------------------------- | ------- |
| M-50 `adapter-git-bundled` | `packages/adapter-git-bundled/src` | wave 12 |

A module edits only its own directory. `package.json`, `tsconfig*.json` and `vitest.config.ts`
are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/adapter-git-bundled # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/adapter-git-bundled/src # same, but only report errors under a directory
npx eslint packages/adapter-git-bundled           # lint
npx vitest run --project adapter-git-bundled      # unit, type, property, golden, contract tests
npx vitest run --project adapter-git-bundled:int  # integration / e2e tests
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
