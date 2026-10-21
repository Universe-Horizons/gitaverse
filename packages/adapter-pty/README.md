# @git-averse/adapter-pty

0.6 PtyPort over node-pty (native, built per host ABI)

- Layer: L4 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/ports`
- Runtime npm dependencies: `node-pty`
- Public entry: `@git-averse/adapter-pty` (`src/index.ts`)

## Module ownership

| Module             | Directory                  | Wave    |
| ------------------ | -------------------------- | ------- |
| M-46 `adapter-pty` | `packages/adapter-pty/src` | wave 11 |

A module edits only its own directory. `package.json`, `tsconfig*.json` and `vitest.config.ts`
are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/adapter-pty         # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/adapter-pty/src # same, but only report errors under a directory
npx eslint packages/adapter-pty                   # lint
npx vitest run --project adapter-pty              # unit, type, property, golden, contract tests
npx vitest run --project adapter-pty:int          # integration / e2e tests
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
