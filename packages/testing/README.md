# @git-averse/testing

Test package: fakes for OS ports, ControllableProcessSpawner, FakeClock, InMemoryReadModel (read ports from data), scriptedPort stubs for write ports, defineContract harness, fast-check arbitraries, golden helpers, eventually, interleave

- Layer: test (test package)
- May import (workspace): `@git-averse/kernel`, `@git-averse/domain`, `@git-averse/ports`
- Runtime npm dependencies: `fast-check`
- Public entry: `@git-averse/testing` (`src/index.ts`)
- `@git-averse/testing/arb` (subpath export)

## Module ownership

| Module              | Directory              | Wave   |
| ------------------- | ---------------------- | ------ |
| M-09 `test-doubles` | `packages/testing/src` | wave 2 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/testing          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/testing/src  # same, but only report errors under a directory
npx eslint packages/testing                    # lint
npx vitest run --project testing               # unit, type, property, golden, contract tests
npx vitest run --project testing:int           # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
