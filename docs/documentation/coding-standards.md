# Coding standards

Rules for code under `packages/`. They implement [ADR-0002](../management/decisions/0002-core-architecture.md) and [ADR-0003](../management/decisions/0003-testing-strategy.md); the [architecture](architecture.md) explains the why. Everything marked **lint** is enforced mechanically in CI.

## 1. Language and compiler

- TypeScript 5, ESM only (`"type": "module"`), `module`/`moduleResolution: NodeNext`; relative imports carry the `.js` extension.
- `tsconfig.base.json` sets `strict`, `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`, `noImplicitOverride`, `noFallthroughCasesInSwitch`, `noPropertyAccessFromIndexSignature`, `verbatimModuleSyntax`, `isolatedModules`, `useUnknownInCatchVariables`, `lib: ["ES2022"]`, `target: ES2022`. Packages use `composite: true` and project references; `tsc -b` at the root must pass with no cycles.
- Runtime floor: Node 18.20 (`@types/node@18` pins the API surface). Production ABI: Electron's Node 22. **lint**: `using`, `Symbol.dispose`, `AbortSignal.any`, `Array.prototype.toSorted/toReversed/with`, `Object.groupBy`, `Promise.withResolvers` are banned; use kernel helpers (`Release`, `linkSignals`, `deferred()`).
- `node:*` imports are allowed only in `adapter-*`, `git-cli-exec`, `git-cli-engine`, `api` (type-only `worker_threads`), `host-*`, `git-fixtures` and test files. **lint** (`no-restricted-imports` per package).
- `electron` is not imported anywhere in Round 1. **lint**.

## 2. Package and module boundaries

- Import directions follow the matrix in [architecture.md §4](architecture.md#4-package-map-and-dependency-rules). **lint** (`eslint-plugin-boundaries` element types per package) and `dependency-cruiser` (no cycles, no orphan modules, no test package in production code).
- A module owns one directory (see the [implementation plan](../management/implementation-plan.md)). It edits nothing outside it. Package barrels (`src/index.ts`) and `package.json` are updated at the integration step by the lead.
- Each package exports exactly one public barrel. Deep imports (`@git-averse/kernel/src/...`) are banned. **lint**.
- Internal modules that are not part of the public API live under `src/internal/` or are simply not re-exported.

## 3. Naming

| Thing | Convention | Example |
|---|---|---|
| Files and directories | `kebab-case.ts`; tests `*.test.ts` beside the unit; property tests `*.prop.test.ts`; contract suites `*.contract.ts`; integration `*.int.test.ts`; e2e `*.e2e.test.ts`; benchmarks `*.bench.ts` | `stderr-classifier.ts`, `status-v2-parser.prop.test.ts` |
| Types and classes | `PascalCase`; no `I` prefix; ports end with `Port`; fakes start with `Fake`, `InMemory` or `Scripted`; decorators end with the decorated name | `RefsPort`, `FakeClock`, `TimingGitExecutor` |
| Branded value types | `PascalCase` type + `parseX()` (Result) and `unsafeX()` (throws, tests only) | `Oid`, `parseOid`, `unsafeOid` |
| Functions and variables | `camelCase`; booleans read as predicates | `isBare`, `hasCommitGraph` |
| Constants | `camelCase` for values, `SCREAMING_CASE` only for true compile-time constants | `maxWindowRows`, `NUL` |
| Error codes | `ErrorCode.PascalCase` string union | `'IndexLocked'` |
| Events | `area.pastTenseVerb` | `repo.changed`, `graph.replaced`, `op.finished` |
| API methods | `area.verb` | `graph.rows`, `commands.run` |
| Git subcommands in the builder | literal union of allowed subcommands | `sub('for-each-ref')` |

No default exports. No abbreviations except `id`, `oid`, `ref`, `dto`, `fs`, `env`.

## 4. Types and data

- Data is plain, immutable and serialisable: `readonly` fields, `ReadonlyArray`, `Readonly<Record>`; no classes for records. Classes are for things with behaviour and lifetime (services, executors, pools).
- `interface` for object shapes, `type` for unions and aliases. `enum` is banned; use `as const` arrays and derived unions. **lint**.
- `any` is banned (`unknown` plus narrowing). Non-null assertions (`!`) are banned in production code. Type assertions (`as`) require a one-line comment with the invariant. **lint**.
- Exhaustive `switch` over unions ends with `assertNever(x)`. **lint** (`switch-exhaustiveness-check`).
- Branded primitives (`Oid`, `RefName`, `RepoPath`, `RepoRelativePath`, `Revspec`, `Secret`) are constructed only through their `parse*` functions; the brand never crosses the API boundary (DTOs carry plain strings validated by zod).
- Binary data is `Uint8Array`, never `Buffer`, outside adapters. Text decoding happens once, at the parser or codec, with an explicit encoding.
- Dates are numbers (Unix seconds for git data, milliseconds from `ClockPort` for timing); `Date` objects do not appear in domain or application code.
- Paths: `RepoPath` is native and absolute; `RepoRelativePath` uses forward slashes, is NFC-normalised when it came from a file system, and never starts with `/` or contains `..` segments (validated).

## 5. Error handling

1. Expected failures return `Result`/`AsyncResult`; a function that can fail never throws for that case. Use `ok(value)`, `err(AppError.create(...))`, `Result.map`, `Result.andThen`, `Result.all`.
2. Exceptions are for defects only (broken invariants). They are caught and converted to `ErrorCode.Internal` only in `ApiServer.dispatch` and `CommandExecutor.run`. No other `catch` swallows an error; a `catch` either rethrows, converts a known external exception (e.g. `ENOENT` → `ErrorCode.NotFound`) or records a diagnostic and returns `err(...)`.
3. `AppError.create({ code, message, details, cause, retryable })` is the only way to build an error; it redacts. Never build `details` from raw user input or unredacted stderr.
4. Every `message` is a `Message { key, fallback, params }`. No string concatenation of user-facing text.
5. Streams: stop yielding on error, set `completion` to `err(...)` with `partial: true` when records were already yielded.
6. Cancellation: check `signal.aborted` at loop boundaries, pass the signal to every child call, return `err(Cancelled)`; never throw `AbortError` across a public surface. Timeouts are `Timeout`, not `Cancelled`.
7. Logging is not error handling: log at the boundary where the error is converted, once, with the correlation id.
8. **lint**: `@typescript-eslint/no-floating-promises`, `no-misused-promises`, `require-await` off, `prefer-promise-reject-errors`, `no-throw-literal`; custom rule: no `throw` in `domain/`, `ports/`, `git-cli-parsers/` except through `assertNever`/`invariant`.

## 6. Asynchrony and resources

- Every async public method takes `o?: CallOptions` as its last parameter and honours `signal`, `priority` and `timeoutMs`.
- Anything that allocates a process, watcher, timer or listener returns or registers a `Release`; owners release in `finally`. `dispose()` is idempotent and never throws.
- No `setTimeout`, `Date.now()`, `performance.now()`, `Math.random()` or `process.env` outside `adapter-node`, hosts and tests; use `ClockPort`, `EnvPort` and injected `Random`. **lint** (`no-restricted-globals`/`no-restricted-properties` per package).
- No unbounded buffering: parsers stream, caches are bounded, event buffers coalesce.
- Loops over large inputs call `await yieldEvery(budget)` (kernel) so the event loop stays responsive.

## 7. Git invocation

- All git commands go through `GitCommandBuilder`; never `spawn('git', ...)` outside `git-cli-exec` and `git-fixtures`. **lint**.
- Subcommands come from the literal allowlist; `-c` keys from `AllowedConfigKey`; revisions through `.rev()` (validated, `--end-of-options` added); pathspecs through `.pathspecs()` (after `--`, literal unless `.pathspecMagic()`).
- Secrets are `Secret` values and go through `.stdin()` or askpass; the builder rejects them in `.opt()`/`.flag()` at the type level and at runtime.
- Parsers are byte-based and chunk-safe, decode lazily, assert field counts and return `ParseError` instead of guessing.
- Every new command variant gets: an argv snapshot test, a golden corpus entry, and an integration test on real git.

## 8. Comments and documentation

- Every exported symbol has a TSDoc comment: one sentence of purpose, then invariants, failure codes (`@returns Err with IndexLocked when ...`) and cancellation behaviour where relevant.
- Comments explain *why*, not *what*. Reference git documentation sections or git versions when behaviour depends on them (`// %(ahead-behind:) needs git 2.41`).
- `TODO` and `FIXME` must carry an issue reference (`TODO(#123)`). **lint**.
- Public behaviour changes update `docs/documentation/*.md`; boundary changes need an ADR.

## 9. Lint and format

- ESLint 9 flat config at the root: `@eslint/js` recommended, `typescript-eslint` `strictTypeChecked` + `stylisticTypeChecked`, `eslint-plugin-import-x` (ordering, no cycles, no extraneous deps), `eslint-plugin-boundaries`, `eslint-config-prettier`. Per-package overrides add the restricted-import lists above.
- Prettier 3 (`printWidth: 100`, `singleQuote: true`, `trailingComma: all`, `semi: true`). Formatting is not discussed in reviews.
- `dependency-cruiser` config at the root validates the package graph and forbids cycles and orphans; run in CI and by `npm run check:boundaries`.
- `npm run check` = `tsc -b && eslint . && prettier --check . && depcruise packages`.

## 10. Commits, branches and pull requests

- Branches: `feat/<module-id>-<topic>`, `fix/<topic>`, `test/<topic>`, `docs/<topic>`, `chore/<topic>`.
- [Conventional Commits](https://www.conventionalcommits.org/) with the package short name as scope: `feat(parsers): status v2 parser`, `fix(session): buffer events during writes`, `test(exec): kill semantics on Windows`, `docs(adr): 0003 testing strategy`, `chore(scaffold): ...`. Breaking boundary changes use `!` and reference the ADR.
- One module per pull request where possible; a PR contains the module's code **and** its tests and golden files. The PR description lists the features covered (`F-xxx`) and the test layers added (U/T/P/G/C/I/E/B).
- User-visible changes add an entry under `[Unreleased]` in `CHANGELOG.md`.
- Commit messages and PR bodies end with the attribution lines required by the session that produced them.

## 11. Definition of done (per module)

A module is done when all of the following hold:

1. `npm run check` passes (types, lint, format, boundaries) and `tsc -b` shows no cycles.
2. All tests named in the module's row of the implementation plan exist and pass on the Linux push job; integration and contract tests pass on the full OS × git matrix for modules that touch processes, the file system or git output.
3. Coverage and mutation thresholds from ADR-0003 are met for the package group.
4. Golden corpora are recorded for git 2.43 and re-recordable through the matrix job.
5. The public API has TSDoc, and `index.ts` exports only what the plan's `interfaces` section lists.
6. No `TODO` without an issue, no skipped or quarantined test without an issue link.
7. The traceability table in the implementation plan is updated for the features the module covers.
8. For high-complexity modules: reviewed by the lead; for every module: reviewed by the test auditor for coverage, flakiness and determinism.
9. The module did not edit files outside its directory; integration edits (barrels, `package.json`, CI) are a separate commit by the lead.
