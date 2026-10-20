# @git-averse/kernel

Dependency-free primitives: Result/AsyncResult/ResultStream, AppError + ErrorCode + Message, Secret brand and redact, AbortSignal helpers (linkSignals, timeoutSignal, onAbort), EventBus, Logger/LoggerSink/Metrics interfaces, Lru, ByteBudget/ByteBoundedLru, SingleValueCache, singleFlight, yieldEvery, Release, assertNever/invariant

- Layer: L0 (prod package)
- May import (workspace): none
- Runtime npm dependencies: none
- Public entry: `@git-averse/kernel` (`src/index.ts`)

## Module ownership

| Module        | Directory             | Wave   |
| ------------- | --------------------- | ------ |
| M-01 `kernel` | `packages/kernel/src` | wave 0 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/kernel          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/kernel/src  # same, but only report errors under a directory
npx eslint packages/kernel                    # lint
npx vitest run --project kernel               # unit, type, property, golden, contract tests
npx vitest run --project kernel:int           # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
