# Testing guide

How to write and run the tests of Gitaverse (Rust, `crates/`). The strategy is decided in [ADR-0003](../management/decisions/0003-testing-strategy.md), carried over to Rust by [ADR-0004](../management/decisions/0004-rust-and-gpui.md); the binding rules are [rust-coding-standards.md §10](rust-coding-standards.md#10-testing) (and §15.6 for the UI). This page is the how-to. Last updated: 2026-10-28, when the hosted CI was removed and its coverage and mutation gates became `cargo xtask` tasks. The TypeScript test suites were retired on 2026-10-27 with the TypeScript implementation (their cases live on as the Rust tests listed in each crate's `PARITY.md`).

## 1. Running

| Command | What it runs |
|---|---|
| `cargo test --workspace --all-features` (`cargo test-all`) | Every test: unit, property, golden, contract, integration and end-to-end, the real-git, process, socket, pty, gpg and ssh-keygen tests included. Needs `git` ≥ 2.39 on `PATH`. No test is `#[ignore]`d |
| `cargo xtask check` | The whole gate: fmt, clippy, crate graph, traceability, Markdown links, then the line above |
| `cargo test -p gitaverse-git-parsers` | One crate |
| `cargo test -p gitaverse-git-read --test refs_contract_int` | One integration test file (`tests/refs_contract_int.rs`) |
| `cargo test -p gitaverse-git-parsers status_v2` | Tests whose name contains `status_v2` |
| `cargo xtask golden-record --git /usr/bin/git` | Re-records golden corpora with a specific git binary (writes a `git-<version>/` folder; review and commit the diff) |
| `cargo xtask bench [-p <crate>] [--baseline <file>]` | Benchmarks (`[[bench]]` targets); generated repositories are cached under `.cache/repos/` |
| `cargo xtask mutants [-p <crate>]` | Mutation testing (`cargo mutants`) of the crates in the mutation scope, each with its own tests, against its minimum score |
| `cargo xtask coverage` | Line coverage (`cargo llvm-cov`), measured once over the workspace and checked per crate against its minimum |
| `cargo xtask check-a11y [--release]` | The desktop app's accessibility trees (start screen, demo, palette, dialogs, toast) in an isolated AT-SPI session under `xvfb-run`, against the rules of [accessibility.md](accessibility.md) (Linux) |
| `GITAVERSE_TEST_GIT=<git> cargo test --workspace --no-fail-fast` | The whole suite on another git: the git matrix (2.39.5 and the newest release, built from source; [ci-cd.md](../infrastructure/ci-cd.md#the-git-matrix-by-hand)) |
| `xvfb-run -a cargo run -p gitaverse-desktop -- --smoke-test` | The desktop window opens on a virtual display and draws its first frame |

Environment variables: `GITAVERSE_TEST_GIT` (the git binary of the fixtures and the engine under test; an explicit path also goes first on the isolated environment's `PATH`, so code that locates `git` on `PATH` finds the same one), `GITAVERSE_TEST_KEEP_TMP=1` (keep temporary repositories), `GITAVERSE_TEST_LARGE=1` (enable the 100k- and 1M-commit repository tests), `PROPTEST_CASES` (raise the property case count, for nightly-strength runs), `GOLDEN_RECORD=1` (the self-recording golden tests rewrite their expectations).

## 2. Layers and where they live

| Layer | Where | Support crate | Typical subject |
|---|---|---|---|
| Unit (U) | `#[cfg(test)] mod tests` next to the code (`src/<module>/tests.rs` or `src/<module>_tests.rs`) | `gitaverse-testing` fakes | one type or function |
| Compile checks (T) | `compile_checks.rs`, doc tests | the compiler | public API shapes, object safety, `Send` futures |
| Property (P) | `props.rs` or `proptest!` blocks in the tests | `proptest`, `gitaverse_testing::arb` | parsers, builders, layout, patch algebra, locks and caches |
| Golden (G) | `tests/golden.rs`-style loaders over `tests/golden/<area>/git-<version>/` | `gitaverse_test_support::golden` | parser outputs, stderr classification, mapper outputs |
| Contract (C) | a suite module (`tests/contracts/<port>.rs` or `gitaverse_testing::contracts`) and one binding per implementation (`tests/<port>_contract_int.rs`) | `gitaverse_testing::contract` | every port implementation |
| Integration (I) | `tests/*.rs` (by convention `*_int.rs`) | `gitaverse-git-fixtures` | real git, watchers, processes, sockets, a pty |
| End-to-end (E) | `tests/e2e_*.rs` in `gitaverse-api` and `gitaverse-host` | `ApiClient` plus `gitaverse-git-fixtures` | API flows through each transport |
| View (UI) | GPUI `TestAppContext` tests in the UI crates | `gpui` test support | one view or the whole window (rust-coding-standards.md §15.6) |
| Benchmark (B) | `benches/*.rs` with `harness = false` | `gitaverse_test_support::bench`, `LargeRepoGenerator` | timings and memory |

Tests use only the public API of other crates and the test crates. A test crate is always a `[dev-dependencies]` entry, never a normal dependency of production code (`cargo xtask check-crate-graph` enforces it). Integration tests of the application crates that use `gitaverse-application-testing` are files under `tests/`, never `#[cfg(test)]` modules (see that crate's documentation for why).

Test names are the snake-case descriptions of the TypeScript cases they port, so a crate's `PARITY.md` maps every TypeScript test file to its Rust tests.

## 3. Fixture DSL for temporary git repositories

`gitaverse-git-fixtures` builds real repositories with real git, deterministically, inside an `IsolatedGitEnv` (temporary `HOME`, pinned global config, `GIT_CONFIG_NOSYSTEM=1`, no inherited `GIT_*` variables, fixed identity, counter-based dates).

```rust
use gitaverse_git_fixtures::{BranchOptions, CommitOptions, IsolatedGitEnv, RepoFixture};

let env = IsolatedGitEnv::new();
let repo = RepoFixture::in_env(&env)
    .commit("a", CommitOptions::with_files([("README.md", "hello\n")]))
    .branch("feature", BranchOptions::default())
    .build()?;
assert_eq!(repo.state()?.refs["refs/heads/feature"], repo.oid("a"));
```

`Repo` gives the worktree path, the git directory, `oid(label)` for a labelled commit, `git(args)` to run git in the fixture environment, `state()` (the `observable_state`: HEAD, refs, index and tracked file hashes) and file helpers. The builder has the TypeScript steps in snake case: commits, branches, checkout, merge, tags, stashes, worktrees, submodules, bare remotes on disk, config, hooks (Windows-safe scripts), a held `index.lock`, conflicts, detached HEAD, orphan branches, bulk and binary files, CRLF content and large files. Every commit gets the next counter date, so object ids are stable across runs and operating systems; golden files and end-to-end assertions may hard-code them, but prefer `repo.oid("label")`.

`LargeRepoGenerator` builds repositories with `git fast-import` and caches them by parameter hash under `.cache/repos/`; benchmarks and the `GITAVERSE_TEST_LARGE` tests use it. `with_external_git` runs git from a separate process while the code under test reads (chaos tests). `skip_unless_git` and its friends gate a case on the installed git version or the OS.

## 4. Contract tests

A contract suite is the executable specification of a port. It is written once and bound to every implementation. Cases are async functions that take a maker and a scenario name:

```rust
// crates/gitaverse-git-read/tests/contracts/refs.rs (the suite)
pub(crate) async fn well_formed_refs_at_most_one_head_no_internal_refs(make: &Make, scenario: S) {
    let s = make.make(scenario).await;
    let refs = ok(list(&s, &[]).await);
    assert!(refs.iter().all(|r| !r.name.as_str().starts_with("refs/gitaverse/")));
    // ...
}
```

A binding file names the implementation and lists the cases (one test each) and the sweeps (one test per scenario); the macro checks that the list matches the suite:

```rust
// crates/gitaverse-git-read/tests/refs_contract_int.rs (the binding to the real engine)
bind_read_contract!(
    crate::refs, |e: &gitaverse_ports::ReadEngine| std::sync::Arc::clone(&e.refs);
    cases: basic_branches_with_head_marker_filtered_by_pattern, /* ... */ an_aborted_signal_is_cancelled;
    sweeps: well_formed_refs_at_most_one_head_no_internal_refs
);
```

Scenario recipes (`basic`, `tracked-branch`, `detached`, `bare`, `shallow`, `worktrees`, `submodules`, `sha256`, `unicode-paths`, `crlf`, `conflict`, …; `gitaverse_git_fixtures::scenario_names()`) are defined once and reused by every contract. The real-git binding is written first; a fake's binding must pass without changing the suite. The composite engine binds the same suites. Suites shared by several crates (`read_engine_smoke`, `credential_store`, `hosting_provider`) live in `gitaverse_testing::contracts`; the engine suites stay in the engine crates' `tests/`.

## 5. Golden files

```
crates/gitaverse-git-parsers/tests/golden/status/
  git-2.43.0/
    basic.input            # raw bytes exactly as git wrote them
    basic.expected.json    # parsed records
    unicode-paths.input
    ...
```

- Each corpus has one loader in the crate's tests, starting at `gitaverse_test_support::golden::golden_dir(env!("CARGO_MANIFEST_DIR"), area)`. Plain corpora use `golden_cases(&dir, DEFAULT_GIT_VERSION)` and `case.assert_matches(&records)`, which compares serde JSON and prints a readable diff. Recorded API payloads that are inputs rather than goldens live in `tests/fixtures/`.
- Inputs are produced from fixture scenarios so they can be re-recorded with any git version (`cargo xtask golden-record --git <binary>`). A new git version adds a folder; differences between versions are reviewed in the pull request.
- Every golden input is also fed through the chunk variants (`chunks::standard_variants`, and a `proptest` over `chunks::arb_cuts`) in the parser's property tests.
- The stderr corpus of `gitaverse-git-exec` (`tests/golden/errors/`) asserts the `ErrorCode` of each case and that unrelated stderr maps to `GitFailed`.
- Golden inputs are raw bytes (CRLF, NUL, invalid UTF-8); `.gitattributes` and `.editorconfig` keep `crates/*/tests/golden/**` untouched. Change a corpus only by re-recording it.

## 6. Property tests

Strategies from `gitaverse_testing::arb`: `arb_oid`, `arb_ref_fragment`, `arb_ref_name`, `arb_branch_name`, `arb_repo_relative_path` and `arb_repo_relative_path_bytes` (LF, TAB, quotes, spaces, non-ASCII and invalid UTF-8 bytes), `arb_porcelain_v2_entry`, `arb_status_v2_output`, `arb_for_each_ref_output`, `arb_commit_dag`, `arb_unified_diff`, `arb_hunk_selection`, `arb_chunking`, `arb_command_sequence` (model-based undo), `arb_watcher_events`, `arb_generations`.

Mandatory properties:

| Area | Property |
|---|---|
| Every streaming parser | `parse(chunked(bytes)) == parse([bytes])` for any chunking |
| Status, for-each-ref, log formats | `parse(render(records)) == records` |
| `GitCommandBuilder` | no revision starts with `-` without `--end-of-options`; pathspecs always follow `--`; env contains only allowlisted keys; a `Secret` never appears in argv |
| `unquote_c_path` | `unquote(cquote(path)) == path` for all byte strings |
| `LaneLayout` | incremental == batch; a commit's lane is stable while its ancestors are unchanged; no two live lanes share a column at the same row; parent edges never cross a row they do not pass; pinned branch stays leftmost |
| Patch algebra | `git apply --check` accepts every generated patch (integration oracle); `reverse(reverse(p)) == p`; selecting all lines equals the original hunk; line counts match the body |
| `RepoLock` + session caches + refresh | after quiescence, cache contents equal a fresh read; a writer never waits for a snapshot read; a preempted worktree read is re-run |
| Undo journal | random sequences of commands, undo and redo restore the observable state per the guarantees table; CAS refusal when an external change intervenes |
| Transports | envelope encode and decode round-trip, errors included |

`proptest` runs 256 cases by default; `PROPTEST_CASES` raises it. A failure is shrunk and saved in a regressions file (`proptest-regressions/<module>.txt`, or `<test>.proptest-regressions` next to an integration test), which is committed so the case is replayed on every run.

## 7. Unit tests with fakes

`gitaverse-testing` provides:

- `FakeProcessSpawner`: scripted output per argv pattern; records every spawn (argv, env, stdin); chunked stdout and delayed exit.
- `ControllableProcessSpawner`: each spawned process is a handle the test drives (stdout, stderr, exit, expected kill), for races and cancellation.
- `FakeClock`: a manual `ClockPort` whose timers fire when the test advances it.
- `InMemoryFileSystem`, `FakeFileWatcher`, `FakeEnv`, `InMemoryDocumentStore`, `FakeHttpClient`, `RecordingLogger`, `FakeMetrics`.
- `read_model::InMemoryReadModel`: every read port from data, built with `ScenarioBuilder` (object ids as git computes them) or from a fixture snapshot.
- `scripted_port!`: recording stubs for write ports.
- `eventually` and `interleave` (a proptest-chosen scheduler) for asynchronous assertions and interleavings.

Every fake is `Send + Sync`, takes `&CallOptions` like the port it implements, answers `Cancelled` for a cancelled token, and injects failures with `fail_next`.

`gitaverse-application-testing` adds `create_test_session` (a session over a read model or a real engine), the `scenario()` DSL used by command-pipeline and service tests (run a command, read the recorded events, undo, compare the observable state), journal fixtures and the shared real engine of §8.1.

## 8. Integration and end-to-end tests

- Use `RepoFixture`; never the developer's repositories.
- Assert classification and ordering; wait with `eventually`. No sleeps, no latency assertions.
- Cross-platform cases that must exist for crates touching processes or paths: Windows path with drive letter and backslashes, path with spaces and non-ASCII, CRLF content, `EBUSY` on delete, process kill with a child tree, `index.lock` held by another process.
- Chaos: `with_external_git` runs commits, checkouts and `gc --prune=now` from a separate process while our session reads; the test asserts no stale cache and no crash.
- End-to-end flows live in `gitaverse-api` and `gitaverse-host` (`tests/e2e_*.rs`) and run over each transport: open, `graph.open`, `graph.rows`, write a file, `repo.changed`, `status.get`; `commands.run` (commit), journal, undo, state restored.
- They always run. A case whose tool may be missing (gpg, ssh-keygen, ssh-agent, a pty) returns early with a `skipped: <reason>` line on stderr, only where the TypeScript suite skipped too; a case that needs a newer git checks the version and asserts the engine's `Unsupported` answer on older git. Git itself is required.
- No test uses real network services, credentials, keychains or the developer's GPG or SSH configuration. Network tests use local bare repositories, `git daemon` or `git http-backend` on 127.0.0.1, and the hosting adapters run against recorded fixtures and a loopback server.

### 8.1 Shared real engine

There is one git engine for integration tests above the adapters: the production one. `gitaverse-application-testing` composes it, so the application and API crates, which may not depend on the engine, still test against real git through it. Hand-written test-only git engines are not allowed; extend the shared stack instead.

- `real_git_engine_factory(repo)` builds the git locator, executor (with the process scheduler and stderr classifier), the read and write engines and the composite engine over `gitaverse-adapter-os`'s spawner, file system and clock, the way `gitaverse-host`'s `create_core` does. The installation's environment is always the fixture's, so git never sees the developer's configuration, credential helpers, keychain, agents or GnuPG home.
- `open_local_stack(builder)` (feature `local`) wires a session on that engine with the full command pipeline and the local services, plus run, undo and redo, `state()` (observable state without `refs/gitaverse/*`), opening a linked worktree, and dispose. `real_remote_engine`, `real_rewrite_engine` and `real_blame` do the same for the remote, rewrite and blame engines.

The crate graph allows the test crate `gitaverse-application-testing` to depend on `gitaverse-git-exec`, `gitaverse-git-engine` and `gitaverse-adapter-os`. Production crates never depend on a test crate, so the edge is test-only by construction, and there is no cycle in production code.

What stays on fakes: unit tests keep `create_test_session` over `InMemoryReadModel`, the fake engine and scripted ports.

## 9. Benchmarks

Benchmarks are `[[bench]]` targets with `harness = false` in the crate they measure, built on `gitaverse_test_support::bench`; each prints one `gitaverse-bench {json}` line with its median and target. `cargo xtask bench` runs them, fails on a missed target and compares with a saved baseline (`--save`, `--baseline`, `--tolerance`). Targets tracked: graph open first 2000 rows (< 300 ms with a commit-graph, < 1.5 s without), full 100k layout (< 1.5 s, < 40 MB), 1M rows resident (≤ 150 MB), status on 100k files, spawn cost per OS, p95 diff latency while auto-fetches run. Time budgets are never asserted in `cargo test`. The UI budgets (start-up, memory, frame time) are measured with the GPUI spike example (ADR-0006); the memory of the app itself is measured with `cargo xtask measure-memory` (9.1).

### 9.1 Memory scenarios

`cargo xtask measure-memory` measures the release app's total PSS (the app plus its git children, from `/proc/<pid>/smaps_rollup`) under `xvfb-run` at 1440×900 with a fresh `HOME`, the median of 3 runs per scenario (ADR-0006 decision 6). The repositories are generated once with `git fast-import` from seeded generators and cached under `target/memory`. Only the `100k` scenario has a budget (`--budget-mb 250`); the other scenarios report their metrics against their targets without failing. `--scenario all` runs every scenario and `--report` prints the metric table and the app's mappings by category (binary, GL/Mesa, Vulkan ICDs, fonts, `[heap]`, arenas and other anonymous memory).

| Scenario | What it opens and does | Reported | Target |
|---|---|---|---|
| `empty` | The start screen | PSS, mappings by category | none (the fixed floor) |
| `demo` | The demo repository, opened with an `xdotool` click | PSS | none |
| `100k` | The 100,000-commit history, of which the first 600 commits load (`DEFAULT_LIMIT`) | PSS | ≤ 250 MB (the budget, asserted) |
| `history-100k`, `history-1m` | The whole history loaded (100,000, or 1,000,000 commits with a commit-graph), then one watcher refresh | settled and anonymous PSS, peak RSS (`VmHWM`), MB per 1000 commits over `100k`, refresh growth | 100k: ≤ 250 MB settled; peak delta < 2 × settled delta |
| `diff` | A 500k-line file with 5% of its lines changed and a rewritten 300k-line lockfile, each selected; a 200-event hover storm over the first; then a small file | PSS per step, delta against `100k`, hover growth | delta ≤ 60 MB; hover storm ≤ 5 MB |
| `cycle` | The `100k` tab closed and reopened 10 times | PSS after each close and open; least-squares slope | ≤ 0.2 MB per cycle; last close ≤ first open + 3 MB |
| `tabs-1`, `tabs-10`, `tabs-25` | That many small repositories open (2,000 commits, 500 files, 50 branches, 200 tags each), every tab visited | PSS, processes, MB per tab | ≤ 1 MB per idle tab; 25 tabs ≤ 250 MB |
| `soak` | The `100k` history with 200 working-copy changes 300 ms apart, then 60 s idle | PSS every 10 changes; slope of the second half; idle minus first refresh | plateau within 10 MB; slope ≤ 1 MB per 100 refreshes |

The new scenarios reach their state without clicks through test-only environment variables of the desktop app, read by `LaunchOptions::with_memory_env` and off in normal use:

- `GITAVERSE_MEMORY_HISTORY_LIMIT=<n>` loads `n` commits when a repository opens instead of 600 (`RepoService::with_initial_limit`).
- `GITAVERSE_MEMORY_SCRIPT` with `GITAVERSE_MEMORY_SYNC=<file>` drives the store once every launch folder is open: `ready`, `refresh` (report the first refresh that changes the working copy), `select:<path>,...` (select each working-copy file and wait for its diff), `cycle:<n>` (close the tab and reopen the folder, as from the recents) or `visit-tabs`. The app appends `<step> <event>` to the sync file and waits until `<file>.go` holds that step number, so the task samples a quiet app between steps.

The `demo` and `diff` scenarios need `xdotool`.

The app narrows its GPU drivers by re-executing itself at start-up (ADR-0006, notes of 2026-10-29); each run line says whether it did (`narrowed GPU drivers`, `GPU re-exec fallback` or `no GPU re-exec`). `--env GITAVERSE_NO_REEXEC=1` measures the app without it. The baseline below was taken before the re-exec; with it, every scenario is about 75 MB lower on the development machine (`empty` 156.9, `demo` 167.5, `100k` 172.3, `tabs-25` 199.0). Since file diffs are cut at 4 MiB and the diff view keeps its rows between renders (ADR-0006, notes on capped diffs), `diff` reads 264.5 with the 500k-line diff (its first 4 MiB), +2.9 after the hover storm and 247.1 with the lockfile, whose single hunk is past the cut, so the view shows only the note and "Show full diff". Since commit details and sizes are kept beside the history instead of in its list (ADR-0006, notes on commit details), `history-100k` settles at 286.1 (peak RSS 411.0 after a refresh) and the `soak` slope is 0.25 MB per 100 refreshes.

Baseline (2026-10-29, release build, medians of 3 runs, MB PSS): `empty` 218.8, `demo` 229.2, `100k` 234.5; `history-100k` 662.4 settled (4.3 MB per 1000 commits, 787 MB peak RSS after a refresh); `diff` 436.1 with the 500k-line diff (+201.6 against `100k`), +87.7 after the hover storm, 959.3 with the lockfile; `cycle` 0.06 MB per cycle, last close 1.9 above the first open; `tabs-1` 244.9, `tabs-10` 256.5, `tabs-25` 265.6 (0.84 MB per tab); `soak` 12.3 above the first refresh after the idle minute, second-half slope −1.2 MB per 100 refreshes. `history-1m` was not measured: the history loads in pages of 1,000 with `git log --skip`, so loading 1,000,000 commits is quadratic (472,000 commits after 9.5 minutes, about 45 minutes projected), past the scenario's 30-minute wait.

Update (2026-10-30, release builds, no other Gitaverse process): later pages now continue one walk (`gitaverse-app-queries` PARITY, "Search paging"), so `history-1m` completes: 1,275.9 MB settled, 1,536 MB peak RSS after the refresh, the whole scenario (two loads of 1,000,000 commits) in 32 s; `history-100k` 20.8 s before and 13.7 s after for one run. The malloc arena cap of the GPU re-exec (ADR-0006, notes of 2026-10-30) brings `cycle` to 0.17 MB per cycle and 2.1 MB after ten cycles (both targets met; 0.40 and 4.2 before) and `history-100k` to 263.8 MB settled (285.8 before; still above its 250 MB target).

## 10. Coverage, mutation and the audit

- Line coverage thresholds per crate group are those of ADR-0003, checked by `cargo xtask coverage` (95% kernel, domain, patch, graph, ports, git-parsers; 90% application, API, host, `ui-model`, `ui-repo`; 85% git-exec, the engine crates, the adapters and `cli`; 70% the GPUI crates). Test-only modules are excluded by name (rust-coding-standards.md §10).
- `cargo xtask mutants` runs `cargo-mutants` on `gitaverse-git-parsers` (≥ 80%), `gitaverse-patch` (≥ 80%), `gitaverse-graph` (≥ 75%), `gitaverse-kernel` (≥ 80%) and `gitaverse-app-commands` (≥ 75%); timeouts count as caught and unviable mutants are left out.
- There is no hosted CI ([ci-cd.md](../infrastructure/ci-cd.md)): the coverage, mutation and git-matrix runs are local, before a release, after changes to the crates they gate, and at least weekly while the code changes.
- The test auditor's report lists coverage per crate, the mutation score where applicable, retry rate, slowest tests, and cases missing from the crate's `PARITY.md` or plan row.

## 11. Checklist for a new test

- [ ] Right layer and place: `mod tests` next to the unit, `tests/` for integration, contract and end-to-end.
- [ ] Uses fakes or fixtures from the test crates, not hand-rolled mocks.
- [ ] Deterministic: no wall clock, no network, no real home directory, no fixed temporary paths, no `set_var`; property tests keep their regressions file.
- [ ] Error path covered (at least one `Err` case).
- [ ] Cancellation covered for anything taking `CallOptions`.
- [ ] Golden input re-recordable; property has a stated invariant in its name.
- [ ] Not `#[ignore]`d; cleans up (temporary directories, `Release` handles) by dropping them.
