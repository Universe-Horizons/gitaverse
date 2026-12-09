# Testing guide

How to write and run the tests of Gitaverse (Rust, `crates/`). The strategy is decided in [ADR-0003](../management/decisions/0003-testing-strategy.md), carried over to Rust by [ADR-0004](../management/decisions/0004-rust-and-gpui.md); the binding rules are [rust-coding-standards.md §10](rust-coding-standards.md#10-testing) (and §15.6 for the UI). This page is the how-to. Last updated: 2026-10-28, when the hosted CI was removed and its coverage and mutation gates became `cargo xtask` tasks. The TypeScript test suites were retired on 2026-10-27 with the TypeScript implementation (their cases live on as the Rust tests listed in each crate's `PARITY.md`).

## 1. Running

| Command | What it runs |
|---|---|
| `cargo test --workspace --all-features` (`cargo test-all`) | Every test: unit, property, golden, contract, integration and end-to-end, the real-git, process, socket, pty, gpg and ssh-keygen tests included. Needs `git` ≥ 2.39 on `PATH`. No test is `#[ignore]`d |
| `cargo xtask check` | The whole gate: fmt, clippy, crate graph, traceability, Markdown links, test egress, then the line above |
| `cargo xtask check-test-egress` | No test builds the OS keychain, the real HTTP client against a real host or next to the Claude client, or reads `ANTHROPIC_API_KEY`, and no test can run the user's real `claude` (§8) |
| `cargo test -p gitaverse-git-parsers` | One crate |
| `cargo test -p gitaverse-git-read --test refs_contract_int` | One integration test file (`tests/refs_contract_int.rs`) |
| `cargo test -p gitaverse-git-parsers status_v2` | Tests whose name contains `status_v2` |
| `cargo xtask golden-record --git /usr/bin/git` | Re-records golden corpora with a specific git binary (writes a `git-<version>/` folder; review and commit the diff) |
| `cargo xtask bench [-p <crate>] [--baseline <file>]` | Benchmarks (`[[bench]]` targets); generated repositories are cached under `.cache/repos/` |
| `cargo xtask mutants [-p <crate>]` | Mutation testing (`cargo mutants`) of the crates in the mutation scope, each with its own tests, against its minimum score |
| `cargo xtask coverage` | Line coverage (`cargo llvm-cov`), measured once over the workspace and checked per crate against its minimum |
| `cargo xtask check-a11y [--release]` | The desktop app's accessibility trees (start screen, demo, palette, dialogs, toast, the changed-files trees of a commit, of the working copy and in high contrast) in an isolated AT-SPI session under `xvfb-run`, against the rules of [accessibility.md](accessibility.md) (Linux) |
| `GITAVERSE_TEST_GIT=<git> cargo test --workspace --no-fail-fast` | The whole suite on another git: the git matrix (2.39.5 and the newest release, built from source; [ci-cd.md](../infrastructure/ci-cd.md#the-git-matrix-by-hand)) |
| `xvfb-run -a cargo run -p gitaverse-desktop -- --smoke-test` | The desktop window opens on a virtual display and draws its first frame |
| `cargo run --release -p gitaverse-ui-imagination --example stroke_score` | Imagination's stroke scorecard: the measures of a sheet of real, recorded strokes, for the strokes as recorded and as the engine stores them when they are drawn again (§8.5) |

View tests need GPUI's element selectors, which GPUI records only when it is compiled with debug assertions (`debug_bounds`, gpui-pre 0.3.9): in a plain `cargo test --release` every view test that looks an element up fails with `no element …`. Run them in the dev profile, as `cargo test-all` and `cargo xtask check` do, or give GPUI its debug assertions in the release build: `cargo test --release -p gitaverse-ui-imagination --config 'profile.release.package.gpui-pre.debug-assertions=true' --config 'profile.release.package.gpui-pre-macros.debug-assertions=true'`. A keystroke that means the platform's command key is written `secondary-…` (Cmd on macOS, Ctrl elsewhere): a text field's Select all is `secondary-a`, since GPUI Kit's fields read `ctrl-a` as "to the start of the line" on macOS.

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
- `InMemoryFileSystem`, `FakeFileWatcher`, `FakeEnv`, `InMemoryDocumentStore` (with `remove` and `names`), `FakeHttpClient`, `RecordingLogger`, `FakeMetrics`.
- `FakeLanguageModel`: scripted answers or failures in order, an unscripted call fails the test, `count_tokens` answers a set count (or bytes ÷ 4), every request and key recorded, and a gate (`hold`/`release`) for single-flight tests. `InMemorySecretStore`: a keychain in memory whose backend can be made unavailable.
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
- No test uses real network services, credentials, keychains or the developer's GPG or SSH configuration. No test ever calls the Anthropic API: the analysis tests use `FakeLanguageModel`, the client's tests `FakeHttpClient` and a loopback server, the keychain adapter keyring's mock builder injected per instance, and the key comes from `FakeEnv`. `create_core` defaults to the real client and keychain, so the host's fake-host options (`tests/support/fake_host.rs`) default to `FakeLanguageModel` and `InMemorySecretStore`, and `test_support::real_core_options` to `OfflineLanguageModel` (every call fails) and `NoKeychain` (no keychain): a real-core test that reaches the analysis methods without its own fakes can neither send nor touch the OS keychain. No test runs the real Claude Code CLI either: the CLI backend's tests (`gitaverse-adapter-claude`, `tests/cli_int.rs`) run a fake `claude` shell script from a temporary directory on an injected search path, and the core's test options script both backends (`features.language_model` and `features.claude_code`). `cargo xtask check-test-egress` (in the gate) fails on test code that builds `KeyringSecretStore::new()`, the real HTTP client next to a `ClaudeClient` or against a non-loopback host, or reads `ANTHROPIC_API_KEY` through `std::env`; and on `ClaudeCodeCli::new` (the real search path), `ClaudeCodeCli` over the real spawner without an injected `search_path`, `Command::new("claude")`, or a core override of `features.language_model` without `features.claude_code`. Network tests use local bare repositories, `git daemon` or `git http-backend` on 127.0.0.1, and the hosting adapters run against recorded fixtures and a loopback server.

### 8.1 Shared real engine

There is one git engine for integration tests above the adapters: the production one. `gitaverse-application-testing` composes it, so the application and API crates, which may not depend on the engine, still test against real git through it. Hand-written test-only git engines are not allowed; extend the shared stack instead.

- `real_git_engine_factory(repo)` builds the git locator, executor (with the process scheduler and stderr classifier), the read and write engines and the composite engine over `gitaverse-adapter-os`'s spawner, file system and clock, the way `gitaverse-host`'s `create_core` does. The installation's environment is always the fixture's, so git never sees the developer's configuration, credential helpers, keychain, agents or GnuPG home.
- `open_local_stack(builder)` (feature `local`) wires a session on that engine with the full command pipeline and the local services, plus run, undo and redo, `state()` (observable state without `refs/gitaverse/*`), opening a linked worktree, and dispose. `real_remote_engine`, `real_rewrite_engine` and `real_blame` do the same for the remote, rewrite and blame engines.

The crate graph allows the test crate `gitaverse-application-testing` to depend on `gitaverse-git-exec`, `gitaverse-git-engine` and `gitaverse-adapter-os`. Production crates never depend on a test crate, so the edge is test-only by construction, and there is no cycle in production code.

What stays on fakes: unit tests keep `create_test_session` over `InMemoryReadModel`, the fake engine and scripted ports.

### 8.2 The changed-files trees (change map, board A)

- `gitaverse-change-map` unit tests: glob cases and limits; pathological patterns (`**/**/**/**/a*a*a*a*a*b` over 64 segments, `*a*a*a*a*a*a*a*a*b` over a 10,000-character name) bounded by a step counter the matcher keeps under `cfg(test)` (no timing); every crate directory of the workspace mapped to its layer, checked against the checked-in `tests/workspace-crates.txt` (a new crate fails the test until both are updated); a proptest that `layer_of` is total.
- `gitaverse-code-evidence` (ADR-0007):
  - golden tests: each case in `tests/golden/<case>/` holds `diff.patch` with real paths, the whole `old/` and `new/` files, and `evidence.expected.json` (`GOLDEN_RECORD=1` rewrites it). Three cases are snapshots of this repository's history; tests never read git history;
  - a score test: symbol precision and recall of at least 0.98 on the Rust cases, against each case's hand-written `truth.txt`, and at least one fallback symbol for every hunk;
  - the two phases (`link` over `extract_file`) equal `extract`, and shuffled input gives the same ids;
  - every budget sets its `EvidenceStats` field, and no id refers to a record that was left out;
  - the token scanner agrees with syn on items, lines and signatures;
  - dependent matching ignores comments and strings (raw strings included) and never reports a bare hit for a stoplisted name;
  - proptests: masking keeps lengths and line breaks, and extraction never panics on arbitrary text.
- `gitaverse-ui-model`: `file_tree` (grouping, compaction, badges, per-side keys, test nesting, filter, auto-expand, 10,000 files collapsed to their packages, a proptest that group counts are the sums of their files) and `composition` (largest-remainder shares summing to 1000 as a proptest, the deleted-lines fallback, crates top 6 plus "Others"); store tests in `store/tests_changes.rs` (counts load on opening, reload on worktree, index and HEAD changes only while the working changes are shown, a newer load cancels an older one, layers and their invalid-setting toast, "Tests under code" read and saved, per-tab tree state, demo counts equal to the demo hunks).
- `gitaverse-ui-repo` real-git test `tests/change_map_int.rs` (`IsolatedGitEnv`): a commit with a 70% rename, a binary file, a deletion and an addition maps to the right `FileStat` fields and its bar adds up to the commit's lines; staged, unstaged and untracked counts (a file over 512 KiB is not counted, unchanged files are not read again); 501 untracked files give 500 counted and one not counted.
- `gitaverse-ui-panels` view tests `tests/changed_files.rs`: no frame or tree rebuild across 100 hover changes and 100 selection changes; a 5,000-file commit builds only the visible rows, and End and Home make a rendered row the cursor; Enter opens a file; typing in the filter narrows the rows; a segment click filters by layer and a second click clears it; a partly staged file is in both trees.
- `gitaverse-ui-theme`: the chart colours have at least 3:1 contrast against the surface in every theme.
- `check-a11y`: the screens `changed-files-commit`, `changed-files-wip` and `changed-files-commit-hc` with the `VirtualTree` rule.

### 8.3 Analyse with Claude (backend, ADR-0007)

- `gitaverse-adapter-claude`: the request bodies for every effort fixed field by field (no `thinking`, sampling parameters or prefill; `output_config.effort` always set; the cache marker only on the last system block), the `count_tokens` body (no `max_tokens`, `fallbacks` or beta header), exact headers with the beta header only with the fallback, every stop reason (refusal with its category; cut-off and refused answers keep their usage), thinking blocks skipped; the retry policy on `FakeClock` (`retry-after` honoured and capped, 500 and 529 retried, 400/401/403/404/413 sent once, a timeout sent once with `maybeCharged`, a refused connection retried, a dropped one not, cancellation interrupts the backoff), a 3xx error with no second request, an oversized body, the key absent from `Debug` and logs, non-loopback http base URLs refused. Over a loopback server: the request on the wire, a hung server's timeout, and a 307 to a second server that receives nothing.
- `gitaverse-adapter-keyring`: keyring's mock builder injected per instance (round trip, delete), construction without a probe and one probe at most, a failing builder reported unavailable and storing refused.
- `gitaverse-app-analysis` unit tests: the credential rules (every token shape, placeholders skipped, path rules), hunk application, consent (first time, each reason to ask again, new paths counted), costs (cache writes priced, unknown models unknown), the prompt (a byte-identical stable prefix, paths, messages and fake fences escaped on one line, hunk lines keep their prefix, a fence id found in the payload replaced, the secret choke point per source: commit message, path, section header, symbol signature, dependent label, hunk), validation (each kind rule, chain continuity, tour ranges, unknown and malformed items dropped and counted, the uncovered hunks and the removed public symbols listed, texts shortened), pruning that keeps ids, one pool job per file, and the schema lint (every object closed and fully required, no recursion or bounds).
- `gitaverse-app-analysis` real-git tests `tests/analysis_int.rs` (`IsolatedGitEnv`): exclusions with rules and lines (force-added ignored files, `.env`, `.pem`, binary, a key in a `.rs` file, `Cargo.lock`), `prepare` and `preview` never calling the model, consent then run then a cache hit with no model call, the previewed prompt equal to the one sent, dependents of a changed trait found, disabled and missing-key runs sending nothing, the environment key before the stored one, cut-off, refused and unusable answers not cached, a fallback model named with an unknown cost, two concurrent runs sending one request, the token limit leaving out docs first, a key in the commit message blocking the send, working-copy results found by their probe, marks never set by default, and clearing the cache.
- `tests/secret_scan_precision.rs`: the content rules over every `.rs` and `.md` file of the working tree flag only the files on `tests/secret_scan_allowlist.txt` (fixtures with fake credentials on purpose).
- `gitaverse-api-analysis`: registration, parameter validation, the key never echoed, logged or repeated in an error (malformed parameters included), progress events scoped to the repository, an offline run.
- `gitaverse-host` `tests/analysis_int.rs`: prepare, preview and run through `create_core`'s client with the `language_model` and `secret_store` overrides; no HTTP request.
- The key in child processes: sentinels set only in the spec under test show that the OS spawner, the pty adapter and the git command builder never pass `ANTHROPIC_API_KEY` or `ANTHROPIC_AUTH_TOKEN`.
- **Manual smoke test** (not a test, and never run automatically): `GITAVERSE_SMOKE=1 ANTHROPIC_API_KEY=... cargo run -p gitaverse-adapter-claude --example smoke -- crates/gitaverse-app-analysis/src/schema.json` sends one request, charged to the key, so it runs only when a person starts it; ADR-0007 records the outcome.

### 8.4 Analyse with Claude (UI, ADR-0007)

- `gitaverse-ui-model` unit tests (`src/analysis/tests.rs`): the demo analysis cites only ids that exist and hunk ranges of the demo diffs, tour steps lie inside their hunks, it covers every board (an approximate link, a candidate, an uncovered hunk, a removed public symbol, chains whose links connect); `impact_layout` is deterministic, puts Core before UI and candidates last in their column, and a 500-file analysis draws 80 nodes and at most 200 edges with "N more files and M links not shown"; impact keys; the tour's order (read and skim chapters, skip chapters listed only, the uncovered chapter last) and its bounds; `claim_target` for F, H, S and E ids (old numbering for a pure deletion, commit and working-copy sources) and D ids (`Unchanged`); caveats; `pr_notes` with an injection golden (a markdown link, `<img>`, `@octocat` and `# Heading` render with no link, HTML, mention or heading); coverage lines, footer lines, consent reasons and the key status text.
- `gitaverse-ui-model` store tests (`store/tests_analysis.rs`, over `FakeBridge`): the demo shows every board with no bridge call; prepare → consent → run → ready, then no consent the second time; asking again after a model change with its reasons; the preview runs nothing and unchecking a file sends the exclusion; cancelling the dialog sends nothing; a second Analyse while running sends nothing; cancel before and after sending (the "may still be charged" text; a late answer is dropped); failure cards keep their usage, cost, source and rule; "Retry at lower effort" saves a lower effort and runs again; "Re-run excluding"; a disabled repository sends nothing; a cached commit result shows on selection without a run and opens no board; working-copy lookups wait for a board and the debounce and never follow watcher events; marks start empty, toggle and are saved; revealing a hunk selects its file and lines, revealing a candidate opens its popover and keeps the selection; the tab slice keeps the board and the tour position; **a sentinel key saved through the store appears in no `Debug` of the state or the fake bridge**; settings changes and the cache offer.
- `gitaverse-ui-repo` unit tests (`service/analysis/tests.rs`): charged failures keep usage and micro-dollar cost, secret hits their source and rule, refusals their category, cancellation its kind; plans map consent reasons, exclusion rules and lines, costs and key sources; results map the catalogue, boards and models.
- `gitaverse-ui-diff` view tests (`tests/analysis.rs`): the tabs show each board of the demo analysis; a file node reveals its file and lines, a candidate opens and closes its popover, a ledger evidence button reveals its hunk; marks toggle; the tour moves with Previous and Next and with `]`, `n` and `[`; the impact map moves with the arrow keys; **20 hover passes over every node rebuild neither the layout nor the edge paths** (`layouts_built`, `edge_paths_built`), and highlighting a chain rebuilds the paths once; a 500-file map draws 80 nodes and says what it left out; Analyse is disabled while running and the running card names its phase.
- `gitaverse-ui-overlays` view tests (`tests/analysis.rs`): consent shows what goes, unchecking a file prepares again, the preview is local, Analyse sends with consent accepted; Escape sends nothing; the consent facts are labelled estimates; **a sentinel key typed into the settings dialog is in no `Debug` of the state or the bridge, reaches the bridge as a `Secret`, and the field is empty after Save**; Save does nothing without a keychain; effort and the repository switch are saved.
- `gitaverse-desktop`: the panic hook's line never contains a registered key or URL credentials.
- `check-a11y`: the six `analysis-*` screens with their rules, including `Expect::NoValue("API key")`.

### 8.5 Imagination's stroke scorecard

Whether a change to Imagination's pen input (the pressure curve, the stabilizer, the minimum point distance) or to a brush law makes real strokes better is measured on real strokes, not on a synthetic pen.

- **The sheet**: `crates/gitaverse-ui-imagination/tests/fixtures/real_strokes` holds 65 strokes of one hand (33 pencil, 32 ink pen, 6,631 stored points) as a `drawing.json`, the group of each stroke (`groups.json`) and the measures' reference values from an independent numpy implementation (`reference-metrics.json`). The handwriting strokes were turned and scattered, so no word can be read. Beside them lie the two stabilizers' references: the averaging rule's output on every stroke from the prototype it was tuned as (`steady-reference.json`, with the prototype `steady.py`), and what the engine stored for the sheet at four smoothings before the averaging stabilizer (`classic-smoothing-000.json`, `-020`, `-060`, `-100`).
- **The scorecard** (`tests/support/scorecard`, test support that the `stroke_score` example includes with `#[path]`; not crate API): the ink pen's body width and its p90 / p10 (line weight), the pencil's ridge tone, the body pressures, the turning and tremor of three line samples, the ink pen's width shiver, the backward hooks at the stroke tips (by the editor's hook rule, with 10 points for its 50 ms), and the shape of replayed strokes against their input.
- **`tests/stroke_quality.rs`**: the sheet loads as the app saves it; the measures give the reference values (to 1e-9 of each value, 1e-6 through a brush law); a replay through `Editor::begin_stroke` / `extend_stroke` / `end_stroke` at smoothing 0 with the linear curve gives back every recorded point from a zoom of 8, and all but the points the minimum point distance drops at 100 %; a replay at the defaults (the averaging stabilizer, and hook removal) stays within the stabilizer's bound, leaves at most 0.72 and 0.60 of the two slow lines' tremor and 0.75 of the width shiver, keeps the squiggle's zigzag and every stroke's size (less the hooks it cuts), and leaves backward hooks on 2 strokes where the sheet has 24 with one; the engine stores, to the bit, the averaging rule of what classic smoothing stores less the hooks the editor's rule cuts (`hooks::cut`, with the times the pen reached and left each point worked out from the samples: it leaves a point with the first sample the minimum point distance from it or farther); and lifting the pen changes each recorded stroke only by its end hook. How much tremor and width shiver the default stabilizer may leave are constants at the top of the file, and the hooks it may leave an assertion: an engine change that is meant to move them tightens them there.
- **The two stabilizers**: the averaging rule (`steady::steady`) gives, for every recorded stroke, the output of the prototype it was tuned as (`steady-reference.json`, with `steady.py` beside it), within a step of the stored grid; drawn again sample by sample, the engine stores for every stroke exactly the rule of the points classic smoothing stores less the hooks the editor cuts (`hooks::cut`), at 10, 20, 60 and 100 (at the defaults it moves 3,965 of those 6,423 points and changes 4,122 pressures, asserted as counts); with "Classic smoothing" the engine stores, at a smoothing of 0, 20, 60 and 100, exactly the positions, pressures and tilts it stored before the averaging stabilizer (`classic-smoothing-*.json`); and at 60 and 100, where the pulled string comes first in both, the default leaves no more tremor on the slow lines than classic smoothing, keeps the strokes' size within 1 % of it and the squiggle's turning to at least `SQUIGGLE_TURNING_KEPT_ABOVE_DEFAULT` of it, and keeps every point within the leash, the string and the averaging's limit of the recorded path.
- **The fitted curve**: the sheet is the test vector of "Fit to my hand". `PressureCurve::fitted` over the sheet's body pressures (4,347, median 0.706, reaching full pressure; the histogram's quantiles are held to the reference's percentiles) gives a top of 1 and a firmness of 0.813, and the same curve when the bodies are taken by samples, as the app takes them. Drawn again with that curve, the ink pen's line weight and the pencil's tone range must reach `FITTED_INK_WEIGHT` and `FITTED_PENCIL_TONE_RANGE`, and the stored strokes must differ from the linear curve's in their pressures only: with classic smoothing each is the curve applied to the pen's own, and the averaging stabilizer stores its rule of those curved points.
- **The example** prints the scorecard for the input and for what the engine stored, with the smoothing, the stabilizer (`--classic-smoothing` for the one before the averaging), the length of the tapered ends (`--taper-length`, recorded in the stored strokes; no measure reads it), the pressure curve (`--firmness`, `--min-pressure`, `--top`, or `--fit` for the curve fitted to the drawing itself) and the zoom given by flags. Run it before and after an engine change and compare the two prints.
- **`tests/taper_default.rs`**: a tapered stroke at the default taper length (2.5 brush sizes) renders pixel for pixel as it did before the length was a setting: 50 renders (the ink pen at two sizes, the marker, the eraser, the pencil with and without the chip, the airbrush; a long wave, a short stroke, an arc and a circle; at 1 and 2 pixels a canvas pixel) hashed from the tree before the change. The pencil's renders are made with engine 3, as recorded, and again with engine 4 (the pencil that builds up where a stroke comes back over itself, which none of these shapes does) against the same hashes. Pinned to macOS on Apple silicon, where it was recorded; `raster`'s own Linux goldens (`the_solid_brushes_render_byte_identical`) cover the same ground there.
- **The pencil's passes** (engine 4; `src/pencil_passes_tests.rs`, and tests in `editor`, `viewport`, `format` and `tests/stroke_quality.rs`): k passes back and forth in one stroke against the same legs as k separate strokes (k = 1 to 8, pressures 0.3, 0.6 and 1, at 1 and 2 render pixels: at most a level of 255 at the darkest point and 1 % of ink per column); a pass drawn once byte-identical to engine 3, including the sheet's 12 pencil strokes that never come back over themselves (the 21 that do are never lighter, 15 of them darker); a hairpin's, an n's and a u's turn without a dark dot; an X and a figure-eight as dark where they cross as two strokes; batching, segment by segment and the live display at every sample of a retrace (and the Retina tiles every third sample) equal to the committed stroke, also for strokes that close (one with its end hooked back over its start, which needs the end kept out of the final part for `PASS_NEW` widths); engine 4 written only on pencil strokes and read back. These run on every platform.

What each measure is, the numbers of today's engine and what the sheet cannot tell are in the [crate README](../../crates/gitaverse-ui-imagination/README.md#stroke-scorecard).

### 8.6 The macOS pen reader

`gitaverse-ui-macos-pen` reads a pen's pressure from AppKit events ([ADR-0008](../management/decisions/0008-macos-pen-unsafe-exception.md)). Its tests need no pen and no window:

- **On every platform** (`src/lib.rs`): the pure choice between an event's two pressures (`pressure_choice`, `pen_pressure`): the tablet point's own while it is within one 8-bit step of `NSEvent`'s (each of the 65,536 levels with the 8 bits macOS keeps of it; levels up to 257 away from a step, either side, and the 258th), `NSEvent`'s when the tablet point has none or the two are apart, and, for every pair, a pen's pressure within one step of `NSEvent`'s wherever `NSEvent` has one.
- **On macOS only** (`src/monitor.rs`, `#[cfg(target_os = "macos")]`): the reader itself, on synthetic events. Each test builds a `CGEvent` as a tablet driver does (a mouse event with the tablet-point subtype, its tablet pressure and its mouse pressure set to one press, or set apart to tell which accessor gives which), turns it into an `NSEvent` and reads it with the functions the monitor uses. The events are never posted to the system, and no window or running application is needed. The tests take turns: AppKit makes an `NSEvent` of a `CGEvent` with Carbon event calls that set themselves up on first use without a lock, and with the test threads doing that at once the test binary crashed in about one run of fifteen. Every test that touches AppKit therefore runs its body inside `on_appkit`, which holds one lock and an autorelease pool of its own (so its events are given back before the next test starts, not when its thread ends); 900 runs of the test binary after that, at 1, the default number and 32 threads, had no failure. On Linux these tests are not compiled.

What they cannot cover is installing the monitor, finding the event's window and what a real tablet driver puts into its events; the manual test plan for that is in the [Imagination crate README](../../crates/gitaverse-ui-imagination/README.md#manual-test-on-macos-with-a-wacom-tablet). What `gitaverse-ui-imagination` does with the events is tested there on every platform, on plain `TabletEvent` values (`pressure::appkit`).

## 9. Benchmarks

Benchmarks are `[[bench]]` targets with `harness = false` in the crate they measure, built on `gitaverse_test_support::bench`; each prints one `gitaverse-bench {json}` line with its median and target. `cargo xtask bench` runs them, fails on a missed target and compares with a saved baseline (`--save`, `--baseline`, `--tolerance`). Targets tracked: graph open first 2000 rows (< 300 ms with a commit-graph, < 1.5 s without), full 100k layout (< 1.5 s, < 40 MB), 1M rows resident (≤ 150 MB), status on 100k files, spawn cost per OS, p95 diff latency while auto-fetches run, and the code-evidence extractor's memory (`evidence_memory`, below). Time budgets are never asserted in `cargo test`. The UI budgets (start-up, memory, frame time) are measured with the GPUI spike example (ADR-0006); the memory of the app itself is measured with `cargo xtask measure-memory` (9.1).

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

The code-evidence extractor (`gitaverse-code-evidence`, [ADR-0007](../management/decisions/0007-claude-change-analysis.md)) is not linked into the app yet, so its memory is a benchmark of the crate, not a scenario above: `cargo xtask bench -p gitaverse-code-evidence` runs `benches/evidence_memory.rs`, which measures `extract_file` on synthetic Rust files, each scenario in a fresh child process. Budgets (asserted as bench metric maximums): peak RSS delta ≤ 96 MB and growth over five more extractions ≤ 8 MB; the RSS after the syntax tree is dropped is reported only, because glibc keeps freed pages for reuse.

| Scenario | Reads it with | Peak delta | After drop | Growth over 5 runs |
|---|---|---|---|---|
| `512 KiB, syn` (the largest file syn parses, `Budget::max_parse_bytes`) | syn | 54.8 MB | 52.4 MB | 3.5 MB |
| `1 MiB, scanner` (the largest file read, `Budget::max_file_bytes`) | the token scanner | 22.0 MB | 15.6 MB | 4.1 MB |

(2026-10-31, release profile.) syn's own tree of 1 MiB of Rust takes 87 MB, which is why files over 512 KiB go to the scanner.

The app narrows its GPU drivers by re-executing itself at start-up (ADR-0006, notes of 2026-10-29); each run line says whether it did (`narrowed GPU drivers`, `GPU re-exec fallback` or `no GPU re-exec`). `--env GITAVERSE_NO_REEXEC=1` measures the app without it. The baseline below was taken before the re-exec; with it, every scenario is about 75 MB lower on the development machine (`empty` 156.9, `demo` 167.5, `100k` 172.3, `tabs-25` 199.0). Since file diffs are cut at 4 MiB and the diff view keeps its rows between renders (ADR-0006, notes on capped diffs), `diff` reads 264.5 with the 500k-line diff (its first 4 MiB), +2.9 after the hover storm and 247.1 with the lockfile, whose single hunk is past the cut, so the view shows only the note and "Show full diff". Since commit details and sizes are kept beside the history instead of in its list (ADR-0006, notes on commit details), `history-100k` settles at 286.1 (peak RSS 411.0 after a refresh) and the `soak` slope is 0.25 MB per 100 refreshes.

Baseline (2026-10-29, release build, medians of 3 runs, MB PSS): `empty` 218.8, `demo` 229.2, `100k` 234.5; `history-100k` 662.4 settled (4.3 MB per 1000 commits, 787 MB peak RSS after a refresh); `diff` 436.1 with the 500k-line diff (+201.6 against `100k`), +87.7 after the hover storm, 959.3 with the lockfile; `cycle` 0.06 MB per cycle, last close 1.9 above the first open; `tabs-1` 244.9, `tabs-10` 256.5, `tabs-25` 265.6 (0.84 MB per tab); `soak` 12.3 above the first refresh after the idle minute, second-half slope −1.2 MB per 100 refreshes. `history-1m` was not measured: the history loads in pages of 1,000 with `git log --skip`, so loading 1,000,000 commits is quadratic (472,000 commits after 9.5 minutes, about 45 minutes projected), past the scenario's 30-minute wait.

Update (2026-10-30, release builds, no other Gitaverse process): later pages now continue one walk (`gitaverse-app-queries` PARITY, "Search paging"), so `history-1m` completes: 1,275.9 MB settled, 1,536 MB peak RSS after the refresh, the whole scenario (two loads of 1,000,000 commits) in 32 s; `history-100k` 20.8 s before and 13.7 s after for one run. The malloc arena cap of the GPU re-exec (ADR-0006, notes of 2026-10-30) brings `cycle` to 0.17 MB per cycle and 2.1 MB after ten cycles (both targets met; 0.40 and 4.2 before) and `history-100k` to 263.8 MB settled (285.8 before; still above its 250 MB target).

## 10. Coverage, mutation and the audit

- Line coverage thresholds per crate group are those of ADR-0003, checked by `cargo xtask coverage` (95% kernel, domain, patch, graph, ports, git-parsers; 90% application, API, host, `ui-model`, `ui-repo`; 85% git-exec, the engine crates, the adapters and `cli`; 70% the GPUI crates). Test-only modules are excluded by name (rust-coding-standards.md §10).
- `cargo xtask mutants` runs `cargo-mutants` on `gitaverse-git-parsers` (≥ 80%), `gitaverse-patch` (≥ 80%), `gitaverse-graph` (≥ 75%), `gitaverse-kernel` (≥ 80%) and `gitaverse-app-commands` (≥ 75%); timeouts count as caught and unviable mutants are left out.
- There is no hosted CI ([ci-cd.md](../infrastructure/ci-cd.md)): the coverage, mutation and git-matrix runs are local, before a release, after changes to the crates they gate, and at least weekly while the code changes.
- An audit of the tests reports coverage per crate, the mutation score where applicable, the retry rate, the slowest tests, and cases missing from the crate's `PARITY.md` or plan row (the [round reports](../archive/README.md) in the archive are the audits of the first core).

## 11. Checklist for a new test

- [ ] Right layer and place: `mod tests` next to the unit, `tests/` for integration, contract and end-to-end.
- [ ] Uses fakes or fixtures from the test crates, not hand-rolled mocks.
- [ ] Deterministic: no wall clock, no network, no real home directory, no fixed temporary paths, no `set_var`; property tests keep their regressions file. No real language model, keychain or API key (`cargo xtask check-test-egress`).
- [ ] Error path covered (at least one `Err` case).
- [ ] Cancellation covered for anything taking `CallOptions`.
- [ ] Golden input re-recordable; property has a stated invariant in its name.
- [ ] Not `#[ignore]`d; cleans up (temporary directories, `Release` handles) by dropping them.
