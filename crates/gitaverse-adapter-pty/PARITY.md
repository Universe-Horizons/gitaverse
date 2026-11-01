# gitaverse-adapter-pty parity

Port of `packages/adapter-pty` (rust-port-plan.md §6, wave 3): `PortablePty` (TS `NodePty`, `node-pty.ts`) over `portable-pty` instead of node-pty, `select_shell` (`shell.ts`), `build_pty_env` and `is_allowed_inherited` (`pty-env.ts`). The port types (`PtyPort`, `PtyHandle`, `ShellSpec`, `PtySpawnOptions`, `PtyExit`, `PtySignal`; TS `pty-port.ts`) live in `gitaverse-ports` since the wave 2 consolidation.

TS cases count every `it`/`test` call and every row of an `it.each` table. Rust test names follow the TS descriptions in snake case.

Totals: 45 TS `it`/`test` call sites, 58 TS cases when every `it.each` row is counted. Ported: 54 cases; waived: 4 (below). Rust: 45 unit and property tests in `src/` (3 of them proptests) and 11 real-pty tests in `tests/pty_int.rs` (`#[ignore = "real-git"]`, because they start real processes; 6 of them are POSIX only (5 `#[cfg(not(windows))]`, 1 early return, like the TS `skipIf(isWin)` and early return)). Of these, 12 are Rust-only. All 56 pass on Linux (`cargo test -p gitaverse-adapter-pty -- --include-ignored`). 120 repeated runs of the real-pty suite, 8 in parallel, all passed. Clippy is clean for `x86_64-pc-windows-gnu` and `aarch64-apple-darwin`, but the tests have not run on Windows or macOS (wave 3 gate).

| TS test file               | TS cases                                                  | Rust tests             | Rust cases | Status                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| -------------------------- | --------------------------------------------------------- | ---------------------- | ---------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/node-pty.test.ts`     | 31 (25 call sites; `rejects the size %j` has 7 rows)      | `src/pty/tests.rs`     | 27         | Ported 27 against a fake `PtyBackend`. Waived 4: the size rows `cols: 1.5`, `rows: -3` and `cols: NaN` cannot be expressed with `u16` (`rows: Infinity` becomes `u16::MAX`, and a `rows: 1001` row is added); `a throwing listener does not affect the others` has no Rust counterpart, because listeners return `()` and cannot fail, and the coding standards (§5.6) forbid catching a panicking listener. `kill forwards the signal...` passes `PtySignal::Term` where TS called `kill()` with no signal (the port takes a signal). The secret-leak case checks the error's `Debug` and `Display` output instead of `JSON.stringify` |
| `src/node-pty.int.test.ts` | 8                                                         | `tests/pty_int.rs`     | 8          | Ported against `/bin/sh` in `ga-pty-*` temporary directories, with a `FakeEnv` (never the host's environment). Each test has a `cmd.exe` branch, like TS. `resize ... (stty size)` and `NotFound for a missing executable` are `#[cfg(not(windows))]`, matching TS `skipIf(isWin)`. Regular expressions are replaced by substring and line checks                                                                                                                                                                                                                                                                                       |
| `src/pty-env.test.ts`      | 10 (7 call sites; `rejects %s` has 4 rows)                | `src/pty_env/tests.rs` | 10         | Ported. The fast-check property is a `proptest` over maps of names without `=` or NUL                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `src/shell.test.ts`        | 9 (5 call sites; `ignores an unusable $SHELL` has 5 rows) | `src/shell/tests.rs`   | 9          | Ported                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |

Tests added beyond TS:

- `src/pty/tests.rs`:
  - `dropping_the_handle_of_a_live_session_hangs_it_up`
  - `dropping_the_handle_after_the_exit_signals_nothing`
  - `a_listener_added_after_the_exit_never_receives_data_and_releases_cleanly`
  - `an_exit_listener_released_before_the_exit_is_not_called`
  - `the_size_error_names_the_maximum`
- `src/shell/tests.rs`: `accepts_drive_paths_with_either_separator_and_unc_paths_as_comspec`.
- `src/utf8.rs`, for the incremental decoder that replaces node-pty's `encoding: 'utf8'`:
  - `reassembles_a_character_split_across_reads`
  - `replaces_invalid_bytes_and_a_truncated_tail`
  - the proptest `decoding_is_independent_of_how_the_bytes_are_cut`, which also compares against `String::from_utf8_lossy`
- `tests/pty_int.rs` (real pty):
  - `dropping_the_handle_hangs_up_the_shell`
  - `output_written_just_before_the_exit_is_delivered_before_the_exit`
  - `a_relative_program_is_found_on_a_relative_path_entry_of_the_cwd`

## Design

- **Backend seam.** `PtyBackend::spawn(&PtyBackendSpawn, PtyEvents)` replaces TS `PtyBackend.spawn`. The backend process reports output and exit through the `PtyEvents` sink instead of offering `onData`/`onExit` registrations. `PtyBackendProcess` has `pid`, `write`, `resize` and `kill(Option<PtySignal>)`. The request has no `name` or `encoding`: `TERM` comes from the environment, and output is always UTF-8.
- **Native backend** (`src/native.rs`, private). `portable-pty`'s `native_pty_system()` provides openpty on Unix and `ConPTY` on Windows. Each session runs three blocking loops on the `blocking` pool (detached tasks):
  - the **reader** reads the output and decodes it incrementally (`Utf8Stream`: a character split across reads is delivered whole, invalid bytes become U+FFFD);
  - the **writer** takes keyboard input queued on an `async-channel`, so `write` never blocks;
  - the **waiter** waits for the child's exit.

  On exit, the waiter closes the master (which ends `ConPTY`'s output pipe), closes the input queue, waits for the reader's end of output for at most 200 ms (node-pty's `DESTROY_SOCKET_TIMEOUT_MS`) and then reports the exit. Output written just before the exit therefore arrives before it.

- **Unix kill and exit.** `portable-pty` only sends `SIGHUP` and reports signals by name, so the Unix child is downcast to `std::process::Child` and handled with `rustix`:
  - the waiter observes the exit with `waitid(WEXITED | WNOWAIT)`, then reaps under the lock that `kill` takes, so a signal never reaches a reused pid;
  - `kill_process` sends the requested signal;
  - the exit code and signal number come from `ExitStatusExt`.

  On Windows, a `ChildKiller` terminates the process (`ConPTY` has no signals). It holds the process handle, so the pid cannot be reused meanwhile.

- **Late exit listeners.** An `on_exit` registered after the exit is called later through a `Defer` job (TS `queueMicrotask`). By default the job runs on the `blocking` pool. `PortablePty::with_defer` lets the unit tests run the jobs themselves, so "not called yet" and "released before delivery" are deterministic.
- **Exit order.** `PtyEvents::exit` drops the data listeners, calls the exit listeners, then resolves the `exit()` futures. This is the order TS shows, where awaiting `exit` resumes after the synchronous listener loop. The cancellation registration of the spawn is released at the exit.

## Deviations from TypeScript

1. **API shape.** The class is `PortablePty::new(Arc<dyn EnvPort>)`. Its test seams are builder methods: `with_backend`, `with_backend_loader` (lazy, retried after an `Unsupported` failure, like TS `loadNodePty`), `with_is_directory`, `with_is_executable` and `with_defer` (new). The size constants are `u16`. `kill` always carries a `PtySignal`, which the port requires. The backend's `kill(None)` (Windows) is node-pty's plain `kill()`. On POSIX, `None` means `SIGHUP`, node-pty's default.
2. **Error causes.** A spawn, write, resize or load failure records only the I/O error kind and OS error code as its cause, for example `entity not found (os error 2)`. Backend messages can quote the command line or `PATH` (portable-pty's lookup errors list `PATH`), and errors never carry the child environment. In TS the cause is the thrown `Error`, which `JSON.stringify` drops. Missing-program detection matches TS (`ErrorKind::NotFound`, or a message containing `ENOENT`, `not found` or `No such file`), plus `cannot find` (the `ConPTY`/`CreateProcessW` message) and `does not exist`/`doesn't exist` (portable-pty's own lookup).
3. **Exit values.** A signalled process reports `exit_code: 0` with the signal number, like node-pty. A status that cannot be read reports `exit_code: -1`. Windows exit codes are `DWORD`s, reinterpreted as `i32` (`0xC000013A` becomes negative).
4. **Dropping the handle** of a live session hangs it up: `SIGHUP` on POSIX, terminate on Windows, as when a terminal window is closed. TS has no counterpart, since a dropped JS object leaves the process running. After the exit, dropping signals nothing.
5. **Lingering output.** If a background job keeps the terminal open after the shell exited, the exit is reported after the 200 ms grace period and later output reaches nobody, as in node-pty. The reader task stays blocked in `read` until the terminal finally closes: Rust cannot interrupt it safely.
6. **Queued writes.** `write` returns `Ok` once the data is queued (node-pty also writes asynchronously). If an OS write fails, the queue closes and later writes return `Io`.
7. **Executable check.** The default `is_executable` accepts a regular file with any execute permission bit. TS used `access(X_OK)` for the current user, which would need `rustix`'s `fs` feature. This check only decides `NotFound` before spawning, and the OS still refuses a program it cannot run (as `Io` or `NotFound`).
8. **`SHELL` is always set.** `portable-pty` sets `SHELL` in the child, taking it from the environment we pass (`SHELL` is allowlisted) or else from the password database. node-pty set nothing. The child also becomes a session leader with the pty as its controlling terminal, with signal dispositions reset, as with forkpty.
9. **Windows extras that differ only in case.** For example, `Path` and `PATH` in the same `env` map: the last in byte order wins, because `PtySpawnOptions::env` is a `BTreeMap`. TS used object insertion order.

## New dependencies

- `rustix` (already in `[workspace.dependencies]` with `std` and `process`; Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT), as a Unix-only dependency. It provides `kill_process` and `waitid` with `WNOWAIT`. The §3 row lists it as `rustix (Unix: signals and the exit wait)`.
- Dev: `proptest` (workspace), listed in the §3 row's dev remark.
- `futures-lite` is used only by the integration tests (`FutureExt::or` for the exit timeout), so it is a dev-dependency. The scaffold's unused dev-dependencies `gitaverse-git-fixtures` and `gitaverse-test-support` were removed. `cargo xtask check-crate-graph --strict` is clean.

## Rust addition for "Analyse with Claude" (ADR-0007)

`build_pty_env` removes `ANTHROPIC_API_KEY` and `ANTHROPIC_AUTH_TOKEN` after merging the extras, so not even an extra brings them back (a removal list, not an allowlist: shells need the user's environment). Test: `tests/pty_int.rs` (`the_anthropic_key_never_reaches_the_shell_even_as_an_extra`).
