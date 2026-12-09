# Round 1 report — headless core

> **Archived:** this records how Gitaverse was planned and built during 2026. It is kept for history and is no longer kept up to date.

Final audit of Round 1 (Waves 0–7, modules M-01 to M-24) of the [implementation plan](../management/implementation-plan.md). Written by the lead auditor on 2026-10-21.

**Verdict: Round 1 is complete.** The 0.1 (read-only) and 0.2 (local operations) core milestones are met on Linux with git 2.43. Every pipeline gate passes on a clean build, and all 24 modules are implemented and approved in review. Four defects were fixed during this audit (see §6). The two biggest open risks are:

- the `@parcel/watcher` race that misses nested directories created right after a watch starts (§7, item 1);
- no evidence yet from the OS × git-version matrix, because only Linux and git 2.43 were run (§7, item 2).

## 1. What was built

A headless Git client core in TypeScript: 16 npm workspace packages, no UI and no Electron dependency. The layers follow [ADR-0002](../management/decisions/0002-core-architecture.md):

- **kernel / domain / ports:**
  - kernel: `Result`/`AppError`, cancellation, caches, event bus, `Secret` and redaction.
  - domain: value types, the columnar commit-graph store and lane layout, the hunk/line patch algebra, and text codecs.
  - ports: the `GitEngine` record, OS ports and `GpgPort`.
- **git CLI adapters:**
  - `git-cli-parsers`: streaming parsers, with golden corpora for git 2.43.
  - `git-cli-exec`: locator, hardened command builder, executor, scheduler, stderr classifier, and a `cat-file` pool.
  - `git-cli-engine`: the read and write engines, with contract suites run against real git.
- **OS adapters:** `adapter-node` (spawner, file system, two-level watcher, clock, env, document store, HTTP, pino sinks) and `adapter-gpg`.
- **application:**
  - repository session: locks, refresh, caches and governor;
  - persisted app state;
  - query services: graph, log, status, diffs, history, avatars;
  - command pipeline: an undo/redo journal with snapshot commits under `refs/gitaverse/undo`, and compare-and-swap undo;
  - local services: about 50 command kinds (staging, commit, branches, tags, stashes, reset/revert, worktrees, submodules, ignore, init, hooks);
  - signing service.
- **API:** `api` (zod schemas, DTOs, `ApiServer`/`ApiClient`, in-process and MessagePort transports, read and app-state methods, events) and `api-local` (local commands, undo, signing).
- **Host:** `host-node`. `createCore()` wires everything, including the `api-local` group, which is the 0.2 milestone. It also provides the `gitaverse-core` dev CLI (`doctor`, `graph`, `refs`, `status`, `diff`, `history`, `details`, `serve --message-port`).
- **Test support:**
  - `testing`: fakes, scripted ports, contract harness, arbitraries;
  - `git-fixtures`: an isolated git environment, the `RepoFixture` DSL and `observableState`;
  - `application-testing`: the scenario DSL;
  - `tooling`: the package graph, traceability check, golden recorder, and per-directory typecheck.

## 2. Modules

Implementers: Opus for high-complexity modules and Sonnet for the rest (15 Opus, 9 Sonnet). Reviews were by Fable for every module except M-20, which Opus reviewed.

- **Tests** are passing tests in the module's directory from the final full run. "Unit" covers unit, type, property, golden and contract tests; "Int" covers integration and e2e tests.
- **Coverage** is lines / branches over unit and integration tests together (`npm run coverage`, merged report, barrels excluded).
- **Mutation** is the Stryker score from the module's review run, or from the integration run for kernel (see §4).

| Module | Directory | Implementer | Reviewer | Status | Unit | Int | Coverage % (L / B) | Mutation |
|---|---|---|---|---|---:|---:|---|---|
| M-01 kernel | `kernel/src` | Opus | Fable | Done | 318 | 0 | 100.00 / 99.37 | 91.46 % |
| M-02 domain-model | `domain/src/model` | Sonnet | Fable | Done | 246 | 33 | 100.00 / 99.56 | — |
| M-03 git-fixtures | `git-fixtures/src` | Sonnet | Fable | Done | 121 | 162 | 99.72 / 95.49 | — |
| M-04 ports | `ports/src` | Opus | Fable | Done | 42 | 0 | 100.00 / 100.00 | — (types) |
| M-05 git-cli-parsers | `git-cli-parsers/src` | Opus | Fable | Done | 670 | 83 | 100.00 / 97.06 | 84.78 % |
| M-06 graph-engine | `domain/src/graph` | Opus | Fable | Done | 133 | 8 | 100.00 / 97.24 | 82.05 % |
| M-07 text-codecs | `domain/src/text` | Sonnet | Fable | Done | 104 | 0 | 100.00 / 95.11 | — |
| M-08 patch-algebra | `domain/src/patch` | Opus | Fable | Done | 134 | 12 | 99.88 / 95.96 | 90.91 % |
| M-09 test-doubles | `testing/src` | Opus | Fable | Done | 347 | 19 | 99.45 / 97.37 | — |
| M-10 adapter-node | `adapter-node/src` | Opus | Fable | Done (watcher defect open) | 188 | 56 | 96.82 / 95.96 | — |
| M-11 git-cli-exec | `git-cli-exec/src` | Opus | Fable | Done | 477 | 29 | 99.34 / 96.43 | 95.07 % (command + errors) |
| M-12 repo-session | `application/src/session` | Opus | Fable | Done | 283 | 7 | 99.21 / 98.50 | — |
| M-13 git-cli-read-engine | `git-cli-engine/src/read` | Opus | Fable | Done | 127 | 282 | 99.58 / 99.43 | — |
| M-14 git-cli-write-engine | `git-cli-engine/src/write` | Opus | Fable | Done | 143 | 155 | 100.00 / 96.70 | — |
| M-15 app-state | `application/src/appstate` | Sonnet | Fable | Done | 106 | 0 | 100.00 / 99.67 | — |
| M-16 application-testing | `application-testing/src` | Sonnet | Fable | Done | 69 | 38 | 99.46 / 97.65 | — |
| M-17 query-services | `application/src/queries` | Opus | Fable | Done | 153 | 7 | 99.36 / 95.66 | — |
| M-18 command-pipeline | `application/src/commands` | Opus | Fable | Done | 120 | 9 | 99.82 / 98.86 | 80.01 % |
| M-19 api | `api/src` | Opus | Fable | Done | 172 | 14 | 99.78 / 95.21 | — |
| M-20 local-services | `application/src/local` | Opus | Opus | Done (approved; commit at round close) | 289 | 85 | 99.44 / 93.85 | — |
| M-21 signing-service | `application/src/signing` | Sonnet | Fable | Done | 146 | 8 | 99.73 / 98.07 | — |
| M-22 adapter-gpg | `adapter-gpg/src` | Sonnet | Fable | Done | 112 | 16 | 99.60 / 95.96 | — |
| M-23 host-node | `host-node/src` | Sonnet | Fable | Done | 173 | 69 | 93.76 / 94.23 | — |
| M-24 api-local | `api-local/src` | Sonnet | Fable | Done | 300 | 40 | 99.35 / 97.64 | — |
| Scaffold (lead) | `tooling/` | — | — | Done | 5 | 0 | 100.00 / 94.64 | — |

Totals: 300 test files and 6,110 passing tests, with 4 skipped (all platform-gated: Windows-only and macOS-only cases). Coverage is 99.32 % statements and lines, 96.72 % branches and 99.69 % functions.

Per package (lines / branches): adapter-gpg 99.60 / 95.96; adapter-node 96.82 / 95.96; api 99.78 / 95.21; api-local 99.35 / 97.64; application 99.51 / 96.39; application-testing 99.46 / 97.65; domain 99.97 / 96.73; git-cli-engine 99.82 / 98.02; git-cli-exec 99.34 / 96.43; git-cli-parsers 100 / 97.06; git-fixtures 99.72 / 95.49; host-node 93.76 / 94.23; kernel 100 / 99.37; ports 100 / 100; testing 99.45 / 97.37; tooling 100 / 94.64. Every configured threshold is met.

## 3. Pipeline results (final audit run, 2026-10-21)

The run started from `npm run clean`, so nothing relied on an earlier build. Node 22, Linux, git 2.43.0, with the isolated git environment from `@gitaverse/git-fixtures`.

| Command | Result |
|---|---|
| `npm run build` | exit 0 |
| `npm run typecheck` | exit 0 |
| `npm run lint` (eslint + boundaries) | exit 0 |
| `npm run format:check` | clean |
| `npm run depcruise` | no violations (782 modules, 3,711 dependencies) |
| `npm run check:traceability` | 137 features targeted at ≤ 0.6, 0 without an owner row |
| `npm test` | 244 files, 4,978 passed |
| `npm run test:int` | 56 files, 1,132 passed, 4 skipped |
| `npm run coverage` (everything) | 300 files, 6,110 passed, 4 skipped; all thresholds met |

The counts include the 3 tests added in this audit. Before the audit's fixes the same commands gave 4,976 and 1,131 passed.

## 4. Mutation testing

Stryker 8 with the vitest runner. The plan's break threshold is 75 % (80 % for parsers).

| Scope | Score | Run | Note |
|---|---|---|---|
| kernel (whole package) | **91.46 %** | Integration run, 2 min 15 s | |
| git-cli-exec `command/` + `errors/` | **95.07 %** | M-11 review | builder, git-command and subcommands alone: 92.81 % |
| domain/patch (M-08) | **90.91 %** | M-08 review | |
| git-cli-parsers (M-05) | **84.78 %** | M-05 review | plan target ≥ 80 % |
| domain/graph (M-06) | **82.05 %** | M-06 review | lane-layout alone: 81.21 %; nearest-branch was at 68.82 % before the review's added tests |
| application/commands (M-18) | **80.01 %** | M-18 review | plan target ≥ 75 % |
| domain patch + graph (combined) | partial: about 85 % killed at 33 % done | Integration run | stopped for time (2,921 mutants, estimated 30 min) |

Not run in Round 1: the read and write engines, session, queries, local services, api and api-local. Most of these depend heavily on integration tests, so a run is slow. They belong in the CI `mutation.yml` job, sharded by package.

## 5. Deviations from the design

Each of these is documented at its source and none changes a frozen port.

1. **Tooling:**
   - Vitest uses `test.projects` in `vitest.config.ts`; `vitest.workspace.ts` is deprecated in Vitest 3.2.
   - The 4-worker cap for integration tests is the `--maxWorkers=4` script flag.
   - `.nvmrc` is 22, while CI tests Node 18.20 and 22.
   - `packages/tooling/package-graph.json` is the single source of allowed package edges, read by ESLint, dependency-cruiser and Vitest.
   - The scaffold uses a local ESLint workspace resolver instead of `eslint-import-resolver-typescript`.
2. **Not created at scaffold time:** `matrix.yml` (OS × git versions), `bench.yml`, `CODEOWNERS`, and the comparison of benchmarks against a baseline.
3. **Contract suites:** the read and write contract suites live in `git-cli-engine/src/{read,write}/contracts`, not in `ports/src/contracts`. `@gitaverse/ports/contracts` remains an empty, test-only subpath.
4. **M-20 interface:**
   - `localHandlers` is a function of `{ fs, published }`, not a constant: `ignore.add` needs the file system and amend/reset need the published-commit check.
   - Parameter and result types are the `LocalCommandParams` / `LocalCommandResults` maps, not declaration merging into the pipeline's maps.
   - `branch.checkout` takes a worktree backup for every policy (not only `force`), so redo can re-run it.
   - `worktree.prune` and `submodule.update` are not undoable.
   - Details are in `packages/application/src/local/index.ts`.
5. **Test-only git engines:** `application` may not import `git-cli-engine`. Its integration tests therefore run on hand-written test-only CLI engines:
   - `application/src/commands/__fixtures__/cli-engine.ts`, about 450 lines;
   - `application/src/local/__fixtures__/cli-engine.ts`, about 1,300 lines;
   - a copy of the second one in `api-local/src/__fixtures__/`.

   Only `host-node`'s integration and e2e suites drive local commands through the real M-14 engine.

`architecture.md` §4 and §9.5 were updated for items 3 and 5 and for the watcher caveat. The other items are tooling detail and stay in the scaffold notes and code comments.

## 6. Fixes made during this audit

| File | Fix | Test |
|---|---|---|
| `application/src/commands/executor.ts` | When a handler's execute step fails, the touched areas are now refreshed before the error is returned. A failed git write can change the repository part-way (a checkout or stash apply stopped by a conflict, a hook that edited files, a bulk operation), and read models used to stay stale until the watcher caught up. | `executor.test.ts`, the execute-error case, now asserts the refresh |
| `application/src/local/handlers/tag.ts` | `tag.delete` with several tags now rolls back the tags it already deleted when a later delete fails. It also reads all tags in one `for-each-ref` call instead of one call per name, in both preconditions and execute. `tag.rename` now removes the new tag again when deleting the old one fails, so no duplicate is left behind. This closes the M-20 review's open item. | 2 new cases in `mapping.test.ts`; `faults.test.ts` exempts both rollbacks |
| `application/src/local/handlers/ignore.ts` | `ignore.add` with `file: 'nested'` now refuses (`InvalidArgument`) a target directory whose closest existing ancestor resolves outside the worktree, for example through a symlink. Before, it could create and write a `.gitignore` outside the repository. | new case in `admin.int.test.ts` (POSIX) |

These come on top of the integration step's four test-level fixes: the api-local engine copy was synced, a flaky property test in `builder.prop.test.ts` was corrected, the parcel watcher test got a retry, and a reset/tag-checkout e2e scenario was added.

**Spot checks with nothing to fix:**

- **git-cli-exec:**
  - argv hardening: `--end-of-options`, `--literal-pathspecs`, refusal of options that run programs, a `-c` key allowlist, and refusal of secrets in argv and env;
  - env allowlist, and no shell;
  - the cancellation classes (`kill`/`cooperative`/`queued-only`), timeouts, the stdout cap and the grace period for pipes;
  - stderr redaction, which is central in `AppError.create`, and DTO redaction is applied again at the API boundary.
- **git-cli-read-engine search:** `--author` and `--grep` combine with AND in git, as the port specifies; internal refs are excluded from `--all`.
- **graph-engine:** typed-array lanes and edges, time-sliced and cancellable layout, and invariants guarded by property tests.
- **command-pipeline:** lock, then preconditions, snapshot, execute, a durable journal entry before the refresh, and events inside the lock. Defects become `Internal`. Undo uses compare-and-swap and refuses when the post-operation state does not match.
- **Boundaries:**
  - depcruise and ESLint boundaries are clean;
  - no Electron or UI dependencies, and the runtime npm dependencies are exactly those in the plan;
  - no `console.*` in production code;
  - `process.env` is read only in `adapter-node`, `git-fixtures`, benchmarks and the CLI.

## 7. Known issues and tech debt

1. **Missed watcher events (product defect, M-10).** On Linux, `@parcel/watcher` 2.6.0 misses about 5 % of nested directories created right after a watch starts, and never watches them afterwards. This was reproduced without our adapter. Edits in those directories raise no event until something else triggers a refresh. The integration test retries the parcel case; the `fs` backend is not affected. Fix it in `node-file-watcher.ts`: when a directory is created, add shallow `fs.watch` watchers for the new subtree, or rescan it, within the `maxWatchedDirs` budget.
2. **No OS × git matrix evidence.** The Wave 2–4 gates ("green on the OS matrix", "contracts green on 2.39 / 2.43 / latest × 3 OSes") were verified only on Linux with git 2.43. Windows- and macOS-specific code paths are unit-tested with platform seams, and 4 tests are platform-gated. No golden corpus exists for git 2.39 or for the latest git.
3. **Benchmarks not gated.** There are 7 benchmark files (graph parse, graph source, graph store and layout, word diff, query graph open, watcher, spawner). The plan's targets (first 2,000 rows in under 300 ms on 100k commits, 1M rows in 150 MB or less, event-loop p99 under 50 ms) were not checked in this audit, and `bench.yml` does not exist.
4. **Three test-only git engines** (§5, item 5). They drift: the integration step had to fix an api-local copy that was out of sync. Consolidate the local one and its api-local copy into `@gitaverse/application-testing`. Also run the M-20 integration matrix once against the real engine through `host-node`.
5. **Inherited env allowlist is narrow.** git children do not inherit `GNUPGHOME`, so a user with a non-default GnuPG home cannot sign commits through git (`commit.gpgsign`). They also do not inherit `GIT_SSH_COMMAND`, `GIT_SSH`, `DISPLAY` or `WAYLAND_DISPLAY`. This contradicts the 0.3 plan's "never overrides `GIT_SSH_COMMAND`". It needs an ADR-0002 amendment before Wave 8.
6. **Search regex dialect.** Search patterns are validated with JavaScript `RegExp` but run as POSIX ERE in git. A JS-only construct such as `(?=…)` therefore fails as `GitFailed` instead of `InvalidArgument`, and `\d` silently means something different. Either restrict the pattern syntax or classify the error (M-13).
7. **Undo journal size.** `applyPatch` parameters, up to 64 MB, are stored in full in the journal entry. Lower the cap or store the patch as a blob (from the M-20 review).
8. **Mutation coverage gaps** (§4): there are no scores for the engines, session, queries, local services or API, and the combined domain run did not finish.
9. **host-node coverage** is the lowest at 93.76 % lines, mostly CLI and shutdown paths that only the e2e tests exercise.
10. **Vulnerabilities in dev dependencies:** `npm install` reported 18 known vulnerabilities in transitive dev-tool dependencies when the scaffold was installed. Runtime dependencies are not affected; this needs triage.

## 8. Recommendations for Round 2 (Waves 8+)

1. **Before Wave 8:**
   - Fix the watcher defect (§7, item 1).
   - Add `matrix.yml`: ubuntu, windows and macos runners × git 2.39 / 2.43 / latest, running `test:int` plus the engine contract suites; record golden corpora for 2.39 and latest.
   - Add `bench.yml` with stored baselines.
   - Remove the parcel retry once the fix lands.
2. **Port extension step for 0.3** (`RemotePort`, `CredentialStorePort`, askpass): amend ADR-0002 together with the env allowlist decision (§7, item 5). Also define how the network kill class cleans up `index.lock`.
3. **Shared test engine:** move the test-only CLI engine into `application-testing` before M-27, M-31 and M-33 copy it again. Or allow `application`'s integration tests to use `git-cli-engine` through a test-only edge in `package-graph.json`.
4. **Mutation in CI:** add `mutation.yml` jobs sharded per package, with incremental mode on pull requests. Raise git-cli-engine and application/local to the 75 % break threshold.
5. **Rollback helper:** make rollback of partial bulk operations a reusable pipeline helper, a compensating-step list in `CommandContext`, instead of code in each handler. Round 2 adds more multi-step commands (fetch with prune, push with several refspecs, rebase plans).
6. **Workflow:** from Round 2 on, all workflow agents are Opus or Sonnet (Opus for H modules and reviews of H modules, Sonnet for M/L modules and test audits). The lead keeps the integration, gate and audit steps.
7. **Keep what worked:**
   - module directories that don't overlap;
   - fault injection at every port call (it found the rollback gaps);
   - model-based undo properties against `observableState`;
   - the isolated git environment for every real-git test.
