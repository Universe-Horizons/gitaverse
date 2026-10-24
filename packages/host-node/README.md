# @gitaverse/host-node

Composition root createCore() wiring locator → executor → engines → registry → services → api, dev CLI gitaverse-core (doctor, open <path> graph|refs|status|diff|history|details --json), graceful shutdown

- Layer: L6 (prod package)
- May import (workspace): `@gitaverse/kernel`, `@gitaverse/domain`, `@gitaverse/ports`, `@gitaverse/application`, `@gitaverse/git-cli-parsers`, `@gitaverse/git-cli-exec`, `@gitaverse/git-cli-engine`, `@gitaverse/adapter-node`, `@gitaverse/adapter-gpg`, `@gitaverse/api`, `@gitaverse/api-local`
- Runtime npm dependencies: `commander`
- Public entry: `@gitaverse/host-node` (`src/index.ts`)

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
