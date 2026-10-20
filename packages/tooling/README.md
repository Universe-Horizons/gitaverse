# @git-averse/tooling

Scaffold-owned scripts: check-traceability, golden re-record driver, bench baseline comparison

- Layer: tooling (tooling package)
- May import (workspace): none
- Runtime npm dependencies: none
- Public entry: `@git-averse/tooling` (`src/index.ts`)

## Module ownership

| Module          | Directory          | Wave |
| --------------- | ------------------ | ---- |
| scaffold (lead) | `packages/tooling` | -    |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/tooling          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/tooling/src  # same, but only report errors under a directory
npx eslint packages/tooling                    # lint
npx vitest run --project tooling               # unit, type, property, golden, contract tests
npx vitest run --project tooling:int           # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
