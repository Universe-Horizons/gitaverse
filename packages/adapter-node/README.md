# @git-averse/adapter-node

Node implementations of OS ports: NodeProcessSpawner, NodeFileSystem, two-level NodeFileWatcher (fs.watch + @parcel/watcher), SystemClock, NodeEnv, JsonFileDocumentStore, NodeHttpClient (undici), pino/console/ring-buffer logger sinks

- Layer: L4 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/ports`
- Runtime npm dependencies: `@parcel/watcher`, `pino`, `undici`
- Public entry: `@git-averse/adapter-node` (`src/index.ts`)

## Module ownership

| Module              | Directory                   | Wave   |
| ------------------- | --------------------------- | ------ |
| M-10 `adapter-node` | `packages/adapter-node/src` | wave 2 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/adapter-node          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/adapter-node/src  # same, but only report errors under a directory
npx eslint packages/adapter-node                    # lint
npx vitest run --project adapter-node               # unit, type, property, golden, contract tests
npx vitest run --project adapter-node:int           # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
