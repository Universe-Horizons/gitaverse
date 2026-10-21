# @git-averse/git-cli-engine

Port implementations composed from exec + parsers: read/ (0.1), write/ (0.2), remote/ (0.3), rewrite/ (0.4), blame/ (0.6)

- Layer: L4 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`, `@git-averse/git-cli-parsers`, `@git-averse/git-cli-exec`
- Runtime npm dependencies: none
- Public entry: `@git-averse/git-cli-engine` (`src/index.ts`)

## Module ownership

| Module                        | Directory                             | Wave    |
| ----------------------------- | ------------------------------------- | ------- |
| M-13 `git-cli-read-engine`    | `packages/git-cli-engine/src/read`    | wave 4  |
| M-14 `git-cli-write-engine`   | `packages/git-cli-engine/src/write`   | wave 4  |
| M-25 `git-cli-remote-engine`  | `packages/git-cli-engine/src/remote`  | wave 8  |
| M-29 `git-cli-rewrite-engine` | `packages/git-cli-engine/src/rewrite` | wave 9  |
| M-41 `blame`                  | `packages/git-cli-engine/src/blame`   | wave 11 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/git-cli-engine          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/git-cli-engine/src  # same, but only report errors under a directory
npx eslint packages/git-cli-engine                    # lint
npx vitest run --project engine                       # unit, type, property, golden, contract tests
npx vitest run --project engine:int                   # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
