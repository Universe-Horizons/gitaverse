# @git-averse/adapter-gpg

GpgPort implementation over ProcessSpawnerPort (gpg --with-colons, --gen-key)

- Layer: L4 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`
- Runtime npm dependencies: none
- Public entry: `@git-averse/adapter-gpg` (`src/index.ts`)

## Module ownership

| Module             | Directory                  | Wave   |
| ------------------ | -------------------------- | ------ |
| M-22 `adapter-gpg` | `packages/adapter-gpg/src` | wave 6 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/adapter-gpg          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/adapter-gpg/src  # same, but only report errors under a directory
npx eslint packages/adapter-gpg                    # lint
npx vitest run --project adapter-gpg               # unit, type, property, golden, contract tests
npx vitest run --project adapter-gpg:int           # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
