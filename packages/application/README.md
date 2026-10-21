# @git-averse/application

Use cases: session/ (registry, RepoLock, generations, refresh, caches, governor, composite engine), queries/, commands/ (pipeline, snapshots, undo journal), local/, signing/, appstate/; later remote/, rewrite/, integrations/, search/, settings/, workspaces/, files/, terminal/, maintenance/

- Layer: L3 (prod package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`
- Runtime npm dependencies: `zod`
- Public entry: `@git-averse/application` (`src/index.ts`)

## Module ownership

| Module                         | Directory                               | Wave    |
| ------------------------------ | --------------------------------------- | ------- |
| M-12 `repo-session`            | `packages/application/src/session`      | wave 3  |
| M-15 `app-state`               | `packages/application/src/appstate`     | wave 4  |
| M-17 `query-services`          | `packages/application/src/queries`      | wave 5  |
| M-18 `command-pipeline`        | `packages/application/src/commands`     | wave 5  |
| M-20 `local-services`          | `packages/application/src/local`        | wave 6  |
| M-21 `signing-service`         | `packages/application/src/signing`      | wave 6  |
| M-27 `remote-services`         | `packages/application/src/remote`       | wave 8  |
| M-31 `rewrite-services`        | `packages/application/src/rewrite`      | wave 9  |
| M-33 `integration-core`        | `packages/application/src/integrations` | wave 10 |
| M-42 `search-index`            | `packages/application/src/search`       | wave 11 |
| M-43 `settings-profiles`       | `packages/application/src/settings`     | wave 11 |
| M-44 `workspaces`              | `packages/application/src/workspaces`   | wave 11 |
| M-45 `working-files`           | `packages/application/src/files`        | wave 11 |
| M-47 `terminal-service`        | `packages/application/src/terminal`     | wave 11 |
| M-49 `maintenance-diagnostics` | `packages/application/src/maintenance`  | wave 12 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/application          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/application/src  # same, but only report errors under a directory
npx eslint packages/application                    # lint
npx vitest run --project application               # unit, type, property, golden, contract tests
npx vitest run --project application:int           # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
