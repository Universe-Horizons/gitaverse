# gitaverse-app-files parity

Port of `packages/application/src/files` (rust-port-plan.md §2, §6; TS module M-45): `WorkingFileService` (read, write, version, changedSince), the `file.write` command handler with its custom compare-and-swap undo and redo, the path rules (`resolveWorktreePath`, `locate`), the codec (`decodeFile`, `encodeContent`) and the fingerprint. Status: **ported**.

TS cases count every `it`/`test` call site, the two `it.skipIf(...)` cases of `files.int.test.ts` (which the scaffold's count of 185 missed) and every `fc.assert` property. Real-git cases run with the other tests and pass with `cargo test -p gitaverse-app-files`. Line coverage (`cargo llvm-cov`, every test): 97.6%.

| TS test file                                              | TS cases | Rust tests                      | Rust cases | Status                                                        |
| --------------------------------------------------------- | -------- | ------------------------------- | ---------- | ------------------------------------------------------------- |
| `packages/application/src/files/codec.prop.test.ts`       | 3        | `src/codec.rs` (proptest)       | 3          | Ported                                                        |
| `packages/application/src/files/codec.test.ts`            | 20       | `src/codec.rs`                  | 20         | Ported (1 partial, below)                                     |
| `packages/application/src/files/files.int.test.ts`        | 42       | `tests/files_int.rs`            | 42         | Ported (real git)                                             |
| `packages/application/src/files/files.type.test.ts`       | 3        | `tests/files_type.rs`           | 3          | Ported (compile-time checks)                                  |
| `packages/application/src/files/fingerprint.prop.test.ts` | 3        | `src/fingerprint.rs` (proptest) | 3          | Ported                                                        |
| `packages/application/src/files/fingerprint.test.ts`      | 5        | `src/fingerprint.rs`            | 5 (+1)     | Ported                                                        |
| `packages/application/src/files/handler.test.ts`          | 48       | `tests/handler.rs`              | 48 (+3)    | Ported                                                        |
| `packages/application/src/files/paths.prop.test.ts`       | 3        | `src/paths_tests.rs` (proptest) | 3          | Ported                                                        |
| `packages/application/src/files/paths.test.ts`            | 24       | `src/paths_tests.rs`            | 24 (+2)    | Ported                                                        |
| `packages/application/src/files/register.test.ts`         | 4        | `tests/register.rs`             | 4 (+2)     | Ported (1 partial, below)                                     |
| `packages/application/src/files/service.test.ts`          | 32       | `tests/service.rs`              | 32 (+1)    | Ported (1 partial, below)                                     |
| (Rust only)                                               |          | `src/types.rs`                  | 3          | JSON shapes of `FileVersion`, the enums and `ExpectedVersion` |

Totals: 187 TS cases, 199 Rust tests (12 added: the fingerprint against values computed by the TS implementation, Windows reserved names and the native path helpers, a non-finite `mtimeMs` in typed parameters, the JSON round trip of the handler's result and parameters (§13.4), the directory kind of the fake, a detached registration, the handler against its undo guarantee row, and the service's handling of the handler's value).

Test names are the TS descriptions in snake case; nested `describe` blocks prefix them where TS repeats a description (`undo_...`, `redo_...`, `failures_...`, `windows_worktrees_...`, `stale_detection_...`).

## Partially ported cases

TS-only parts with an allowed reason (rust-coding-standards.md §6: the type system makes the input impossible):

- `codec.test.ts` "refuses unpaired surrogates in every Unicode encoding, accepts valid pairs": a Rust `&str` cannot hold an unpaired surrogate, and `serde_json` rejects one in parameters, so the refusal half is a test that `serde_json` rejects `"\ud800"`; the accepted-pairs half is ported as is.
- `service.test.ts` "refuses unknown options and unencodable text without running anything": TS casts `'ebcdic'` and `'cr'` into the options and expects `files.options`; `WritableEncoding` and `WriteEol` are enums, so the call cannot be written (the test checks that serde refuses those strings instead). The `'\ud800'` content is impossible for the same reason as above. The latin1 case is ported as is.
- `register.test.ts` "registers and releases": TS calls `release()` twice (the second is a no-op); `Release::release` consumes the handle, so the second call cannot be written.

## Deviations from TypeScript

- **`expected`.** TS `expected?: FileVersion | null` (absent: no check, `null`: the file must not exist) is the enum `ExpectedVersion { Any, Absent, Version(FileVersion) }` (`Any` is the default and is left out of the JSON; `Absent` is `null`). The JSON of `FileWriteParams` is the TS JSON, so journal entries are interchangeable.
- **`FileVersion.mtime_ms` is `f64`**, as the TS number (Node reports fractional milliseconds), and is written without a fraction when whole (`1700000000123`, not `1700000000123.0`), so the JSON is the one `JSON.stringify` writes. `FileStat::mtime_ms` (an `i64`) converts exactly. Equality is the TS `===` on numbers.
- **Stale detection is at whole-millisecond resolution.** `FileSystemPort`'s `FileStat::mtime_ms` (`gitaverse-ports`) is an `i64` count of whole milliseconds, so the version this crate builds has no fraction, while Node's `mtimeMs` keeps the sub-millisecond part. Two external edits of the same size within one millisecond make `file.write` answer `Stale` in TS but pass the expected-version check here (the check compares only time and size, as in TS). The cause is the port type, not this crate; closing the gap needs a finer time in `FileStat` (for example nanoseconds), a ports change reported to the plan owner.
- **`fileWriteSchema`** (zod) is `parse_file_write_params` (serde for the structure plus `validate`: `path` of 1..=4096 UTF-16 code units that `RepoRelativePath::parse` accepts, a finite `expected.mtimeMs`). The handler's `CommandHandler::validate` is the same check, so the registry's `prepare` reports the same issues. JSON has no `NaN`, so a non-finite time can only come from typed parameters.
- **No `files.options` error.** TS `write` checks `writableEncodings.includes(...)`/`writeEols.includes(...)` because its option types can be bypassed by a cast; the Rust enums make that check unreachable, so it is not ported (`WRITABLE_ENCODINGS` and `WRITE_EOLS` are still exported). TS's second `parseRepoRelativePath(wp.rel)` in `write` (always `ok`) is dropped too.
- **No unpaired-surrogate check** in `encode_content` (see above); the latin1 check is the TS one (any code point above U+00FF, astral characters included).
- **Handler type.** TS `FileWriteImpl` (a structural type cast to `CommandHandler` with `asCommandHandler` because `file.write` is outside the closed `commandKinds` list) is the struct `FileWriteHandler` implementing `CommandHandler` with `Params = FileWriteParams` and `Output = WrittenFile`; the Rust command set is open, so no cast is needed. `FileWriteDeps` is `WorkingFileHandlerDeps` (the same two members; `files_internal::FileWriteDeps` is an alias).
- **Registration.** `register_working_file_handlers` returns `Result<Release>`: registering twice is `Err(Internal)` (TS throws), and the handlers registered before the failing one are unregistered again. Detaching the returned `Release` keeps the registrations for good.
- **Service API.** Methods take `&RepositorySession` (`write`: `&Arc<RepositorySession>`, which the executor needs) and the options by reference: `read(session, path, &ReadFileOptions)`, `write(session, path, content, &WriteFileOptions, &RunOptions)`, `version(session, path, &ReadFileOptions)`, `changed_since(session, path, Option<&FileVersion>, &ReadFileOptions)`. `ReadFileOptions` carries the TS `CallOptions` part in `call`. `WriteRunOptions` (a TS alias of `RunOptions`, outside the barrel) is not ported. The executor's value is deserialised into `WrittenFile`; a value of another shape is `Internal` (TS casts).
- **Fingerprint.** Bit for bit the TS function (`Math.imul` is `wrapping_mul` on `u32`, the length is XORed as TS `ToInt32`); a test pins values computed with the TS code, so undo works across both builds.
- **Path helpers.** JS string slicing becomes char-boundary safe slicing; the Windows case-insensitive prefix comparison compares char by char with Unicode lowercasing (TS lowercases both strings and slices by UTF-16 length).

### Test differences

- `service.test.ts` casts a recording object to `CommandExecutor`; `tests/service.rs` uses the real `CommandExecutor` with a recording `file.write` handler (not undoable) registered, so the recorded parameters are the JSON the service hands to the pipeline. The bare-repository case opens a bare model session instead of casting `{ info: { worktree: null } }`, and also checks `write`.
- TS replaces `fs.stat`/`fs.writeFileAtomic` on the in-memory file system; `tests/support/mod.rs` has `HookedFs`, a `FileSystemPort` wrapper with stat and write hooks.
- `handler.test.ts` builds its context with `unitContext` of `local/__fixtures__/unit.ts` (`gitaverse_application_testing::local::unit_context`). The scripted ports record owned arguments (`calls_to("stage")[0].get::<PathSelection>(1)`).
- `files.int.test.ts` shares one isolated git environment per file; each Rust test has its own (`IsolatedGitEnv::new()`), and files outside the worktree live in the environment's root instead of `os.tmpdir()`. `nodeFileSystem` is the stack's real file system (`LocalStack::fs`). `describe.skipIf(isOs('win32'))` is `#[cfg(unix)]`, `it.skipIf(!isOs('linux'))` is `#[cfg(target_os = "linux")]`; `utimes` is `File::set_modified`; `Promise.all` of eight saves runs on a `smol::LocalExecutor`; the read-during-save case zips the save with a reading loop that yields between reads.
- `files.type.test.ts` (`expectTypeOf`) becomes functions that only compile with the expected signatures.

## Dependencies

- Production code uses `gitaverse-app-commands` and `gitaverse-app-session` (the TS imports). Only the tests use `local` (its `__fixtures__`, through `gitaverse-application-testing` with the `local` feature), so the crate has no dependency on `gitaverse-app-local` (dropped by the wave 4 integration, with its rust-port-plan.md §3 row).
- `file.write` has its row in `undo_guarantees` of `gitaverse-app-commands` (TS left it out of `commandKinds`; TS `index.ts` notes that its real guarantee is `backupOnly`): refs and HEAD (it moves neither and refuses when HEAD moved), the index when the save staged and it was mergeable, the file from the backup commit (`backupOnly`). `tests/register.rs` checks the handler against the row with `undo_guarantee_gaps`. Its run, undo and redo are checked against `observable_state` in `tests/files_int.rs` (`round_trip`).

## Items beyond the TS barrel

- `files_internal`: `decode_file`, `DecodedFile`, `encode_content`, `EncodeSpec`, `locate`, `Located`, `FileWriteHandler`, `file_write_handler`, `FileWriteDeps` (TS imports them from the module's files in its tests).
- `ExpectedVersion` (the Rust form of `expected`).

## Plan rows

- Resolved by the wave 4 integration: the unused normal dependency on `gitaverse-app-local` is gone and the §3 row no longer lists it.
