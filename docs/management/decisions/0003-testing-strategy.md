# ADR-0003: Testing strategy

- **Status:** Accepted (2026-10-20)
- **Date:** 2026-10-20

## Context

The headless core ([ADR-0002](0002-core-architecture.md)) wraps the real git binary, parses its output, and coordinates locks, caches, watchers and child processes. The product owner asked for very strong unit and integration tests. The risks that tests must cover are specific:

- parsers must survive every chunk boundary, every git version we support, unicode and C-quoted paths, CRLF content and binary files;
- the fakes used by unit tests must agree with real git, or the tests will encode fiction;
- races between watcher events, reads and writes must be tested deterministically, not by timing;
- undo must be checked against the observable state of the repository, not against the mock;
- cross-platform behaviour (Windows spawn and kill, pack-file handles, CRLF, long paths; macOS FSEvents) differs from the Linux dev box;
- tests must be stable: a flaky suite is ignored and then deleted.

Tooling constraints: Vitest 3.x (Node 18 floor), fast-check, real git 2.43 locally, containers and OS runners in CI.

## Options considered

| Option | Pros | Cons |
|---|---|---|
| Mock-heavy unit tests with a full in-memory model of git (`FakeGitEngine` passing every contract) | Fast; no git needed locally | The fake reimplements git (status, stash, reset `--keep`, worktrees) and drifts; contracts written against it encode the fake's semantics, not git's; the fake itself is the most expensive module in the plan |
| Integration-only against real git | Always true to git | Slow for the many combinatorial cases in the pipeline and caches; cannot test races deterministically; hard to test error paths (hooks, locks, kills) on every OS |
| **Layered: real-git-first contract suites + narrow fakes + property, golden, integration, end-to-end and benchmark layers** | Each layer covers what it is good at; the contract suites keep fakes honest; property tests cover chunking and interleavings; benches do not gate unit runs | More test infrastructure (fixture DSL, golden tooling, arbitraries) to build in Wave 0–2 |

## Decision

### Layers

| Code | Layer | Tooling | Runs where | Gate |
|---|---|---|---|---|
| **U** | Unit: pure functions and classes with fakes from `@git-averse/testing` | Vitest | every push, all OSes × Node 18/22 | required |
| **T** | Type-level: public API shape, minimal service dependencies, every API method has a schema and a handler | Vitest `expectTypeOf`, `tsc -b` | every push | required |
| **P** | Property-based: parser chunk invariance, builder safety, round-trips, lane invariants, patch algebra, lock/cache/refresh interleavings (`fc.scheduler`) | fast-check | every push (seeded; failures print the seed) | required |
| **G** | Golden: recorded git output per git version → expected parsed records; stderr corpus → `ErrorCode` | `recordGolden`/`verifyGolden` | every push; re-recorded in the git-version matrix | required |
| **C** | Contract: one suite per port, executed against the real CLI adapter, the fakes (`InMemoryReadModel`) and the composite engine | `defineContract(port, factories)` | every push (Linux), matrix nightly | required |
| **I** | Integration: real git on temporary repositories from `@git-averse/git-fixtures`; watcher, spawner and kill semantics; chaos tests with an external git process | Vitest `--pool=forks` | every push (Linux), full OS × git matrix on PR to `main` and nightly | required |
| **E** | End-to-end: `ApiClient` through each transport against a real repository (open → graph → rows → change file → `repo.changed` → status; commands and undo) | Vitest | every push (Linux), matrix nightly | required |
| **B** | Benchmarks: graph open/layout, status, spawn cost, event-loop lag, memory budgets on generated 100k and 1M-commit repos | `vitest bench`, dedicated job with baseline and tolerance band | nightly and on demand | reported, never a unit gate |
| **M** | Mutation: Stryker with the Vitest runner, scoped to `git-cli-parsers`, `domain/patch`, `domain/graph`, `kernel`, `application/commands` | Stryker 8 | weekly and on demand | thresholds per package |

### Principles

1. **Real git first.** Each port's contract suite is written together with its CLI implementation and run against `RepoFixture` repositories before any fake is pointed at it. Fakes are narrow: `InMemoryReadModel` serves the read ports from plain data; write ports get scripted, recording stubs (`expectCall(...).returns(...)`) for pipeline, ordering and error-path unit tests. Write semantics are proven only on real git.
2. **Deterministic fixtures.** `makeIsolatedGitEnv()` pins `HOME`, `XDG_CONFIG_HOME`, `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_NOSYSTEM=1`, `init.defaultBranch=main`, `core.autocrlf=false` (explicit CRLF cases opt in), `commit.gpgsign=false`, `core.fsmonitor=false`, `maintenance.auto=false`, `gc.auto=0`, `protocol.file.allow=always`, fixed author/committer identity and a monotonically increasing `GIT_AUTHOR_DATE`/`GIT_COMMITTER_DATE`, so object IDs are identical across runs and operating systems. A test asserts that the developer's `~/.gitconfig` is ignored.
3. **No timing assertions in gating tests.** Latency is measured in benchmarks. Gating tests use `eventually(predicate, { timeoutMs })` and assert ordering and classification. Races are tested with `FakeClock`, `ControllableProcessSpawner` and `fc.scheduler()` interleavings, plus model-based properties ("after quiescence, cache contents equal a fresh read"; "undo sequences restore the observable state").
4. **Observable state, not mocks, for undo.** `observableState(repo)` = (HEAD, refs, `ls-files -s`, hashes of tracked worktree files). Model-based tests compare it before and after random command/undo/redo sequences.
5. **Chunk invariance for every streaming parser.** `chunkedVariants(bytes)` feeds every golden input in random chunk sizes (including 1-byte and splits inside multi-byte UTF-8 sequences) and asserts identical output.
6. **Error paths are first-class.** Each command's integration tests include: hook declines, `index.lock` present, dirty-tree checkout refusal, cancellation while queued, kill during network commands (0.3), stale lease (0.3). The stderr golden corpus asserts no false positives.
7. **Isolation.** Every test gets its own temporary directory, removed with `EBUSY` retry on Windows. Integration suites run with `--pool=forks` and a bounded `maxWorkers`. No test touches the developer's real git configuration, SSH or credentials.
8. **Flakiness budget.** A test that fails and passes on retry is quarantined (tagged, excluded from the gate, tracked with an issue) within one working day; the test auditor reports the retry rate per wave alongside coverage and mutation score.

### Thresholds

| Package group | Lines | Branches | Mutation score |
|---|---|---|---|
| `kernel`, `domain`, `ports`, `git-cli-parsers` | 95% | 90% | parsers ≥ 80%, patch ≥ 80%, graph ≥ 75%, kernel ≥ 80% |
| `application` | 90% | 85% | commands ≥ 75% |
| `git-cli-exec`, `git-cli-engine`, `adapter-*` | 85% | 75% | not run |
| `api`, `api-*`, `host-node` | 85% | 75% | not run |

Coverage is measured with `@vitest/coverage-v8` per package, merged in CI; thresholds are in each package's `vitest.config.ts` and fail the run.

### CI matrix

| Job | OS | Node | git | Layers |
|---|---|---|---|---|
| `check` | ubuntu | 18, 22 | 2.43 | lint, boundaries, `tsc -b`, U, T, P, G, C, I, E |
| `matrix` (PR to `main`, nightly) | ubuntu (git 2.39 and latest in containers), windows (Git for Windows latest), macos (Homebrew git) | 22 (plus 18 on ubuntu) | per column | C, I, E, golden re-record diff |
| `bench` (nightly, manual) | ubuntu, windows | 22 | 2.43 | B, with cached generated repositories as artefacts |
| `mutation` (weekly, manual) | ubuntu | 22 | 2.43 | M |

### Ownership

- Wave 0 delivers the harness, not the suites: `defineContract`, `RepoFixture`, `makeIsolatedGitEnv`, arbitraries, golden helpers, `FakeClock`, `ControllableProcessSpawner`, `eventually`.
- Each module ships its own U/P/G tests and the contract or integration tests named in the [implementation plan](../implementation-plan.md); the lead reviews every high-complexity module's tests before merge.
- A dedicated "test auditor" agent reviews coverage, mutation and retry reports per wave and files gaps as issues.

## Consequences

**Positive**
- Fakes cannot drift silently: every fake passes the same contract suite as the real adapter.
- Parser and classifier regressions across git versions are caught by golden re-recording in the matrix.
- Races are reproducible from a seed rather than from a slow machine.
- Benchmarks and mutation testing give scalability and test-quality signals without slowing the main loop.

**Negative / costs**
- Integration tests need git on every runner and are slower than pure unit tests; the Linux push job keeps them bounded and the full matrix runs on PR to `main` and nightly.
- Golden corpora must be re-recorded when a git version is added to the matrix; the tooling makes that a reviewable diff.
- Property and model-based tests take longer to write than example tests; they are reserved for the places listed above.

**Follow-up**
- `docs/documentation/testing.md` is the how-to for contributors.
- The test auditor's report template lives in the sprint files from Wave 1 on.
- When the development floor moves to Node 22, upgrade Vitest to 4 and re-validate the matrix.
