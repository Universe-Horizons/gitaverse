# @git-averse/host-node

Composition root createCore() wiring locator → executor → engines → registry → services → api, dev CLI git-averse-core (doctor, open <path> graph|refs|status|diff|history|details --json), graceful shutdown

- Layer: L6 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`, `@git-averse/application`, `@git-averse/git-cli-parsers`, `@git-averse/git-cli-exec`, `@git-averse/git-cli-engine`, `@git-averse/adapter-node`, `@git-averse/adapter-gpg`, `@git-averse/api`, `@git-averse/api-local`
- Runtime npm dependencies: `commander`
- Public entry: `@git-averse/host-node` (`src/index.ts`)

## Module ownership

| Module           | Directory                | Wave   |
| ---------------- | ------------------------ | ------ |
| M-23 `host-node` | `packages/host-node/src` | wave 7 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/host-node          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/host-node/src  # same, but only report errors under a directory
npx eslint packages/host-node                    # lint
npx vitest run --project host-node               # unit, type, property, golden, contract tests
npx vitest run --project host-node:int           # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
