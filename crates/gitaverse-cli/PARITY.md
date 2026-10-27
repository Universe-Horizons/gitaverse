# gitaverse-cli parity

Port of `packages/host-node/src/cli` (`run.ts`, `format.ts`, `serve.ts`, `serve-worker.ts`) and `src/bin.ts`: the `gitaverse-core` binary on `clap` (`doctor`, `open <path> <view>`, `serve --message-port`), exit codes 0, 1, 2 and 130, redacted error output, and `serve` over the channel transport. Status: **ported** (wave 5, 2026-10-27).

Measured on Linux with git 2.43.0: `cargo test -p gitaverse-cli --all-features -- --include-ignored` runs 100 tests (21 unit tests in `src/`, 51 in `tests/run.rs`, 23 in `tests/run_int.rs`, all of them `#[ignore = "real-git"]`, and 5 in `tests/askpass_bin.rs`, which run the binary in askpass helper mode against a listener of the test, no git), all passing (re-measured 2026-10-27 after the audit fixes; 91 tests in five consecutive runs before them). Line coverage at the wave 5 integration (`cargo llvm-cov` after `cargo llvm-cov clean --workspace`, real-git tests included, test-only files excluded as in CI): 92.3% (CI gate 85%; `main.rs` and the process streams count as uncovered because the process tests run the binary with a cleared environment).

## Test files

TS cases count every `it`/`test` and every `it.each` row (rust-port-plan.md §6). An `it.each` table is one Rust test that loops over its rows.

| TS test file                        | TS cases | Rust tests                                                                                                    | Status                        |
| ----------------------------------- | -------- | ------------------------------------------------------------------------------------------------------------- | ----------------------------- |
| `host-node/src/cli/format.test.ts`  | 15       | `src/format.rs`: 17 (2 Rust additions)                                                                        | Ported                        |
| `host-node/src/cli/run.test.ts`     | 65       | `tests/run.rs`: 51 (4 Rust additions); the 17 usage rows and the 3 `--spec` rows loop in one test each        | Ported (4 adapted, see below) |
| `host-node/src/cli/run.int.test.ts` | 21       | `tests/run_int.rs`: 23, real-git (1 is the process-environment half of a `run.test.ts` case, 1 Rust addition) | Ported (3 adapted)            |

| — | — | `tests/askpass_bin.rs`: 5 (the binary as its own askpass helper) | Rust addition |

In all: 101 TS cases; 100 Rust tests. Rust additions: `a_limit_above_u32_max_is_sent_as_u32_max_and_the_server_refusal_is_reported`, `the_askpass_helper_of_the_caller_reaches_the_core_in_helper_mode` and `forwards_the_askpass_helper_to_the_worker_core` (`tests/run.rs`), `a_limit_above_u32_max_is_invalid_params_as_in_ts` (`tests/run_int.rs`), the five tests of `tests/askpass_bin.rs`, `the_json_form_keeps_the_ts_field_order_and_blanks_credential_keys` and `json_numbers_are_written_as_javascript_writes_them` (format), `usage_errors_use_the_commander_wording` (the exact TS text of every usage error), and in `src/run.rs` `positive_int_takes_safe_positive_integers_only`, `paths_resolve_lexically_against_the_working_directory`, `the_command_line_is_well_formed` and `every_option_appears_in_the_help_text_of_its_command`.

### Adaptations

- **The stub core.** TS replaced `createCore` with an object whose `client.call` answered from a table. Here `RunCliOptions::create` returns a `CliCore` whose real `ApiClient` talks to a scripted `Transport` (`tests/support/mod.rs`): requests are answered by method name and every request and `cancel` frame is recorded. The Rust client decodes results into their types, so the stub answers whole DTOs (TS `repos.open` answered `info: {}`).
- **`the signal is handed to every API call`.** TS compared the `signal` object of each recorded call. Here each call (`repos.open`, then `status.get`) is left unanswered and the token is cancelled while it waits: the run exits 130 and a `cancel` frame for that request reaches the core.
- **`a stub that throws`.** A Rust call cannot throw; the stub panics inside the transport. The command boundary catches the panic, disposes the core and reports `Internal` (`error.host.unexpected`), redacted, exit 1.
- **`the default log level is error, unless GITAVERSE_LOG is set`.** The injected-environment halves are in `tests/run.rs`. The process-environment half (TS `vi.stubEnv`) cannot set a process variable in Rust (`std::env::set_var` is `unsafe` in edition 2024, and `unsafe` is forbidden), so it runs the binary with and without `GITAVERSE_LOG=debug` (`tests/run_int.rs`, `gitaverse_log_of_the_process_environment_turns_logs_on`).
- **`forwards the worker options of the caller`.** TS forwarded Node flags (`execArgv`); the Rust worker settings are its exit timeout and executor threads (`WorkerSettings`).
- **`startCoreWorker`.** The worker is a thread with its own executor, reached over `ChannelTransport` (rust-coding-standards.md §14.9). `Typed arrays cross the port by structured clone` becomes: the binary columns cross as JSON markers and arrive as vectors. `a worker that crashes after it is ready` uses the `CoreWorkerOptions::main` seam (TS `workerFile`), which reports ready and then panics: `exited` is 1 and calls fail. `a worker file that does not exist` becomes `a_worker_that_ends_before_it_is_ready_is_an_err_not_an_exception` (a main that returns without reporting): `Internal` `error.host.workerStartup`.
- **`SIGINT stops a serving process with 130`** sends the signal with `kill -INT` and runs on Unix only.
- **`mustErr helper`** uses `gitaverse_host::test_support::must_err`.

## Deviations

- **Errors.** The printable error is the wire `ErrorDto` (TS `PrintableError`, the common part of `AppError` and `ErrorDto`); `create_core` errors are converted with `ErrorDto::from_app_error`, and the `create` and `start_worker` seams answer `ErrorDto`.
- **Help and usage errors.** `clap` parses; the help texts are commander's byte for byte (literal `clap` templates, wrapping included), except the two `serve` lines, which in TS describe a worker_threads `MessagePort` (`Serve the core to an ApiClient over a channel transport (demo).`, `--message-port  serve over a message channel`). Usage errors use commander's wording (`error: unknown option '--bogus'`, `error: missing required argument 'view'`, `error: too many arguments for 'open'. Expected 2 arguments but got 3.`, invalid and missing option values, `error: required option '--message-port' not specified`); a `clap` error commander has no counterpart for keeps `clap`'s text, which also starts with `error:`. As with commander, the global options are accepted after the command too.
- **`serve`.** The core runs on a thread with its own `smol` executor and is reached over the channel transport; `--message-port` stays required. `close` cannot terminate a thread (TS `worker.terminate()`): after the exit timeout it logs `cli.serve.workerStuck` at `warn` and leaves the thread to end. The worker's exit code is 0, or 1 after a panic. The CLI hands an injected environment (`RunCliOptions::env`) to the worker's core too, where the TS worker inherited the process environment.
- **`--json` output.** `to_js_json` writes what `JSON.stringify` writes: fields in declaration order, compact, integral numbers without a fraction (`1700000000`, not `1700000000.0`). The `details` of an error printed as JSON come out with sorted keys (`serde_json` maps without `preserve_order`); TS kept insertion order. The JSON error form redacts like the kernel: it asks `redact_value` which keys hold credentials instead of keeping a second list.
- **Signals (`bin.ts`).** SIGINT and SIGTERM (Ctrl-C on Windows) cancel the run through `async-signal`; a second signal ends the process at once with 130 (Node's default once the `process.once` handler is spent). The last-resort `error.host.unexpected` of `bin.ts` lives in `run_cli`, which never panics.
- **Askpass helper (Rust addition).** TS gave the askpass bridge `process.execPath` plus its helper script, so a helper always existed. The binary is its own helper: `main` first calls `gitaverse_host::run_askpass_helper_mode`, which, when the first argument is `--gitaverse-askpass-helper`, relays the prompt (the remaining arguments) to the session's listener and prints the answer, nothing else (exit 0, or 1 without a session, when declined or unreachable). `main` sets `RunCliOptions::askpass_helper` to `current_exe`, which reaches `CoreOptions::askpass_helper` (with `askpass_helper_args`) for `open` and `doctor` and `WorkerCoreOptions::askpass_helper` for `serve`; a `gitaverse-askpass` next to the binary is no longer needed. A library caller of `run_cli` that leaves it `None` keeps the host default.
- **Logging.** The command runs under the core's `tracing` dispatcher (`WithSubscriber`), so the CLI's own task logs to the core's sinks; the binary does not install a process-wide default.
- **Values.** `graph.open`'s `initialLimit` is a `u32` on the wire, so a `--limit` above `u32::MAX` (the option accepts up to 9007199254740991, as in TS) is clamped and sent as `u32::MAX`; the server refuses it as `InvalidArgument` `error.api.invalidParams` (`initialLimit`, `too_big`), as TS refused the value itself. The text output is byte-identical to the TS CLI for `--limit 5000000000` and `--limit 9007199254740991`; the `--json` form differs only in the sorted `details` keys described above. A path argument that is not UTF-8 is converted lossily, because the API takes strings.

## Parity check against the TS CLI

`node --conditions=@gitaverse/source --import <tsx loader> packages/host-node/src/bin.ts` and `target/debug/gitaverse-core` were run with the same arguments, `HOME` and app data in a scratch directory (2026-10-27, git 2.43.0):

- `open . <view>` for `graph`, `graph --limit 3 --order date`, `refs`, `status`, `diff`, `diff --spec index`, `diff --commit <oid>`, `diff --commit <oid> --file README.md`, `diff --file README.md`, `history --file README.md`, `details` and `details --commit <oid>`, as text and with `--json`, on this repository and on a fixture repository (merge, branch, light and annotated tags, a stash, staged, unstaged and untracked changes, unicode and CRLF files): 48 runs, stdout, stderr and exit codes byte-identical, error cases included. `cargo run -p gitaverse-cli -- open . graph --json` prints the same bytes as the TS CLI on both repositories.
- All 17 usage errors of `run.test.ts` plus `doctor x`, `--version`, `doctor --help`, `open --help`, `help open`, `help doctor`, `serve --message-port --once` and the startup errors (`--git /nope/git doctor`, `open /tmp status`, the `serve` startup error): byte-identical. The top-level help and `serve --help` differ only in the `serve` lines above.
- `doctor` differs in what the host reports, not in the CLI: the watcher backend (`fs` here, `parcel` in TS) and the key order of the checks' `params` and `details` (sorted by the host's `serde_json` maps).

## Dependencies

- `async-signal` 0.2.14 (smol family, MIT OR Apache-2.0, already in the lock file through `async-process`): new in `[workspace.dependencies]`, used by the binary for SIGINT and SIGTERM. `std` has no signal API and `unsafe` is forbidden.
- `serde` (workspace): the `Serialize` bound of the JSON writer.
- Both are missing from the crate's rust-port-plan.md §3 row, so `cargo xtask check-crate-graph --strict` warns about them.

## Fixtures

`run.test.ts` and `run.int.test.ts` import `host-node/src/__fixtures__/helpers.ts`; the parts they use are `gitaverse_host::test_support` (`must_err`, `isolated_os_env`, `git_path_of`; dev-dependency with the `test-support` feature). The stub rig of `run.test.ts` is `tests/support/mod.rs`. Fixture repositories come from `gitaverse-git-fixtures` in `gitaverse-test-support`'s isolated git environment.
