# @git-averse/git-cli-parsers

Pure, byte-level, chunk-safe streaming parsers from git porcelain output to domain records plus the FormatSpec builder; no node:* imports

- Layer: L4 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`
- Runtime npm dependencies: none
- Public entry: `@git-averse/git-cli-parsers` (`src/index.ts`)

## Module ownership

| Module                 | Directory                      | Wave   |
| ---------------------- | ------------------------------ | ------ |
| M-05 `git-cli-parsers` | `packages/git-cli-parsers/src` | wave 1 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/git-cli-parsers          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/git-cli-parsers/src  # same, but only report errors under a directory
npx eslint packages/git-cli-parsers                    # lint
npx vitest run --project parsers                       # unit, type, property, golden, contract tests
npx vitest run --project parsers:int                   # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
