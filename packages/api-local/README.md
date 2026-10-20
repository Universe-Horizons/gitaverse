# @git-averse/api-local

Method group for 0.2 commands, undo journal and signing (commands.run, undo._, staging._, commit._, branch._, tag._, stash._, history._, worktree._, submodule._, ignore._, init._, hooks._, signing._; op._ events)

- Layer: L5 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`, `@git-averse/application`, `@git-averse/api`
- Runtime npm dependencies: `zod`
- Public entry: `@git-averse/api-local` (`src/index.ts`)

## Module ownership

| Module           | Directory                | Wave   |
| ---------------- | ------------------------ | ------ |
| M-24 `api-local` | `packages/api-local/src` | wave 7 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/api-local          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/api-local/src  # same, but only report errors under a directory
npx eslint packages/api-local                    # lint
npx vitest run --project api-local               # unit, type, property, golden, contract tests
npx vitest run --project api-local:int           # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
