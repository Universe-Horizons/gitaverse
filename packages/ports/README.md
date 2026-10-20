# @git-averse/ports

Interfaces only: Git read/write ports, GitEngine record of ports, GitCapabilities, GraphSourcePort/GraphLayoutPort, OS ports (ProcessSpawner, FileSystem, FileWatcher, Clock, Env, DocumentStore, HttpClient, Gpg), Pathspec, queries; contract suites authored per port

- Layer: L2 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`
- Runtime npm dependencies: none
- Public entry: `@git-averse/ports` (`src/index.ts`)
- `@git-averse/ports/contracts` (subpath export)

## Module ownership

| Module       | Directory            | Wave   |
| ------------ | -------------------- | ------ |
| M-04 `ports` | `packages/ports/src` | wave 1 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/ports          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/ports/src  # same, but only report errors under a directory
npx eslint packages/ports                    # lint
npx vitest run --project ports               # unit, type, property, golden, contract tests
npx vitest run --project ports:int           # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
