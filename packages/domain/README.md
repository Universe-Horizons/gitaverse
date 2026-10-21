# @git-averse/domain

Branded value types and plain records (model/), columnar commit graph store and lane layout (graph/), hunk/line patch algebra (patch/), encoding/EOL/word-diff codecs (text/), later conflict model (conflicts/)

- Layer: L1 (prod package)
- May import (workspace): `@git-averse/kernel`
- Runtime npm dependencies: none
- Public entry: `@git-averse/domain` (`src/index.ts`)

## Module ownership

| Module                | Directory                       | Wave   |
| --------------------- | ------------------------------- | ------ |
| M-02 `domain-model`   | `packages/domain/src/model`     | wave 0 |
| M-06 `graph-engine`   | `packages/domain/src/graph`     | wave 1 |
| M-07 `text-codecs`    | `packages/domain/src/text`      | wave 1 |
| M-08 `patch-algebra`  | `packages/domain/src/patch`     | wave 1 |
| M-30 `conflict-model` | `packages/domain/src/conflicts` | wave 9 |

A module edits only its own directory. `package.json`, `tsconfig*.json`, `vitest.config.ts`
and the package barrel `src/index.ts` are scaffold/lead-owned.

## Commands

Run from the repository root:

```sh
npm run typecheck -w packages/domain          # tsc on source + tests (no build needed)
npm run typecheck:dir -- packages/domain/src  # same, but only report errors under a directory
npx eslint packages/domain                    # lint
npx vitest run --project domain               # unit, type, property, golden, contract tests
npx vitest run --project domain:int           # integration / e2e tests (real git)
```

See [contributing.md](../../docs/documentation/contributing.md) for the full workflow.
